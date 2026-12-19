# 矩刻（Axiomem）中文使用指南

本文档面向希望把 **Axiomem（矩刻）** 接入多 Agent 工作流的开发者，覆盖项目初始化、三类记忆操作、换班接力、领域证据和人类 `trace` 溯源查询。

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
3. 新 Agent（可以是完全不同的模型）在空会话中启动，先调用 `board` → `resume(task)` 恢复责任、输入版本、阻塞原因与下一步。
4. 若 `next_action == "accept"`，先执行 `accept_handoff`，再重新读取一次 `resume`。
5. 若 `state == "RECHECK"`，逐项核对 `changes` 中的 `used` 与 `usable_now`（含 `evidence_changed: true`），复核后再提交新版本。
