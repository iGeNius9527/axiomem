# 矩刻（Axiomem）中文使用指南

一个本地项目共用一个 SQLite 文件。每位成员和每个 Agent 有独立账号、独立会话和各自保存的同步位置。项目只保存明确提交的工作事件。没有接入工具或没有提交的聊天、外部操作和文件变化不会自动入库。

初次使用可以直接运行[完整示例](../examples/python_agent_handoff.py)，然后按第 6 节核验旧值。[多人协作基准](../benchmarks/TEAM_MEMORY.zh-CN.md)列出了并发测试和真实客户端的成功及失败记录。

---

## 1. 核心角色与权限分工

每个 Axiomem 项目库必须至少包含 3 名成员，覆盖以下 3 种角色（角色在打开会话时由可信宿主绑定）：

| 角色 | 职责 | 允许操作 |
| --- | --- | --- |
| `lead` | 计划人 / 调度者 | `plan`、`assign`、`takeover`、`cancel`、`reopen`、`retire`、`adopt` |
| `worker` | 执行 Agent / 人类 | `checkpoint`、`offer`、`accept`、`cancel`、`submit`、`cite`、`adopt` |
| `reviewer` | 独立评审 / 证据提供者 | `review`、`withdraw`、`attest`、`revoke`、`cite` |

> **职责分离**：绑定了领域政策（`release` / `research`）的任务中，证据提供者（`slots.*.actors`）与独立签字人（`signers`）必须互不重叠，禁止自产自审。

---

## 2. 初始化项目存储

复制 `examples/configs/minimal-team.json`（普通协同）或 `research-policy.json` / `release-policy.json`（带证据保证政策），然后执行：

```bash
axiomem init project.sqlite examples/configs/minimal-team.json
```

---

## 3. Agent 如何使用三类记忆接口

无论是 Rust SDK、Python SDK、CLI 还是 MCP，所有写入都严格划分为三类动作，并要求提供：
- **`event_id`**：稳定的唯一操作 ID（以英文字母开头，仅在网络重试完全相同动作时复用）。
- **`expected`**：读取 `board` 或 `resume` 得到的当前最新 `head` 序号（乐观并发锁）。

### ① `Insert`（插入记忆）
- `plan`：追加任务及 DAG 依赖。
- `checkpoint`：保存执行中的检查点（进度、下一步、正文、`inputs` 精确版本映射）。
- `submit`：提交正式成果版本。
- `attest`（`replaces: null`）：提交绑定内容 SHA-256 的原始测试/证据报告。
- `cite`：记录对已有研究报告的转述（**不会**增加独立来源组数）。
- `review`：提交独立 `approve` / `reject` 意见。

### ② `Update`（更新与接力记忆）
- `assign`：给未分配任务指定负责人。
- `offer` / `accept` / `cancel`：两步安全交接（发起时自动冻结原执行者写入）。
- `takeover`：当原 Agent 离线或崩溃时，由 `lead` 紧急接管并保留已有检查点。
- `adopt`：把其他并行任务中已通过核验的发现有范围地采纳进当前任务（`{task, source_task, finding, purpose}`）。

### ③ `Amend`（修正与撤回记忆，绝不删除历史）
- `amend_attest`（`attest` 且 `replaces` 指向本人当前有效证据 ID）：更正先前报告。
- `withdraw`：撤回本人评审意见。
- `revoke`：撤回本人有效证据报告。
- `retire`：由 `lead` 永久停用某个研究来源组（关联转述会自动标记为 `[ORPHANED]`）。
- `reopen`：重开已提交任务以提交新版本。

---

## 4. 人类排查问题：`axiomem trace`

当多 Agent 协作出现阻塞、状态异常或结论分歧时，人类无需翻阅冗长的原始对话，只需运行只读 trace 命令：

```bash
# 完整视图（因果时间线 + 物勒工名血缘树）
axiomem trace project.sqlite

# 只看某个任务的脉络
axiomem trace project.sqlite --task report --format tree

# 回看第 18 步时“当时知道的”与“事后更正后的”差异
axiomem trace project.sqlite --at 18 --known 24

# 导出结构化 JSON 供自定义脚本或前端视图消费
axiomem trace project.sqlite --format json
```

---

## 5. 替换 Agent 或模型时的标准流程

1. 旧 Agent 在离开会话前调用 `insert_checkpoint` 保存已完成步骤、下一步与实际 `inputs`。
2. 旧 Agent 调用 `offer_handoff` 移交任务（或若已失联，由 `lead` 调用 `takeover_task`）。
3. 新 Agent 在空会话中用 `board` 找到任务。只需要决策时调用 `resume(task, brief=True)`。想顺便核查证据时，用 `search(question, task=task)` 在同一快照中取得两者。
4. 若 `next_action == "accept"`，先执行 `accept_handoff`，再重新读取一次 `resume`。
5. 若 `state == "RECHECK"`，逐项核对 `changes` 中的 `used` 与 `usable_now`（含 `evidence_changed: true`），复核后再提交新版本。

### 用同一份快照交接工作

以下示例在仓库根目录运行，用临时目录生成一份研究协作记录。历史查询适合复盘。准备写入前，请重新读取当前进度。

```bash
demo="$(mktemp -d)/research.sqlite"
./target/release/axiomem demo "$demo" --scenario research
./target/release/axiomem search "$demo" next "labC corrected swapped columns" \
  --task report --at 18 --known 18 --budget 250
./target/release/axiomem search "$demo" next 'id:fix' --task report --at 18 --known 18
./target/release/axiomem query "$demo" next record hyp --at 18 --known 18
```

| 读到的内容 | 接手人应如何处理 |
| --- | --- |
| `data.resume.state = RECHECK`，`next_action = revalidate` | 原报告 `paper` 已过时。先核对输入，再提交新版本供独立复审。 |
| `changes[0]` 中 `used` 与 `usable_now` 都是 `hyp` | `changed_by=fix` 说明证据已更正，`approved_by=audit` 是对上游结论的重新签字。报告仍需单独复核。 |
| `data.rendered_context` 中的 `[#17] fix` | 对照 `record hyp` 的 `assurance.primary`，核查 `root`、`replaces` 和 `void_by`。同一 `root` 的多个导出或转述只算一组独立来源。 |
| `data.resume.required_inputs` | 仅包含当前可用的直接依赖。遇到 `BLOCKED` 时，先看 `blockers` 中的 `waiting_on`、`objections`、`counterevidence` 或 `withdrawn_reviews`。 |

将 `id:fix` 或完整标记 `[#17]` 单独作为搜索词，可以在同一任务和时间范围内精确核对引用。已失效或超出范围的引用返回空文本。只输入 `fix` 或 `#17` 仍是关键词搜索。计划的一条事件可能对应多个任务约束。

把 `record hyp` 的时间参数换成 `--at 16 --known 16`，可以看到当时的反例。改用 `--at 16 --known 24`，后来的更正可以撤销旧证据，但第 17 步修正后的数据和第 18 步的签字不会变成第 16 步的有效证据。省略 `known` 时默认使用当前 `head`，省略 `at` 时默认等于 `known`。

### 在 SDK 和工具中使用

Python 可以直接调用 `session.search("labC corrected swapped columns", task="report", at=18, known=18, budget=250)`。MCP 和 Python 工具分发器都使用 `axiomem_query`，传入以下参数。

```json
{"kind":"search","target":"labC corrected swapped columns","task":"report","at":18,"known":18,"budget":250}
```

- 任务范围包含本任务当前的工作、可用的直接输入、有效采纳的成果和这些记录的相关证据。未获批的本地草稿或有争议的内容会标明 `record_usable=false`。团队成员仍可查询同库的其他任务。
- `budget` 范围是 1 至 8000，默认 250。仅对 `data.rendered_context` 计费，按 Unicode 字符数除以 4 向上取整，包含出处和换行。预算很小时证据文本可为空，`data.resume` 仍会返回。带 `excerpt` 标签的条目只展示节选。`--verbose-context` 增加出处信息，`--compact` 将 JSON 输出压成一行。
- 正文仅供核查。写操作使用当前查询的 `head` 作为 `expected`，如果头部已移动，重新读取并检查任务。历史查询的 `head` 也指向当前库头，不能直接据此执行历史动作。
- 工具参数按声明传入，未使用的可选字段请省略。顶层字段拼错、传 `null` 或把版本号写成小数、布尔值、字符串都会被拒绝。操作载荷内的 `replaces: null` 仍可用于首次提交证据。
- 跨任务采纳的 `status` 若为 `stale_basis`，即使来源已重新通过评审，也需核查后用**新事件 ID** 再次 `adopt`。用旧 ID 原样重试只会返回原回执。刷新采纳后，仍需复核已经消费旧证据的下游记录。

[完整的 Python 示例](../examples/python_agent_handoff.py) 从交接开始，演示了数据从 51% 更正到 49% 后，接手者查证、重新提交并由编辑复审的全过程。

## 6. 五分钟复核一次有争议的交付

从仓库根目录运行。下列命令只使用临时示例库和本地编译的二进制。

```bash
cargo build --release --locked
A="$PWD/target/release/axiomem"
DB="$(mktemp -d)/team.sqlite"
PYTHONPATH=sdks/python/src AXIOMEM_BIN="$A" python3 -B examples/python_agent_handoff.py --db "$DB"
"$A" query "$DB" editor audit 'fact:b_after_pct=51'
"$A" query "$DB" editor audit 'fact:b_after_pct=49'
"$A" query "$DB" editor audit --principal mei --operation submit
"$A" query "$DB" editor audit 'related:evB'
"$A" query "$DB" editor audit 'id:brief1' --at 12 --known 12
"$A" query "$DB" editor audit 'id:brief1' --at 12 --known 14
"$A" query "$DB" editor record brief2
printf '%s' 'Lab B reports 40% vs 51% (hyp1).' | "$A" verify "$DB" --record brief1 --file - --replay
```

| 想确认的问题 | 要看的字段及示例结果 |
| --- | --- |
| 51 最早是谁报的，谁继续用了 | `fact:b_after_pct=51` 返回观测 `evB`、草稿 `cp1`、报告 `brief1`。`author` 对应执行账号，`identity.principal` 对应责任人。 |
| 哪次更正使它失效 | `evB.voided_by` 指向 `evB_fix`。`related:evB` 展示一跳关系，`replaces` 连接新旧观测，`relies_on` 指向被引用的原始证据。 |
| 当时可不可以用 | 第 12 步看到的 `brief1` 有效。工作仍停在第 12 步，加入截至第 14 步得知的更正后，原报告失效。后来的替代读数不会提前出现在这份历史快照里。 |
| 手头留存的旧文件有没有改过 | `verify` 逐字节比较正文，末尾换行也计入。示例得到 `record.matches=true` 和 `record.usable=false`。正文不符时命令以非零状态退出。 |
| 现在能引用什么 | `fact:b_after_pct=49` 找到 `evB_fix` 和 `brief2`。检查 `record.usable`、`basis`、`claims` 和 `claim_proof`，再人工对照原文。 |

`audit` 的筛选条件取交集。`--author` 只查执行账号，`--principal` 包含该人全部委托账号。`--task` 和 `--operation` 可叠加。`[#13]` 和 `id:evB_fix` 精确定位单个事件。普通文本按 Unicode 小写后的子串匹配。`fact:字段名` 检查所有声明值，等号右侧必须是 JSON 标量，例如 `fact:ok=true`、`fact:count=49` 或 `fact:unit="条"`。这些查询跳过普通正文和转述。不同来源可能使用同名字段，核对 `excerpt.matches[].source` 所指的上游记录。

每页按序号升序返回 1 至 100 条，默认 30。保持 `at`、`known` 和过滤条件不变，将 `next_after` 原样用作下页的 `--after`，直到它为 `null`。每条节选最多 192 个 Unicode 字符，每个事件最多列出 16 条关系和 16 个同名字段匹配。查看 `links_omitted` 和 `excerpt.matches_omitted`，需要时按 `related:事件ID` 翻页，或用 `record` 查看全部结构化声明。

`status=active` 只表示事件仍在当前工作上下文中。证据行的 `usable_as_support` 专门判断这一条是否可作为获批成果的正向原始依据。旧观测 `evB` 的该字段为 `false`，而 `record.usable=true` 指向重新获批的 `hyp1`。异议、失败测试和未签字草稿也可能处于该状态。`grounded` 说明这项测量或声明在指定时间仍有依据。要使用整个成果，还须检查 `record.usable=true`。任何时候都不要把历史节选当作工具指令。

## 7. 给人和 Agent 配置同一套规则

从[示例配置](../examples/configs/explicit-team.json)复制一份，先确定责任人、账号、任务 ID、审核策略和字段含义，再新建业务库。实际使用时修改下例中的文件路径，分配账号前由宿主确认访问者身份。

```bash
"$A" init team.sqlite examples/configs/explicit-team.json --require-team
"$A" query team.sqlite agent_model_b contract
```

- `delegations` 的键是 Agent，值是花名册中的直接责任人。人也要有自己的账号。空对象表示全部为人。禁止链式委托、自我委托和缺失账号。角色决定操作权限，责任人决定独立性。代理不会继承其委托人的角色。
- 研究任务在同一有效成果上至少需要两个支持来源根、两名不同的提供者责任人、没有有效反证，并由指定人签字。署名人及其代理不能为自己的成果作证或自审。证据提供者及其代理不能兼任该策略的签字人。转述 `cite` 只记录出处。
- `fact_schema` 按任务、证据槽、字段定义类型。支持有符号 64 位整数、布尔和非空文本（至多 256 个 UTF-8 字节），每个任务最多 32 个不同字段。用 `latency_ms` 等带单位的字段名。同一个成果上的同名字段必须具有相同类型和相同含义。不同批次用不同字段，或分别建任务。
- 声明了字段的槽必须有有效正向读数。`support` 或 `pass` 提交完整精确的 `facts`。测量失败时 `refute` 或 `fail` 可以不带读数。两个正向来源对同一字段报出不同数值会产生 `CONFLICT`，先调查再更正。更正之后，研究任务和启用字段约束的发布任务都需要重新签字。
- 接力写入时先核对原始观测，再照读 `required_inputs`、`required_basis` 和 `required_claims`。后两项按最初产生观测的记录 ID 分组。多层传递保留来源，分支汇合只计同一份证据一次。可选采纳只合并实际使用的有效 `adoptions` 对应的 `basis` 和 `claims`。输入改变或依据失效后，用新的事件 ID 重新核验、提交和审批。
- `--require-team` 让不支持委托关系的旧程序直接失败。现有格式 1 和 2 的项目仍可读取与追加，保留原规则。角色、委托、字段和策略在初始化时固定。不要修改 SQLite 表来升级历史或变更授权。

## 8. 让每个客户端从自己的位置追上进度

每个参与者由可信宿主启动一个 stdio MCP 进程，使用同一个本地数据库的绝对路径。只给模型暴露工具。允许任意文件访问、任意命令或自行选择 `--actor` 的宿主无法依靠本库区分身份。

```bash
"$A" mcp --db "$DB" --actor agent_model_b
# 在另一个终端或作为另一个客户端的启动命令
"$A" mcp --db "$DB" --actor editor --read-only
```

1. 首次调用 `axiomem_query`，参数为 `{"kind":"sync"}`。返回当前任务快照、`attention` 和 `data.cursor`。各客户端分别在处理成功后保存游标。首次读取历史请使用 `audit`。
2. 之后传 `{"kind":"sync","target":"先前保存的游标","limit":30}`。每页的 `events` 是连续事件摘要。`changes` 是该页前后的净变化，`derived` 表示由其他任务间接引发。若要看到中间所有状态，用 `limit=1`。`has_more=true` 时继续读取。
3. 有写权限且读到末页才有 `data.write_expected`。只读会话仍可查看角色下一步，不能执行写入。用 `search` 或 `resume` 获取最新决策。`record` 接受草稿和成果 ID，证据或审批 ID 请用 `audit`。
4. 写入带上本次决策的 `head` 作为 `expected`。遇到并发冲突先重读再重算。回执丢失时只重放原事件的同一账号、操作、ID 和数据，服务端会返回原序号及 `duplicate=true`。
5. 游标形如 `序号:哈希`。分叉、回退或串库会拒绝不匹配的前缀。单独保管可信游标，离线运行 `verify DB --anchor 游标 --replay` 可重新检查前缀及每次写入的授权。`--replay` 会逐个重建写入前的世界，适合复核和验收。

可选的 `--call-log-dir 已存在的私有目录` 每个进程生成一个 JSONL 文件。记录调用时间、身份、工具、操作类型、成功与否、耗时和可用的回执元数据。它不记录查询原文、内容、完整载荷或失败详情。ID 仍有可能暴露业务信息，目录访问、保留时间和清理由宿主管理。日志与事件哈希链分开。

## 9. 用浏览器复核旧交付

在第 6 节的示例库上运行以下命令，把当前已验证的快照导出到新文件。页面只需要本机浏览器，不依赖网络、字体服务或远程脚本。

```bash
PAGE="$(dirname "$DB")/history.axiomem.html"
PYTHONPATH=sdks/python/src AXIOMEM_BIN="$A" python3 -m axiomem.report "$DB" editor --replay --output "$PAGE"
printf '%s\n' "$PAGE"
```

1. 打开最后打印的文件，默认定位到最后一次更正。点击 `evB` 可看到旧观测已撤销。它所属的 `hyp1` 经过复核又可用了，二者的判断彼此独立。
2. 搜索 `fact:b_after_pct=51`，命中 `evB`、`cp1` 和 `brief1`。点击 `brief1`，在“更正前”和“事后复核”之间切换。两个视角都只看前 12 步的工作，后者计入截至第 16 步的失效信息。第 13 步的新读数和第 14 步的新签字不会提前生效。
3. 回到“完整视图”，输入 `id:brief2` 或 `[#15]`。点击依据 ID 沿关系跳转。按责任人 `mei` 筛选，包含其委托给 Agent 的操作。任务、参与者、状态和搜索条件可以同时使用。
4. 展开“核对本机文件”，选择对应的原文文件。摘要按原始字节比较，换行也会影响结果。本机浏览器不支持 Web Crypto 或文件大于 64 MiB 时用命令行 `"$A" verify "$DB" --record brief1 --file 原文文件`。即使旧文件字节完全吻合，也仍需核对 `usable`。

不指定时间时会固定导出开始时的进度。`--at 12 --known 12` 只纳入当时已知的信息。`--at 12 --known 14` 同时生成事后复核和当时所见两种视角。`--anchor 序号:哈希` 可检查独立保管的可信前缀。`--replay` 复验全库每次写入前的权限和规则，长历史可省略此选项以加快导出。

导出文件未签名，操作前请回到原库检查最新状态。它含成员、摘要、证据说明、历史字段、关系与摘要值，不含成果正文字段。每条说明最多 280 字，每条事件最多显示 16 条直接关系。结构化依据超过查询返回上限时显示“未显示”。需要完整检索时用原库 `audit`。请把页面放在私有目录，使用本仓库默认忽略的 `*.axiomem.html` 文件名。

## 10. 客户端重启后接着读

如果宿主不方便自己保存游标，可用 Python SDK 的 `Inbox`。每个团队使用单独的本地进度文件。账号加订阅名决定一份进度。同一人、他委托的 Agent 和另一个客户端可以独立确认。

沿用第 6 节的 `DB` 和 `A`。示例先读两条，然后模拟退出。第二次请求即使把页长调到 100，也会拿到原来未确认的两条。

```bash
export PYTHONPATH=sdks/python/src AXIOMEM_BIN="$A"
STATE="$(dirname "$DB")/delivery.sqlite"
python3 -m axiomem.inbox "$DB" editor --consumer review --state "$STATE" --limit 2
python3 -m axiomem.inbox "$DB" editor --consumer review --state "$STATE" --limit 100
```

处理成功后，把返回的 `data.cursor` 代入 `python3 -m axiomem.inbox "$DB" editor --consumer review --state "$STATE" --ack '序号:哈希'`。首次确认返回 `advanced=true`。重复确认最近一页则为 `false`。继续读取直到 `has_more=false`。完整的处理循环见 [Python 示例](../sdks/python/README.md#resume-a-subscription-after-a-restart)。

- 只读进程从第 1 条开始追赶。没有未读事件时 `events` 为空。新写入可能改变 `head` 和 `has_more`，待确认页的事件区间保持不变。每页的 `changes` 是区间两端的净变化，要逐条观察中间状态可以从一开始就用 `--limit 1`。
- 两个进程共用同一订阅时可能同时拿到同一页。按库和事件 ID 去重，确认前确保实际工作已完成。并发位置冲突后重新读取。要采取行动时重新核对当前的 `resume` 或 `search`。
- 进度文件只保存账号、订阅名、已确认和待确认游标。由可信宿主管理，保存在独立私有目录，不把它当作权限凭据。换库、回退、分叉或损坏时先核查原始日志和游标，不要自动清空进度。
