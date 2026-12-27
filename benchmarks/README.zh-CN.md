# Axiomem（矩刻）基准测试集与回归追踪（`axiomem-bench-v1`）

> **18 份固定版本、SHA-256 校验的开源/公开测试数据，覆盖 6 大赛道，采用“硬安全门禁 + 分项指标对比 + 基线自动 Diff”机制。**

[English](README.md) | [简体中文](README.zh-CN.md) | [公开基准对比](PUBLIC_COMPARISON.zh-CN.md) | [第三方数据许可](THIRD_PARTY_NOTICES.md)

---

## 设计目的：每次改动都能看到“升了还是降了、降在哪里”

每次修改 Axiomem 的本体规则、RDF/RO-Crate 适配器、存储引擎或 SDK 后，运行 `axiomem bench --fail-on-regression`。为了防止高解析率掩盖致命误判，评分体系严格拆分为三层：

1. **Tier 1 · 硬安全门禁（全部必须为 `0`，任意 > 0 直接失败）**
   - `dataset_sha256_mismatches`：数据集文件校验和偏差
   - `false_accepts`：误批准、上游失效未拦截、角色隔离泄漏
   - `ghost_edges_after_retraction`：唯一支持被撤回后仍残留幽灵边
   - `ambiguous_statements_admitted`：畸形/多值重复声明未隔离即放行
   - `unauthorized_or_stale_writes_accepted`：伪造身份、旧版本写冲突、交接冻结后写入或过期评审被接受
   - `future_horizon_leaks`：`at < known` 双视界查询偷渡未来正面记录
2. **Tier 2 · 分赛道分数据集质量指标（`0.0000..=1.0000`，含精确 `passed/total`）**
   - 自动与 [baseline.json](baseline.json) 对比，精确打印 `▲ IMPROVEMENTS`、`▼ REGRESSIONS`（标出具体的 `metric_id`、数据集、`old -> new`、增减幅度和原因）以及 `= unchanged`。
3. **Tier 3 · 性能遥测**
   - 各赛道耗时（毫秒，仅作观测，不作为硬失败条件）。

---

## 一、之前历史测试数据盘点 & 二、本次新增开源测试集

| 赛道 | 数据集 | 来源 | 许可 | 验证内容（标注来源状态） |
| --- | --- | --- | --- | --- |
| **1. 本体推理** | `dcmi-terms` *（延续并官方直采）* | `dublincore.org`（`dublin_core_terms.ttl`） | `CC-BY-4.0` | `700` 条三元组；`subClassOf`/`subPropertyOf` 闭包 + 全部 `90` 次单边撤回重算 + `TeamStore` 治理回放。 |
| **1. 本体推理** | `w3c-prov-o` *（新增开源）* | `w3.org/ns/prov-o.ttl` | `W3C-20150513` | W3C 官方溯源本体；多层继承闭包、全量单边撤回、`owl:inverseOf` 对称关系推理。 |
| **2. 工作流溯源** | `cwl-revsort` *（延续）* | `ResearchObject/runcrate` + `workflow-run-crate 0.5` | `Apache-2.0` | `CWLProv` 与 `RO-Crate` 双表示 `6/6` 一致 + 同源双表示防重复签字。 |
| **2. 工作流溯源** | `glam-trove` *（延续）* | `GLAM-Workbench/trove-ned-periodicals(-data)` | `MIT` / `CC-BY-4.0` | 按 `File` 类型提取 `5/5` 输出、迟到旧档（`2025-02-12`）不覆盖新版（`2025-02-16`）、旧评审拦截。 |
| **2. 工作流溯源** | `pycompss-matrix` *（修复旧缺口）* | PyCOMPSs 3.3 文档提取纯净 JSON-LD | `Apache-2.0` | 补齐旧映射遗漏的 2 条 `Dataset` 集合关系（`8/10 → 10/10`）+ 输入/输出角色隔离。 |
| **2. 工作流溯源** | `galaxy-collection` *（新增留出集）* | `ResearchObject/workflow-run-crate` @ `3bd2018` | `Apache-2.0` | 真实生信工作流，含 `Collection`（`hasPart`）、`PropertyValue` 与 `File`（旧映射 `2/6 →` 现 `6/6`）。 |
| **2. 工作流溯源** | `snakemake-img-convert` *（新增留出集）* | `ResearchObject/workflow-run-crate` @ `3bd2018` | `Apache-2.0` | 真实 Snakemake 图像转换流水线（`8/8` 角色链接 + 隔离校验）。 |
| **2. 工作流溯源** | `nextflow-multistep` *（新增留出集）* | `ResearchObject/workflow-run-crate` @ `3bd2018` | `Apache-2.0` | 真实 Nextflow 4 步流水线（`19/19` 角色链接 + 隔离校验）。 |
| **3. 脏 RDF 边界** | `csiro-agiftcrsth` *（已接入测试）* | `CSIRO-enviro-informatics/agiftcrsth-linkset` @ `5d5e68f` | `CC-BY-4.0` | 未绑定前缀严格拒收（`3/3`）、完整 IRI 去歧义（`crsth/` vs `crs-th/`）、`statement/174`（`[2,1,2]`）隔离（仅接纳 `408` 条干净声明）、支持级撤回。 |
| **4. 换班交接** | `cpython-132888` | CPython `#132888` / `#144248` / `#161633` 公开元数据 | `MIT` | 回放三个时间点。模拟正式评审前 `dev_a` 向 `dev_b` 交接回移草稿，检查提前提交通告、跳过 CI 写检查点、由执行者自行证明发版均被拒绝。 |
| **4. 换班交接** | `multi-agent-memory-ops` *（新增）* | Axiomem 原创 | `MIT` | 12 项确定性场景（交班冻结、离线接管、版本升级、同哈希 `basisChanged`、引述防虚增、反例否决、双视界隔离、跨分支 `adopt` 失效、16 路幂等重试、并发锁、身份防伪、缺证拒批）。 |
| **5. 穷举不变性** | `dag_4node_exhaustive` + 研发/研究快照 | 内置独立判定器 | `MIT` | `65,536` 次 DAG 判定 + `972` 研发快照 + `968` 研究快照，对照非 Datalog 裁判 0 误差。 |
| **6. 分层检索** | `correlated-collab-stream-v1` *（v0.2.0 新增；v0.2.1 达满分）* | Axiomem 原创 | `MIT` | `60` 条高相关多 Agent 协作事件流（`53` 条有效 / `7` 条被取代或退役，`cache_sharding` 含 `17` 条有效记录触发 Fano `n_max=12` 拆分，`22` 条近重复检查点，`12` 道 4 类查询含 `4` 道 Stage II 扩展题；v0.2.1 引入 `detail_entry_ids`、`RenderStyle::Compact` 与 `EmbedderMode::Hybrid` 后达 `39/39 = 1.0000`）。 |
| **6. 分层检索** | `sqlite_team_scenarios` | 内置工作流、研究和发布示例 | `MIT` | 回放 12 个任务快照，检查有效记录、关键证据和实际输出预算。 |

[SQLite 回放用例](../crates/axiomem-bench/src/track_retrieval/team_context.rs) 手工指定预期事件与文本，独立于检索的筛选逻辑。`active_lineage` 核对有效组件集合，排查失效或超出任务范围的原始条目。`evidence_recall` 检查默认 TF-IDF 和 250 预算下的精简 JSON 是否包含关键证据。`budget_compliance` 覆盖 12 个快照 × 3 种嵌入模式 × 2 种输出样式 × 3 档预算（1、64、250）。这 3 项与[团队测量规则的 3,888 个判断](../crates/axiomem-bench/src/track_invariants/team.rs)共同增加 4 个指标，合计 43 项。对照 39 项历史基线时显示为 `+ NEW`。

> **说明**：赛道 1–3 的原始输入均为真实开源公开数据；叠加在上的角色、评审与撤回事件为合成治理对照。赛道 6 评测零 LLM 的确定性 `xMemory` 适配检索内核（`axiomem-retrieval`）。本测试集不代表 `AutoOntologyBench` 官方榜单或真实大模型提示词对比成绩。

---

## 日常使用命令

```bash
# 1. 离线校验全部 18 份数据文件 SHA-256
python3 -B benchmarks/scripts/sync_datasets.py --verify

# 2. 运行全部测试赛道，并在出现安全门禁失败或指标回归时返回非零退出码（exit 3）
./target/release/axiomem bench --fail-on-regression

# 3. 导出完整 JSON 报告供对比或绘图
./target/release/axiomem bench --format json --output /tmp/bench-run.json

# 4. 确认某次改动确有提升后，显式更新基线文件
./target/release/axiomem bench --update-baseline
```

### 遍历所有回放时间组合

执行 `cargo build --release` 后，可用[离线回放脚本](scripts/verify_task_replay.py)在临时数据库中逐项对比按任务检索、单独读取的交接摘要和完整决策。三个示例共有 1,085 组有效的 `at` 和 `known`，包含 2,612 次按任务检索和 79 次空历史查询。每次查询轮换预算、样式和嵌入模式。附加 `--previous /path/to/older/axiomem` 时，由指定的旧版程序建库并提供完整决策作为对照。

```bash
python3 -B benchmarks/scripts/verify_task_replay.py
```

### 多人、多 Agent 协作

[协作基准报告](TEAM_MEMORY.zh-CN.md)列出了客户端直接调用 MCP、受控提案对照、并发写入、跨分支纠错、转述压力和历史检验耗时，以及[各次原始结果](results/team_memory/)。可用 `python3 -B benchmarks/scripts/check_team_results.py` 在本地核对计分与原始记录。用 `python3 -B benchmarks/scripts/inbox_replay.py --workers 18` 模拟订阅者退出后继续处理更正。只有显式指定 `--live` 的客户端测试会调用外部模型服务。

### 刷新固定数据集

如需从固定上游版本重新拉取数据集并重算清单：

```bash
python3 -B benchmarks/scripts/sync_datasets.py --fetch
```
