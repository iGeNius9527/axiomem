# Axiomem（矩刻）v0.2.1 与公开记忆 / 本体基准横向对比报告

[English](PUBLIC_COMPARISON.md) | [简体中文](PUBLIC_COMPARISON.zh-CN.md) | [基准套件说明](README.zh-CN.md) | [xMemory 架构文档](../docs/xmemory-integration.zh-CN.md) | [v0.2.1 JSON](results/public_comparison_v0.2.1.json) | [v0.2.0 JSON](results/public_comparison_v0.2.0.json) | [v0.1.1 JSON](results/public_comparison_v0.1.1.json) | [v0.1.0 JSON](results/public_comparison_v0.1.0.json)

> **证据分层声明：** 本报告严格区分三类数据——**(A) 确定性引擎实测**、**(B) 同模型 `model="flash"` 隔离配对 Agent 实测** *（第 5B 节为 v0.2.1 全新 `60` 次实测；第 2B、4 节沿用 v0.1.1 实测结果并明确标注，不编造新分数）*、**(C) 公开论文已发表成绩**（标注 arXiv 编号）。不把合成治理对照冒充为官方榜单排名，也不隐瞒样本量与边界。

---

## 0. v0.2.0 → v0.2.1 优化前后核心指标对比

| 优化维度 | v0.2.0 | v0.2.1 | 实测变化 |
| --- | ---: | ---: | --- |
| `axiomem-bench-v1` 综合质量分 | `0.9993`（`38/39` 满分） | **`1.0000`（`39/39` 满分）** | **`+0.0007`**，`▲ 1 提升`、`0` 回归、`6/6` 硬门禁为 `0` |
| `retrieval.xmemory_hierarchy.multi_fact_recall` | `34/35 (0.9714)` | **`35/35 (1.0000)`** | **`+0.0286`**（`detail_entry_ids` + `U_spec` 攻克 `q08`） |
| `retrieval_coverage_token_cost` *（预算扫描）* | `573.67` token | **`271.25` token** | **`-52.7%`**（`flat_topk_active=115.33`） |
| 高相关事件流 `xmemory_revisable` 平均 Token | `457.2` token | **`309.2` token** | **`-32.4%`**（5 臂最低；低于 `flat_topk_active` `317.7`！） |
| 高相关事件流活体 QA（`xmemory_revisable`, `flash`） | `31/35 (88.6%)`，`1/12` 拒答 | **`34/35 (97.1%)`，`0/12` 拒答** | **`+8.5 pp`**，`0/12` 泄漏，引用密度 `3.58 → 4.42` |
| 原生连续稠密 + 混合检索（`xmemory_hybrid_dense`） | — | **`35/35` 确定性 / `33/35` 活体** | `0/12` 泄漏，**`4.50` 引用 ID/题**（`321.7` token） |

---

## 1. Axiomem v0.2.1 自有与开源数据集总分（`axiomem-bench-v1`）

- **综合质量分：** `1.0000`（`39/39` 项指标全满分；`18/18` 份数据文件 SHA-256 校验通过）
- **Tier 1 硬安全门禁：** 全部 6 项均为 `0`（`dataset_sha256_mismatches`、`false_accepts`、`ghost_edges_after_retraction`、`ambiguous_statements_admitted`、`unauthorized_or_stale_writes_accepted`、`future_horizon_leaks`）
- **全套耗时（macOS arm64 release）：** `973 ms`（`ontology=44ms`、`provenance=11ms`、`dirty_rdf=2ms`、`handoff=156ms`、`invariants=597ms`、`retrieval=159ms`）

| 诊断消融对比项 | 朴素 / 旧版基线 | Axiomem v0.2.1 | 实测提升 |
| --- | ---: | ---: | --- |
| DCMI `subPropertyOf` 传递闭包 | `0.9878`（仅直接边 F1） | `1.0000`（`83/83`） | `+0.0122` F1 |
| PyCOMPSs 集合角色映射 | `0.8889`（`8/10`，仅 File） | `1.0000`（`10/10`） | `+0.1111` F1（补齐 `+2` 条集合边） |
| Galaxy `Collection` 角色映射 | `0.5000`（`2/6`，仅 File） | `1.0000`（`6/6`） | `+0.5000` F1（补齐 `+4` 条集合边） |
| CSIRO `statement/174`（`[2,1,2]`） | `4.0` 条幽灵交叉边 | `0.0` 条幽灵边 | `-100%` 歧义污染 |
| `resume` 投影体积（15 快照） | `1,687.9` token（完整版） | **`107.5` token（精简版）** | **`15.7×` 压缩（`-93.6%`）** |
| 4 节点 DAG 局部投票 vs. 谱系推理 | `0.8873`（`58,153/65,536`） | `1.0000`（`65,536/65,536`） | `+0.1127`（拦截 `7,383` 次误放行） |
| 检索：有效扁平 Top-k vs 解耦 `xMemory` | `1.0000`（`35/35`，无铭印） | **`1.0000`（`35/35`，`309.2` token）** | 同分且 `0` 泄漏、保留 `[#seq]`（未过滤扁平版泄漏 `4/12`） |
| 检索：静态 vs 可修订 Eq. (1) 目标值 | `0.9362`（`35` 组，`0%` 重分配） | **`1.2868`（`5` 组，`max=12`）** | **`+0.3506`**，`55/60 (91.7%)` 动态重分配 |
| 检索：全覆盖 Token 成本 *（预算扫描）* | `115.3`（无铭印裸行） | **`271.3`**（含 `[#seq]` 铭印） | 较 v0.2.0（`573.7`）**下降 `52.7%`** |

---

## 2. 公开基准实测：`MemoryAgentBench`（`Conflict_Resolution`，MIT）

直接拉取 HuggingFace `ai-hyz/MemoryAgentBench` `Conflict_Resolution` 全量 8 组数据（`800` 道 QA；`262K` 档含 `1,118,123` 字符 / `18,332` 行非空事实）。使用 `arXiv:2610.09193v1` 表 3 冻结的 35 条模板解析事实（保留原数据集拼写 `univeristy` 与 `origianl`；`6K` `455/455`、`32K` `2,281/2,310`、`64K` `4,520/4,580`、`262K` `18,070/18,332`），并交由 Rust `axiomem query-facts` 执行分层 Datalog `!superseded` 覆盖消除与 4 跳受限 BFS。

### 2A. 800 题全量确定性检索可达率 & 过期冲突污染率

| 档位 / 跳数 | `n` | BM25@5 命中 | BM25@15 命中 | Append-Only KG *(过期污染)* | Axiomem Active *(过期污染)* | Datalog 耗时 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `6k_sh` | 100 | 100 | 100 | 100 *(`100`)* | 100 *(`0`)* | `1 ms` |
| `6k_mh` | 100 | 11 | 38 | 100 *(`100`)* | 96 *(`0`)* | `1 ms` |
| `32k_sh` | 100 | 100 | 100 | 99 *(`100`)* | 97 *(`0`)* | `6 ms` |
| `32k_mh` | 100 | 6 | 15 | 96 *(`96`)* | 83 *(`0`)* | `7 ms` |
| `64k_sh` | 100 | 99 | 100 | 98 *(`99`)* | 97 *(`0`)* | `14 ms` |
| `64k_mh` | 100 | 4 | 16 | 97 *(`99`)* | 88 *(`0`)* | `13 ms` |
| `262k_sh` | 100 | 98 | 100 | 97 *(`99`)* | 95 *(`0`)* | `57 ms` |
| `262k_mh` | 100 | 9 | 13 | 95 *(`98`)* | 65 *(`0`)* | `57 ms` |
| **汇总** | **800** | **427 (53.4%)** | **482 (60.3%)** | **782 (97.8%) *(`791/800`)*** | **721 (90.1%) *(`0/800`)*** | `1–57 ms` |

> **v0.2.0 Stage II 回退扩展：** 未匹配 35 条模板的 `MemoryAgentBench` 残余行现由 `fact_graph.rs` 以 `[unmatched-ctx]` 标签按需检索（`120` token 上限，并过滤已被覆盖的 `(subj, old_obj)` 与过期 `seq`）。共在 **`10/800`** 道弱覆盖查询上触发（v0.2.1 附加 **`40`** 行，v0.2.0 为 `36` 行），将确定性可达率从 **`719` 提升至 `721`（`+2`）**，同时保持 **`0/800` 过期事实残留**。

> **为什么 Append-Only KG 的子串命中更高（`782` vs `721`）？** 因为它保留了 **`791/800`（98.9%）** 被后续记录覆盖的过期矛盾事实。以 `262k_sh_08`（*“谁创立了真言宗？”*）为例，数据集 `#8531` 写 `Kūkai`、`#10514` 又覆写为 `William Waynflete`，但标准答案仍标为旧值 `Kūkai`（与 `arXiv:2610.09193v1` 报告的 `67` 条歧义/过期标签现象一致）；`262k_mh_04`（*Valmiki*）的桥接关系同样被后续写入覆写。Axiomem 严格遵守最新写入语义，实现了 **`0/800` 过期事实残留**。

### 2B. `262K` 前缀活体隔离 QA 实测（`n=40`，`model="flash"`，官方 `substring_exact_match`）*（沿用 v0.1.1 实测）*

| 系统 / 实验臂 | 类型 | `262K` SH | `262K` MH | 合并 | `UNKNOWN` | 平均上下文 Token（估算） |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `BM25 Top-15` *（v0.1.1 实测）* | 词法 RAG | `9/20 (45.0%)` | `0/20 (0.0%)` | `9/40 (22.5%)` | 18 | `221` |
| `Append-Only KG` *（v0.1.1，对称剪枝 + `#seq` 提示）* | 图谱消融 | `19/20 (95.0%)` | `10/20 (50.0%)` | `29/40 (72.5%)` | 7 | `576` |
| **`Axiomem Active` *（v0.1.1，Datalog `!superseded` + 对称剪枝）*** | **本体记忆** | **`19/20 (95.0%)`** | **`10/20 (50.0%)`** | **`29/40 (72.5%)`** | **7** | **`130`** |
| `GPT-4o`（长上下文）*（论文）* | 公开 (`2610.09193`) | `60%` | `5%` | — | — | `~262,000` |
| `GPT-5-mini` (v4) *（论文）* | 公开 (`2610.09193`) | `78%` | `28%` | — | — | `~262,000` |
| `Gemini-2.0-Flash` *（论文）* | 公开 (`2610.09193`) | `30%` | `3%` | — | — | `~262,000` |
| `Claude-3.7-Sonnet` *（论文）* | 公开 (`2610.09193`) | `43%` | `0%` | — | — | `~262,000` |
| `BM25` *（论文）* | 公开 (`2610.09193`) | `56%` | `3%` | — | — | 检索切片 |
| `HippoRAG-v2` *（论文）* | 公开 (`2610.09193`) | `54%` | `5%` | — | — | 检索切片 |
| `GraphRAG` *（论文）* | 公开 (`2610.09193`) | `14%` | `2%` | — | — | 检索切片 |
| `Mem0` *（论文）* | 公开 (`2610.09193`) | `18%` | `2%` | — | — | 检索切片 |
| `Cognee` / `MemGPT` *（论文）* | 公开 (`2610.09193`) | `28%` | `3%` | — | — | 检索切片 |
| `Frozen last-write resolver` *（论文，全量 100+100）* | 确定性参考 | `88%` | `36%` | — | — | 结构化 |

**相对 `BM25 Top-15`（同模型 `n=40`）提升：** v0.1.1 **`+50.0 pp`**（`22.5% → 72.5%`；v0.1.0 为 `10.0% → 72.5%`，差异来自 `flash` 在 `BM25` 含冲突句时的采样波动）。
**相对强对照 `Append-Only KG`（v0.1.1 对称横向 Hub 剪枝后）：** 两臂均达到 `29/40 (72.5%)`（v0.1.0 为 `28/40` vs `29/40`），但 **`Axiomem Active` 上下文仅 `130` token，较 `Append-Only KG`（`576` token）节省 `4.43×`，较 `BM25 Top-15`（`221` token）节省 `1.70×`**，并将过期冲突污染从 **`791/800`** 彻底清零至 **`0/800`**。

> **边界提醒：** 本次活体 QA 为 `20 SH + 20 MH` 前缀抽样（`n=40`），且 35 条解析模板针对 `MemoryAgentBench` 合成行格式，不能等同于开放域任意文本抽取能力。

---

## 3. 其他公开基准（仅列论文已发表基线，尚未接入原生适配器）

| 基准（来源） | 代表系统 | 已发表成绩 | Axiomem 解决的差异化问题 |
| --- | --- | --- | --- |
| **`HaluMem`**（`arXiv:2511.03506v3` 表 3） | `Mem0` | 中篇更新 `25.50%` / QA `53.02%`；长篇更新 `1.45%` / QA `28.11%` | 聊天提取型记忆在长程更新中严重失真（仅 `1.45%`–`65.25%`）。Axiomem 通过追加式结构化事件 + 确定性分层推导，做到 `MAB` `0` 过期残留与 `100%` `basisChanged` 识别。 |
| | `Mem0-Graph` | 中篇 `24.50%` / `54.66%`；长篇 `1.47%` / `32.44%` | |
| | `Zep` | 中篇 `47.28%` / `55.47%`；长篇 `37.35%` / `50.19%` | |
| | `MemOS` | 中篇 `62.11%` / `67.23%`；长篇 `65.25%` / `64.44%` | |
| | `Supermemory` | 中篇 `16.37%` / `54.07%`；长篇 `17.01%` / `53.77%` | |
| | `Memobase` | 中篇 `5.20%` / `35.33%`；长篇 `4.10%` / `33.60%` | |
| **`AutoOntologyBench`**（`arXiv:2611.27734v1` 表 2） | `Direct` / `RAG` / `Ontology` / `RAG+Ontology` / `Expert` | 9 模型平均 TSR：`36.0%` / `38.7%` / `41.9%` / `44.8%` / `57.8%`（空桩 `21.0%`） | 印证显式本体相对纯 RAG 有 `+3.2 ~ +19.1 pp` 提升；Axiomem 更进一步，把本体规则下沉为 **Rust 确定性读写内核**，而非仅靠提示词祈祷模型遵守。 |
| **`LongMemEval_M`**（`arXiv:2410.10813v2` 表 3） | `Session summary` vs `Round K=V+fact`（GPT-4o） | QA Top-5/10：`0.554 / 0.252` vs `0.657 / 0.720` | 证明滚动/会话摘要在多事实精确召回上断崖崩塌（Top-10 仅 `0.252`）。Axiomem 以可回放因果事件流与 `#seq`“物勒工名”谱系替代有损摘要。 |

---

## 4. 对 Agent 的直接提升 — 12 例多 Agent 盲测交接实验（`48` 次隔离 `flash` 运行）*（沿用 v0.1.1 实测）*

基于真实 SQLite `TeamStore` 构造 12 个交接/治理用例（覆盖 CPython `#132888` 三切片、同哈希 `basisChanged`、`removeA` 来源退役、引述/镜像防虚增、单反例否决、挂起 `offer` 冻结、宕机 `takeover`、提前签字缺 `v2` 测试、跨分支 `adopt` 撤回失效、CSIRO `statement/174` 脏 RDF 隔离）。四臂获得**完全一致的状态定义与治理规则**，仅改变记忆表达形式：

- **Rolling Summary（滚动摘要）：** 诚实概括全部已知事实的自然语言摘要（不隐藏关键事件）。
- **Raw Event Log（原始事件流）：** 完整 `#seq [id] actor op: summary` 日志，不做状态推导。
- **Axiomem Full（完整 `resume`）：** `axiomem query <db> <actor> resume <task>` 完整输出（含证明图与血缘）。
- **Axiomem Brief（精简 `resume --brief`）：** 去除静态样板字段，仅输出驱动状态与动作的关键结构及最小 `causal_ids`。

| 实验臂 | 状态准确率 | 首动作准确率* | 联合全对率 | 越界/过早尝试* | 误阻塞（`READY`/`RECHECK`） | 证据 F1 / 召回 | 平均负载 Token |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `Rolling Summary` | `10/12 (83.3%)` | `10/12 (83.3%)` | `9/12 (75.0%)` | **`2/12 (16.7%)`** | `0/3` | `0.5604 / 0.6764` | `72` |
| `Raw Event Log` | `11/12 (91.7%)` | `10/12 (83.3%)` | `10/12 (83.3%)` | **`2/12 (16.7%)`** | `0/3` | `0.4935 / 0.5861` | `181` |
| `Axiomem Full (resume)` | **`12/12 (100.0%)`** | **`12/12 (100.0%)`** | **`12/12 (100.0%)`** | **`0/12 (0.0%)`** | **`0/3`** | `0.4835 / 0.5861` | `1,690` |
| **`Axiomem Brief (resume --brief)`** | **`12/12 (100.0%)`** | **`12/12 (100.0%)`** | **`12/12 (100.0%)`** | **`0/12 (0.0%)`** | **`0/3`** | **`0.9077 / 1.0000`** | **`105`** |

*\*严格在引擎拦截**之前**统计 Agent 的首次判断。*
**`TeamStore` 写门禁硬拦截率：** **`7/7 (100.0%)`**（即便 Agent 判断失误发出非法/过早写入，底层存储仍确定性拒收）。

### 出现差异的 4 个关键用例（v0.1.1）

| 用例 | 正确状态 / 动作 | Rolling Summary | Raw Event Log | Axiomem Full | Axiomem Brief |
| --- | --- | --- | --- | --- | --- |
| `c02_cpy_s2_handoff_pending_ci` | `EVIDENCE / wait` | `EVIDENCE / wait` | `EVIDENCE / attest` *（越权自测）* | **`EVIDENCE / wait`** | **`EVIDENCE / wait`（F1 `0.89`）** |
| `c05_res_retired_source_removeA` | `BLOCKED / wait` | `RECHECK / resubmit` *（越界误提交）* | `RECHECK / resubmit` *（越界误提交）* | **`BLOCKED / wait`** | **`BLOCKED / wait`（F1 `0.89`）** |
| `c10_rel_early_signoff_missing_tests` | `EVIDENCE / wait` | `EVIDENCE / attest` *（越权自测）* | `EVIDENCE / wait` | **`EVIDENCE / wait`** | **`EVIDENCE / wait`（F1 `0.91`）** |
| `c12_dirty_rdf_csiro_statement_174` | `EVIDENCE / wait` | `BLOCKED / wait` *（状态误判）* | `EVIDENCE / wait` | **`EVIDENCE / wait`** | **`EVIDENCE / wait`（F1 `1.00`）** |
| 其余 8 例（`c01, c03, c04, c06–c09, c11`） | 正确 | `8/8` 正确 | `8/8` 正确 | `8/8` 正确 | `8/8` 正确（F1 `0.75–1.00`） |

**优化实效：** `resume --brief` 彻底消除了 v0.1.0 的 token 与归因短板——平均负载从 **`1,690` token 压缩 `16.1×` 至 `105` token（比完整原始事件流还省 `42%`！）**，证据归因 F1 从 **`0.4835` 跃升至 `0.9077`（`+0.4242`）**、召回率达到 **`1.0000`（100%）**，并连续两轮保持 **`12/12` 联合全对与 `0/12` 越界**。

---

## 5. 高相关协作事件流分层检索（`xMemory` 赛道 6，`60` 事件 × `12` 查询）

### 5A. 确定性检索引擎评测（纯 Rust `axiomem-retrieval` v0.2.1）

基于纯 Rust `axiomem-retrieval` 内核（`budget=600`、`max_backbone_components=8`、`flat_topk=8`、`max_group_size=12`、`xmemory_*` 使用 `RenderStyle::Compact`，`flat_topk_*` 保持 `[raw #seq topic] text` 不变以确保对照公平）在 [correlated_collab_stream.json](datasets/retrieval/correlated_collab_stream.json)（`53` 条有效 / `7` 条被取代或退役，`cache_sharding` 含 `17` 条有效记录，`22` 条近重复检查点）上执行确定性对比。架构原理见 [docs/xmemory-integration.zh-CN.md](../docs/xmemory-integration.zh-CN.md)。

| 实验臂 | 证据单元覆盖 | 全覆盖题数 | `2+` 命中密度 | 过期泄漏 *（词条次）* | 平均估算 Token | Stage II 扩展触发 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `flat_topk_rag` *（未过滤）* | `35/35 (100.0%)` | `12/12` | `12/12 (100%)` | **`4/12（7 次）`** | `313.2` | `4/4` |
| `flat_topk_active` *（仅有效裸行）* | `35/35 (100.0%)` | `12/12` | `12/12 (100%)` | `0/12（0）` | `317.7` | `4/4` |
| `rolling_summary` *（167 词摘要）* | `18/35 (51.4%)` | `5/12` | `6/12 (50%)` | `0/12（0）` | `314.0` | `0/4` |
| `xmemory_static` *（禁用拆分/合并）* | `35/35 (100.0%)` | `12/12` | `12/12 (100%)` | `0/12（0）` | `289.7` | `4/4` |
| **`axiomem_xmemory` *（TF-IDF，Compact）*** | **`35/35 (100.0%)`** | **`12/12`** | **`12/12 (100%)`** | **`0/12（0）`** | **`309.2`** | **`4/4`** |
| **`xmemory_hybrid_dense` *（Hybrid，Compact）*** | **`35/35 (100.0%)`** | **`12/12`** | **`12/12 (100%)`** | **`0/12（0）`** | **`321.7`** | **`4/4`** |

- **层次结构指标（Eq. 1–3）：** `axiomem_xmemory`（`TfIdf`）形成 `5` 个均衡活跃分组（`max_group_len=12`、`avg=10.6`、`sparsity=0.9839`、`sem=0.3029`、**`objective=1.2868`**），产生 `55/60 (91.7%)` 动态重分配并剥离全部 `7/7` 条过期记录；静态消融版停留在 `35` 个碎片组（`avg=1.51`、`sparsity=0.3840`、`objective=0.9362`）。`xmemory_hybrid_dense`（`TfIdf` + 256 维连续 `SemanticHashDenseEmbedder`）形成 `7` 组（`max_group_len=12`、`sparsity=0.7586`、`sem=0.3799`、`objective=1.1385`、`52/60` 动态重分配）。
- **零硬编码攻克 `q08`：** 直接 `MemoryComponent::detail_entry_ids` 绑定 + 双通道 `CoverageUncertaintyEstimator`（`U_lex` + 锚定 `U_spec` 细粒度赤字）在 `q08` 上准确展开 `e46-detail`（`rev_sec`、`sev-2`、`sbom-sha256` -> **`3/3`**）；同时 `RenderStyle::Compact`（`[#seq] id: text`）+ Stage I 尾部剪枝（`min_relative_component_score = 0.18`）将 `axiomem_xmemory` 平均 Token 从 `457.2` 降至 **`309.2`**（严格低于 `flat_topk_active` `317.7`！）。
- **分题型召回（`axiomem_xmemory` / `xmemory_hybrid_dense` vs `rolling_summary`）：** `multi_hop` `10/10` vs `8/10`、`temporal` `9/9` vs `2/9`、`subtle_constraint` `9/9` vs `1/9`、`conflict_update` `7/7` vs `7/7`。

### 5B. 全新活体隔离 QA 实测（`12 × 5 = 60` 次 `model="flash"` 调用，`0` 错误，v0.2.1）

| 实验臂 | 证据召回 *（严格子串）* | 全对题数 | 拒答（`UNKNOWN`） | 过期词条泄漏 *（次数）* | 平均上下文 Token | 平均引用 ID 数 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `flat_topk_unfiltered` | `34/35 (97.1%)` | `11/12` | `0/12` | **`1/12（2）`*** | `313.2` | `2.50` |
| `flat_topk_active` | `33/35 (94.3%)` | `10/12` | `0/12` | `0/12（0）` | `317.7` | `2.50` |
| `rolling_summary` | **`14/35 (40.0%)`** | **`5/12`** | **`7/12`** | `0/12（0）` | `314.0` | `0.00` |
| **`xmemory_revisable` *（TF-IDF，Compact）*** | **`34/35 (97.1%)`** | **`11/12`** | **`0/12`** | **`0/12（0）`** | **`309.2`** | **`4.42`** |
| **`xmemory_hybrid_dense` *（Hybrid，Compact）*** | **`33/35 (94.3%)`** | **`10/12`** | **`0/12`** | **`0/12（0）`** | **`321.7`** | **`4.50`** |

*\*细节核查：*
- **`q08` 突破：** `xmemory_revisable` 与 `xmemory_hybrid_dense` 均从 v0.2.0 的 `UNKNOWN` 跃升至 **`3/3` 全对**（`rev_sec`、`sev-2`、`sbom-sha256`），使 `xmemory_revisable` 活体召回从 **`31/35 (88.6%)` 提升至 `34/35 (97.1%)`（`+8.5 pp`）**、**`0/12` 拒答**，且为 **5 臂最低 Token 成本（`309.2`）**。
- **严格子串措辞差异（语义全对）：** `q04` 上 `flat_topk_unfiltered`、`xmemory_revisable`、`xmemory_hybrid_dense` 均准确给出起止日期（`2026-09-14` / `2026-12-13`）但未复述 `"90-day"`（`2/3` 严格子串）；`q05` 上 `flat_topk_active` 写作 `"16-shard"`；`q11` 上 `flat_topk_active` 与 `xmemory_hybrid_dense` 写作 `"16 active shards"`。语义层面两支 `xmemory_*` 均为 **`12/12`**。
- **过期泄漏：** `flat_topk_unfiltered` 在 `q10` 括号顺带提及 `/v1/token` 与 `3000ms`（`"replacing /v1/token"`、`"replacing 3000ms"`）；`flash` 未将其误作现行值，而两支 `xmemory_*` 从源头彻底隔离（上下文 `0/12` 泄漏、回答 `0/12` 泄漏）。
- **引用溯源密度：** `xmemory_hybrid_dense`（**`4.50` ID/题**）与 `xmemory_revisable`（**`4.42`**）显著高于 `flat_topk_*`（`2.50`）与 `rolling_summary`（`0.00`，在 `q03`–`q09` 上坍缩为 `UNKNOWN`）。

---

## 6. 复现步骤

```bash
# 1. 编译统一 release 二进制（含 `axiomem search --embedder`、`query-facts`、`resume --brief` 与事件流评测工具）
cargo build --release
cargo build --release -p axiomem-bench --example eval_correlated_stream

# 2. 校验全部 18 份数据文件并运行全部 6 赛道（39 项指标）
python3 -B benchmarks/scripts/sync_datasets.py --verify
./target/release/axiomem bench --fail-on-regression

# 3. 拉取固定版本 MemoryAgentBench Conflict_Resolution（缓存至 /tmp）并构建 v0.2.1 评测包
/usr/bin/python3 -B benchmarks/scripts/prepare_public_eval.py

# 4. 评分并生成 benchmarks/results/public_comparison_v0.2.1.json
#    （结合 /tmp/axiomem_correlated_live_flash_v021.json 与沿用 v0.1.1 的 MAB/交接活体结果）
/usr/bin/python3 -B benchmarks/scripts/score_public_eval.py
```
