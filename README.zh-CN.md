# 矩刻 · Axiomem

> **面向多人、多 Agent 协作的本地共享记忆系统。通过本体规则追踪谁做了什么、依据是什么，以及哪些结论仍可使用。**
>
> *灵感源自秦代“物勒工名，以考其诚”：每一份产物、每一次操作与每一条证据都刻下不可抹除的责任铭印，出现问题时能够顺着历史脉络一查到底。*

[English](README.md) | [简体中文](README.zh-CN.md)

[![CI](https://github.com/iGeNius9527/axiomem/actions/workflows/ci.yml/badge.svg)](https://github.com/iGeNius9527/axiomem/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

---

## 为什么做 Axiomem（矩刻）？

两个 Agent 接力写出一份报告，签字后其中一家实验室发现读数有误。此时团队需要回答几个具体问题。

- **当前到底是谁负责这项任务**，是否有正在进行的交接？
- **上一份产物实际消费的是哪一版输入**？
- 即使上游结论**正文一个字没改**，支撑它审批通过的**底层证据是否已经变化**？
- 两条引述究竟来自**独立来源**，还是同一份原始记录的重复转述？
- **我现在被允许执行的下一步动作是什么？**

**Axiomem（矩刻）**用**类型化本体事实 + 只追加 SQLite 事件日志 + SHA-256 工匠铭印 + 纯 Rust 分层 Datalog 推理引擎**替代脆弱的摘要拼接。每个任务状态与阻塞原因都由公理规则确定性推导，并附带可核查的 **Proof DAG（证明图）**。

---

## 系统架构

```mermaid
flowchart TD
    A["多 Agent / 不同模型 / 人类"] --> B["Rust SDK · Python SDK · CLI · 内置 stdio MCP"]
    B -->|"查询 / 插入 / 更新 / 修正"| C["TeamStore 写入门控<br/>(宿主绑定角色 · 乐观锁 head · 精确幂等)"]
    C --> D["SQLite 只追加事件日志<br/>(WAL · 防删改触发器 · SHA-256 哈希链)"]
    D --> E["World 与 Evidence 投影<br/>(双关系图 · 双视界 at/known · 有范围采纳)"]
    E --> F["分层 Datalog 推理器<br/>(工作 · 证据 · 团队 · 观测 · Proof DAG)"]
    F -->|"resume / board / record"| B
    F --> H["按任务选取当前可用的输入与证据"]
    H -->|"search --task · 同一快照的交接摘要与证据原文节选"| B
    F -->|"axiomem trace"| G["人类因果 Trace 时间线与物勒工名血缘树"]
```

### 目录结构

| 路径 | 说明 |
| --- | --- |
| `ontologies/` | 声明式 JSON 本体规则（工作、证据、团队身份、观测与声明）。 |
| `crates/axiomem-ontology` | 纯 Rust 类型化分层 Datalog 推理器与确定性 Proof DAG 解释器（`explain`）。 |
| `crates/axiomem-core` | 本地 SQLite 只追加存储（内置 bundled SQLite）、SHA-256 哈希链、双关系图投影、领域证据保证、跨任务有范围采纳与因果 `trace` 引擎。 |
| `crates/axiomem-retrieval` | 零 LLM 的 `xMemory` 适配分层记忆内核：Fano 有界分组（`n_max=12`）、过期剥离、`detail_entry_ids` 细粒度 Stage II 扩展、`RenderStyle::Compact` 及原生连续稠密/混合 `Embedder`（`TfIdf` / `Dense` / `Hybrid` / `PrecomputedDenseEmbedder`）与 `UncertaintyEstimator` Trait。 |
| `crates/axiomem-sdk` | 易用的 Rust Agent SDK（`Insert` / `Update` / `Amend` / `Query` + `search`）及通用 LLM 工具 Schema 与分发器。 |
| `crates/axiomem-bench` | 原生 Rust 6 赛道基准评测与基线回归追踪引擎（`ontology`、`provenance`、`dirty_rdf`、`handoff`、`invariants`、`retrieval`）。 |
| `crates/axiomem-cli` | `axiomem` 命令行工具（`init`、`insert`、`update`、`amend`、`write`、`query`、`search`、`trace`、`verify`、`demo`、`bench` 及内置 stdio `mcp` 服务）。 |
| `benchmarks/` | 18 份固定版本 SHA-256 校验的开源/公开及检索测试集、[baseline.json](benchmarks/baseline.json)、许可声明与中英文说明。 |
| `sdks/python` | 零第三方依赖的 Python 3.9+ Agent SDK，内置 OpenAI / Anthropic 工具定义与 `ToolDispatcher`。 |
| `docs/` | 英文架构参考（[architecture.md](docs/architecture.md)）、`xMemory` 集成文档（[xmemory-integration.md](docs/xmemory-integration.md)）及中文文档（[guide.zh-CN.md](docs/guide.zh-CN.md)、[xmemory-integration.zh-CN.md](docs/xmemory-integration.zh-CN.md)）。 |
| `examples/` | 可直接复用的团队/政策配置模板与多模型交接示例脚本。 |

---

## 核心特性

| 特性 | 设计保障 |
| --- | --- |
| **三类记忆原语（插入 / 更新 / 修正）** | 接口清晰分离：**Insert（插入）** 新事实（`plan`、`checkpoint`、`submit`、`attest`、`cite`、`review`），**Update（更新与接力）** 负责人或有范围采纳（`assign`、`takeover`、`offer`、`accept`、`cancel`、`adopt`），**Amend（修正与撤回）** 且绝不抹除历史（`amend_attest`、`withdraw`、`revoke`、`retire`、`reopen`）。 |
| **计划依赖与实际输入双图分离** | 严格区分 **计划依赖**（`Task → Task`，`requires`）与 **产物实际引用版本**（`Record → Record`，`uses`）。上游升级版本后，下游产物自动进入 `RECHECK`，绝不静默重绑。 |
| **物勒工名与防篡改哈希链** | 每份产物与检查点绑定 SHA-256 内容摘要；每条事件以哈希链写入 SQLite，并由 `BEFORE UPDATE` / `BEFORE DELETE` 触发器强制只追加。 |
| **无缝换班与模型替换** | 两步交接（`checkpoint → offer → accept`）冻结原执行者写入权限；原 Agent 离线失联时可由 `lead` 发起 `takeover` 接管已有检查点。 |
| **领域证据保证政策** | 内置 **研发发布（`release`）** 政策（必测套件绑定产物摘要，签字不能替代测试）与 **研究核查（`research`）** 政策（原始来源组去重、转述不增加独立支持、单个反例即可阻塞、底层证据更正后即使结论正文 SHA-256 不变也会令下游触发 `RECHECK`）。 |
| **跨分支有范围采纳（`adopt`）** | 并行任务可基于稳定链接 `(task, finding, purpose)` 有范围地采纳已验证发现，而不会合并整条历史或错误继承已被撤回的批准。 |
| **双视界回看（`at` / `known`）** | `at == known` 精确还原当时认知；`known > at` 仅把后来的撤回、更正与来源停用追溯作用于旧快照，绝不将未来的新成果偷渡回过去。 |
| **零 LLM 分层自适应检索（`xMemory`）** | 先将事件解耦为带 `#seq` 工匠铭印的片段与类型化组件，再维护 Fano 有界分组（`n_max=12`）、剥离已取代/已撤回记录，并通过可插拔 `Embedder` 与 `UncertaintyEstimator` Trait 执行两阶段多样性与不确定度门控检索（[docs/xmemory-integration.zh-CN.md](docs/xmemory-integration.zh-CN.md)）。 |
| **面向人类的 Trace 脉络查询** | `axiomem trace <db>` 直接输出类似 trace 日志的因果时间线（含状态跳变影响）与“物勒工名”血缘树，方便人类在出问题时迅速溯源定位。 |

---

## 基准评测与回归追踪

仓库内置固定版本的开源测试集（详情见 [benchmarks/README.zh-CN.md](benchmarks/README.zh-CN.md)），覆盖 **6 大赛道、18 份 SHA-256 校验数据文件**（DCMI Terms、W3C PROV-O、CWLProv/RO-Crate、GLAM Workbench、PyCOMPSs、Galaxy、Snakemake、Nextflow、CSIRO 脏 RDF、CPython `#132888` 跨月三切片、12 项多 Agent 记忆场景、`65,536` DAG + `1,940` 领域穷举快照，以及 `60` 事件高相关协作流 `correlated-collab-stream-v1`）：

```bash
python3 -B benchmarks/scripts/sync_datasets.py --verify
./target/release/axiomem bench --fail-on-regression
```

当前源码检查 6 项硬安全门禁（均需为 `0`）和 **43 个指标**。在 [39 项历史基线](benchmarks/baseline.json)上，新增 3 项任务检索指标和 1 项覆盖 3,888 个状态的团队证据指标。另有[多人协作基准及原始结果](benchmarks/TEAM_MEMORY.zh-CN.md)，包括 Codex 与 OpenCode 直接调用 MCP、并发写入、纠错传播和历史核验耗时。v0.2.1 公开对比见[原评测报告](benchmarks/PUBLIC_COMPARISON.zh-CN.md)。

*（上述评测验证 Axiomem 规则、适配器、存储与交接契约，不代表 `AutoOntologyBench` 官方榜单或真实大模型提示词对比成绩。）*

---

## 60 秒快速上手

### 1. 编译 Rust 二进制

需要安装稳定版 Rust 与 C 编译器（SQLite 已通过 `rusqlite` 的 `bundled` 特性内置，无需额外系统包）。

```bash
cargo build --release
```

### 2. 运行示例并查看因果 Trace

```bash
./target/release/axiomem demo /tmp/axiomem-demo.sqlite --scenario research
./target/release/axiomem verify /tmp/axiomem-demo.sqlite

# 注意 at=18 / known=18：结论 hyp 正文哈希未变，但下游简报自动进入 RECHECK
# 加上 --brief 只取决策、变更和因果指针
./target/release/axiomem query /tmp/axiomem-demo.sqlite next resume report --at 18 --known 18 --brief

# 从同一个快照取交接摘要和与报告相关的更正证据
./target/release/axiomem search /tmp/axiomem-demo.sqlite next "labC corrected swapped columns" \
  --task report --at 18 --known 18 --budget 250

# 人类只读因果 Trace 查询（无需指定 actor）
./target/release/axiomem trace /tmp/axiomem-demo.sqlite

# 零 LLM xMemory 分层检索（默认精简 [#seq] 输出；支持 --embedder tfidf|dense|hybrid 与 --verbose-context）
./target/release/axiomem search /tmp/axiomem-demo.sqlite next "evidence amendment report" --budget 250 --embedder hybrid --compact
```

查看第二条查询的 `data.resume`。上游 `hyp` 的正文没变，但 `fix`（#17）更正了 A/B 两列，`audit`（#18）重新签字。下游报告仍引用旧数据，因此状态为 `RECHECK`，下一步为 `revalidate`。`data.rendered_context` 中可直接看到 #17 的更正内容。

`--task` 将搜索限制在任务本身、当前可用的直接输入和有效采纳的成果及其证据。省略它可搜索整个团队。`--budget` 只限制证据文本，以 Unicode 字符数除以 4 向上取整估算，不包含交接摘要和 JSON 元数据。[使用指南](docs/guide.zh-CN.md) 介绍了如何核对来源和提交新版本。

### 3. 通过 Python SDK 接入任意 Agent

```bash
PYTHONPATH=sdks/python/src AXIOMEM_BIN=target/release/axiomem python3 examples/python_agent_handoff.py
```

```python
from axiomem import AxiomemClient, ToolDispatcher, openai_tools

client = AxiomemClient("project.sqlite")
client.init(
    title="多 Agent 协作项目",
    roster={"lead": "lead", "mei": "worker", "agent_a": "worker", "agent_b": "worker", "reviewer": "reviewer"},
    delegations={"agent_a": "lead", "agent_b": "mei"},
)

# 直接提供 OpenAI / DeepSeek / Qwen / LiteLLM 兼容工具定义（也提供 anthropic_tools()）
tools = openai_tools()
dispatcher = ToolDispatcher(client.session("agent_a"))
```

### 4. 通过内置 stdio MCP 接入客户端

每个 MCP 进程只绑定**一个由可信宿主指定的角色身份**，模型输出的自由文本无法伪造身份或越权写入：

```json
{
  "mcpServers": {
    "axiomem": {
      "command": "/absolute/path/to/axiomem/target/release/axiomem",
      "args": ["mcp", "--db", "/absolute/path/to/project.sqlite", "--actor", "agent_a"]
    }
  }
}
```

客户端重启后，可以用 [Python Inbox](sdks/python/README.md#resume-a-subscription-after-a-restart) 在宿主上为每个账号和客户端单独保存进度。未确认的那一页会重新投递。[中文示例](docs/guide.zh-CN.md#10-客户端重启后接着读)。

默认暴露 `axiomem_query`、`axiomem_insert`、`axiomem_update`、`axiomem_amend`。每个参与者使用单独的进程，指向同一个本机数据库。加 `--read-only` 后只提供查询。可用 `--call-log-dir` 指向已有私有目录，记录工具名、身份、耗时、结果和成功回执元数据。

### 5. 核验一个被更正的数字

使用当前源码编译的二进制。下面的示例预置了[委托关系、审核角色和测量字段](examples/configs/explicit-team.json)，仅写入新建的示例库。

```bash
DB="$(mktemp -d)/demo.sqlite"
A=./target/release/axiomem
PYTHONPATH=sdks/python/src AXIOMEM_BIN="$A" python3 examples/python_agent_handoff.py --db "$DB"
"$A" query "$DB" editor sync
"$A" query "$DB" editor audit 'fact:b_after_pct=51'
"$A" query "$DB" editor audit 'fact:b_after_pct=49'
"$A" query "$DB" editor audit --principal mei --operation submit
"$A" verify "$DB" --replay
PAGE="$(dirname "$DB")/history.axiomem.html"
PYTHONPATH=sdks/python/src AXIOMEM_BIN="$A" python3 -m axiomem.report "$DB" editor --replay --output "$PAGE"
printf '%s\n' "$PAGE"
```

用浏览器打开最后输出的本地 HTML 文件。选中 `brief1`，切换“更正前”和“事后复核”就能看到同一条提交从可用变为过时。页面包含团队成员、摘要和历史读数，仅供内部查阅。

旧值可以追到 `evB`、`cp1`、`brief1`。更正后的 `evB_fix` 和 `brief2` 仍有依据。回看 `--at 12 --known 12` 可复原当时的判断，换成 `--at 12 --known 14` 则能检查后来的更正对当时的影响。参见[团队操作指南](docs/guide.zh-CN.md)与[协作评测](benchmarks/TEAM_MEMORY.zh-CN.md)。

---

## 安全边界与当前非目标

当前源码面向同一台可信主机上的一个团队。`delegations` 启用格式 3，旧库保留原有规则。系统校验结构化读数、版本和证据关系。原始测量的真实性和报告正文的含义仍需独立复核。

- **宿主绑定身份**：`actor` 只能由可信宿主在 CLI、SDK 或 MCP 启动参数中绑定，载荷中不允许覆盖身份。
- **单库团队可读**：同一个 `.sqlite` 文件内的所有成员均可读取共享事实；请勿写入密钥、隐私凭据或跨租户隔离数据。
- **哈希链不是外部 PKI**：SHA-256 哈希链与触发器能防范误操作和常规篡改，但如果攻击者拥有整个数据库文件的完整写权限，仍可从创世状态重写文件。
- **暂未纳入 v0.2.1**：分布式多机同步、成员级加密隔离、内置云端/神经向量服务（v0.2.1 默认提供本地零 LLM TF-IDF、`SemanticHashDenseEmbedder`、`HybridEmbedder` 与 `PrecomputedDenseEmbedder`，并预留可插拔 Trait）、或直接执行外部副作用（部署、发消息、付款）。

更多细节请参阅 [中文使用指南](docs/guide.zh-CN.md)、[架构文档](docs/architecture.md) 和 [SECURITY.md](SECURITY.md)。

---

## 参与贡献与开源协议

欢迎提交 Issue 与 Pull Request，请先阅读 [CONTRIBUTING.md](CONTRIBUTING.md)。本项目基于 [MIT License](LICENSE) 开源。
