# xMemory 借鉴与检索架构说明

本文档说明 **矩刻（Axiomem）v0.2.1** 如何在纯 Rust crate `crates/axiomem-retrieval` 中吸收 **xMemory**（`arXiv:2602.02007v4`，*"Beyond RAG for Agent Memory: Retrieval by Decoupling and Aggregation"*）的核心思想，同时守住 Axiomem 本地优先、零 LLM 依赖和物勒工名可追溯的工程边界。

---

## 1. 核心诊断：为什么扁平 Top-k RAG 与滚动摘要会失效

多 Agent 协作日志与彼此独立的静态文档库有本质差异：

- **高相关性消息挤占扁平 Top-k 预算。** 连续的进度检查点、金丝雀监控和预发 soak 日志拥有高度相似的词汇。普通余弦 Top-k 检索往往返回多条近重复状态消息，却漏掉关键的互补事实（如现行配置、来源停用记录或故障修复提交）。
- **渐进式摘要抹平早期细节锚点。** 滚动文本压缩能够保留主干结论，但极易吞掉精确的弃用截止日期、合规地域/HSM 绑定要求以及评审否决条件。
- **未过滤的向量索引会泄漏过期状态。** 当超时、分片数、接口路径或 TLS 证明发生替代更新时，扁平相似度检索仍会将已失效版本与当前事实混排返回。
- **纯词法不确定性会在摘要复述查询时提前停止。** 当精简的事件摘要已经覆盖了查询的表层词时，纯词法阶段 II 不确定性可能直接降为零，导致携带日期、错误码、哈希或地域 ID 的关联原文明细未被展开。

xMemory 的核心思路是**先解耦、再聚合**：把连续相关的事件流拆分为带原始片段回溯指针的紧凑语义组件，组织进有界语义分组，再通过两阶段检索（先选互补骨干，再按不确定性收益展开原文）控制噪声与成本。

---

## 2. 吸收内容与主动舍弃内容对照表

| 维度 | Axiomem 吸收的 xMemory 思想 | Axiomem 主动舍弃的默认依赖 |
| --- | --- | --- |
| **结构化拆解** | 将连续片段解耦为强类型 `MemoryComponent`，保留 `segment_id`、`detail_entry_ids` 与 `#seq` 工名指针 | 写入期强制调用 LLM 抽取/改写（论文评测中约需 `421.9k` 构建 tokens） |
| **分组约束** | Fano 容量上限（$n_{\max} = 12$，推论 C.2）、式 (1)–(3) 均衡度 + 内聚度目标、在线 `Attach` / `Split` / `Merge` | 原地覆盖或摘要合并历史记录（Axiomem 保持不可变审计日志） |
| **向量表示** | 可插拔 `Embedder` trait，原生支持稀疏 TF-IDF、连续稠密（`Vec<f32>`）与混合向量 | 强制绑定云端 Embedding API 或 GPU 运行时 |
| **阶段 I 检索** | 式 (4) 次模多样性骨干选择，结合活跃组件、组级 top-$k$ 邻接图与相对相关性尾部剪枝 | 将已替代/撤回/停用的记录作为有效事实混入结果 |
| **阶段 II 展开** | 式 (5) 边际不确定性下降 $\Delta U$ 门控，在 token 预算内按两级顺序回填原文明细 | 默认路径强制依赖代理 LLM 计算 logit 熵 |
| **评估指标** | 关注证据密度（`2-hit` / `multi-hit` 多事实覆盖率）与过期词泄漏计数 | 在未运行对应模型时宣称神经向量或 LLM 排行榜分数 |

---

## 3. 架构与数学概览

`axiomem-retrieval` 严格遵守无环工作区依赖链：

```text
axiomem-ontology -> axiomem-core -> axiomem-retrieval
```

`TeamStore::project_world(at, known)` 提供只读快照，满足 `0 <= at <= known <= head`。按任务检索时，交接决策和证据使用同一份投影。

```mermaid
flowchart LR
    A["World / 事件流"] --> B["解耦<br/>Segment -> MemoryComponent<br/>(#seq + detail_entry_ids)"]
    B --> C["核对记录、评审和证据的有效性"]
    C --> D["Fano 有界分组<br/>Attach / Split (<=12) / Merge"]
    D --> E["阶段 I：式 (4)<br/>次模骨干 + 尾部剪枝"]
    E --> F["阶段 II：式 (5)<br/>两级 U_lex + U_spec 展开"]
    F --> G["紧凑上下文<br/>([#seq] id: text)"]
```

### 3.1 解耦、直连明细指针与物勒工名保留
连续同主题事件构成 `Segment { id, topic, start_seq, end_seq, raw_entry_ids, text }`。其中每条原子记录被解耦为强类型 `MemoryComponent`（`Fact`、`Artifact`、`Checkpoint`、`Attestation`、`Review`、`Handoff`、`Adoption`、`Retirement`、`Event`、`Constraint`）。

自 **v0.2.1** 起，`MemoryComponent` 新增直连溯源明细字段：

```rust
#[serde(default, skip_serializing_if = "Vec::is_empty")]
pub detail_entry_ids: Vec<String>
```

每个组件同时保留 `segment_id`、`#seq` 工名标记以及关联的原始明细记录 ID（例如 `FactStreamIndex::build` 会自动把 `entry.seq == fact.seq` 的活跃原始行关联到 `detail_entry_ids`），保证展开后的证据直接追溯至不可变事件。

`TeamMemoryIndex::for_task` 在分段前限定范围，包括任务自身的工作和约束、当前可用的直接输入、有效采纳的成果，以及这些记录的评审、证据和引用。无关计划和来源任务的负责人变更记录不进入候选集。全团队检索使用 `from_world_with_mode`。

原始条目和组件使用同一套判断。被替代或因输入变更而过时的记录，连同其评审和证据一起退出当前检索。存在争议的本地提交仍可用于排查，`record_usable=false` 表示它还不能作为已验证输入。研究证据标出独立来源组 `root`，转述还标出最初的报告 `original`。后续退役事件影响历史快照时，检索只提供更正指针，不带入后来的原因正文。可用 `record` 和 `trace` 查阅审计历史。

在动态索引中，调用 `detach_superseded` 后，组件对应的原始条目及其独占明细会退出当前检索。其他有效组件引用的共享明细仍可使用。若缓存段落可能带回失效条目，展开时会跳过整段缓存。

### 3.2 原生连续稠密向量与嵌入模式（v0.2.1）
`SparseVec`（同时导出类型别名 `pub type EmbeddingVec = SparseVec;`）提供两个向后兼容的 L2 归一化通道：

```rust
#[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
pub entries: BTreeMap<String, f32>,
#[serde(default, skip_serializing_if = "Vec::is_empty")]
pub dense: Vec<f32>,
```

- `SparseVec::from_dense(&[f32])` 直接写入连续 `dense` 数组并执行 L2 归一化，零 `"d0"` `String`/`BTreeMap` 堆分配。
- `SparseVec::from_hybrid(entries, dense, dense_weight)` 分别按 $\sqrt{1 - w}$ 与 $\sqrt{w}$（$w$ 裁剪至 $[0, 1]$）加权稀疏与稠密通道并归一化；`is_empty`、`norm`、`normalize`、`dot`、`cosine`、`centroid` 统一兼容两类通道。
- `EmbedderMode`（`#[serde(rename_all = "snake_case")]`，`FromStr` 接受 `"tfidf"`、`"dense"`、`"hybrid"`）提供三种零 LLM 确定性本地后端：
  - **`EmbedderMode::TfIdf`（默认）** — `TfIdfCharWordEmbedder`：英文词项、中日韩字符二/三元语法、复合标识符拆分与哈希值，亚线性 TF × 平滑 IDF。
  - **`EmbedderMode::Dense`** — `SemanticHashDenseEmbedder`：确定性带符号 Johnson–Lindenstrauss 多哈希投影（默认 `256` 维），覆盖英文词干（`-ing`、`-ed`、`-es`、`-s`、`-ation`、`-tion`、`-ment`、`-ity`、`-ly`）、边界填充字符 3/4-gram、CJK n-gram 与局部词二元组（拟合时按语料 IDF 加权），有效匹配 `"vetoes"` ↔ `"veto"`、`"deprecation"` ↔ `"deprecated"` 等词形变体。
  - **`EmbedderMode::Hybrid`** — `HybridEmbedder<S = TfIdfCharWordEmbedder, D = SemanticHashDenseEmbedder>`：通过 `SparseVec::from_hybrid` 融合精确词法与词形稠密哈希（默认 `dense_weight: 0.35`）。

`TeamMemoryIndex` 新增 `from_world_with_mode`、`from_world_with_embedder` 与 `search_store_with_mode`，同时保留 `from_world` 与 `search_store` 的向后兼容性。

### 3.3 Fano 有界动态分组（式 1–3）
依据 xMemory 推论 C.2，单个分组上限设为 $n_{\max} = 12$（`max_group_size: 12`），以限制高相关流下的路由混叠误差。设活跃分组划分 $P = \{C_1, \dots, C_K\}$、活跃组件总数 $N$、组质心 $\mu_k$：

- **均衡正则项（式 2）：**

$$\text{SparsityScore}(P) = \frac{N^2}{K \sum_{k=1}^{K} n_k^2}$$

- **带分离加权的语义内聚项（式 3）：**

$$\text{SemScore}(P) = \frac{1}{K} \sum_{k=1}^{K} \left[ \frac{1}{n_k} \sum_{i \in C_k} \cos(x_i, \mu_k) \cdot g(s_k) \right]$$

其中 $s_k = \max_{j \neq k} \cos(\mu_k, \mu_j)$，$\bar{s} = \operatorname{median}(\{s_k\})$，$\sigma = \operatorname{median}(|s_k - \bar{s}|) + 10^{-6}$，$g(s_k) = \exp\!\left(-\frac{(s_k - \bar{s})^2}{2\sigma^2}\right)$（当 $K \le 1$ 时取 $g = 1$）。

- **综合目标（式 1）：**

$$f(P) = \text{SparsityScore}(P) + \text{SemScore}(P)$$

在线维护同时维护组间 top-`knn_k`（`10`）余弦近邻链接，并执行三类操作：
1. **`Attach`**：若最近活跃组质心余弦相似度 $\ge$ `attach_threshold`（`0.60`）则并入，否则新建分组。
2. **`Split`**：启用 `enable_split` 且 $|C_k| > 12$ 时拆分超限分组（`split_cluster_threshold: 0.65`），累计 `dynamic_reassignments`。
3. **`Merge`**：启用 `enable_merge` 时，仅在合并后不超出 $n_{\max}$、相似度 $\ge$ `merge_threshold`（`0.65`）且 $f(P)$ 不退化的前提下合并相邻小组。

### 3.4 两阶段检索、特异性感知展开与紧凑渲染（式 4–5）

两个阶段共用同一份预算，按最终 `data.rendered_context` 的 Unicode 字符数除以 4 向上取整，计入出处、当前样式打印的元数据与换行。阶段 I 跳过放不下的行。若首条命中太长且空间允许，会保留开头和匹配位置附近的节选，加上省略号及 `excerpt` 标签。阶段 II 只能使用剩余空间。预算极小时文本可为空。交接摘要 `data.resume` 和 JSON 元数据另计。`--compact` 只改变 JSON 的排版。

- **阶段 I — 次模骨干与尾部剪枝（式 4）：** 取查询最匹配的组与组件并经组级 kNN 扩展形成候选池（`candidate_pool_size: 20`），再在 `max_backbone_groups: 6`、`max_backbone_components: 12` 限制内贪心最大化：

$$\sum_{u \in \Delta(i; R)} \frac{w_{iu}}{Z} + \tilde{s}(q, i)$$

其中 $\Delta(i; R) = (\{i\} \cup N(i)) \setminus C(R)$ 奖励尚未覆盖的邻域信息，$\tilde{s}(q, i) \in [0, 1]$ 为归一化查询相似度。在 **v0.2.1** 中，`select_backbone` 与 `greedy_eq4_select` 增加两项噪声过滤：
  - 绝对余弦下限：`0.08` 仅适用于纯稠密向量（`vec.has_dense() && vec.entries.is_empty()`），稀疏与混合向量保留词法下限（`select_backbone` 为 `1e-4`，`flat_topk_retrieve_with` / `count_matching_superseded` 为 `0.0`）。
  - 相对尾部剪枝：在选定最高分项（$\tilde{s} = 1.0$）后，跳过低于 `RetrievalConfig::min_relative_component_score`（默认 `0.18`）的组件和低于 `0.15` 的分组，减少低信息量长尾项。

- **阶段 II — 两级特异性感知展开（式 5）：** 按两级顺序评估活跃原始明细，仅当边际不确定性下降超过 `min_uncertainty_reduction`（`0.01`）且按当前 `RenderStyle` 估算的 token 数（`chars / 4`）不超出 `default_token_budget`（`250`）时纳入上下文：

$$\Delta U = U(C, q) - U(C \cup \{s\}, q) > \tau$$

  - **Tier 1：** 由阶段 I 选中组件的 `detail_entry_ids` 直接指向的活跃 `RawEntry`（按父组件 `score` 降序排列）。
  - **Tier 2：** 选中组件所属 `seg.raw_entry_ids` 中的其余活跃同段记录，跳过文本完全重复项以及与现有上下文词集合 Jaccard 相似度 $\ge 0.62$ 的近重复消息（除非它直接覆盖了新的未命中查询词 $\Delta U_{\text{lex}} > 0$）。

- **双通道 `CoverageUncertaintyEstimator`（v0.2.1）：** 保持 100% 确定性与零 LLM，严格满足非空查询 $U(q \mid \emptyset) = 1.0$、空查询 $U(\text{""} \mid C) = 0.0$ 与随片段增加单调不增：

$$U(q \mid C) = (1 - \beta(q))\,U_{\text{lex}}(q \mid C) + \beta(q)\,U_{\text{spec}}(q \mid C)$$

  - $U_{\text{lex}}(q \mid C)$：带轻量词干匹配的 IDF 加权未覆盖查询实词比例。
  - $\beta(q) \in [0.0, 0.35]$：含 `?` 或通用疑问/特异性提示词（如 `when`、`what`、`which`、`how`、`exact`、`condition`、`threshold`、`date`、`cause`、`commit`、`region`、`rate`、`timeout` 或中文 `何时`/`什么`/`条件`/`阈值`/`原因` 等）时取 `0.35`；其余实词数 $\ge 3$ 的查询取 `0.20`；无疑问词的 1–2 词纯关键词探测取 `0.0`。
  - $U_{\text{spec}}(q \mid C) = \frac{1}{1 + 0.55\,M_{\text{spec}}(q, C)}$：$M_{\text{spec}}$ 累计上下文中未出现在查询里的新结构化特异性词元（含数字、内部技术分隔符 `-`/`_`/`/`/`:`/`.` 或长度 $\ge 3$ 的全大写缩写），并按最大主题锚点重合度 $\operatorname{anchor}(q, p)$ 追踪以保证单调不增（无重合时贡献 `0.0`，无关填充文本得到 $\Delta U = 0$）。这既避免了摘要复述查询导致的提前停机，也继续压制近重复 soak 进度噪声。

- **紧凑与详尽渲染（`RenderStyle`，v0.2.1）：** `RetrievalConfig::render_style` 默认为 `RenderStyle::Compact`（`#[serde(rename_all = "snake_case")]`），旨在把上下文 token 开销压至 `flat_topk_active` 以下并完整保留 `[#seq]` 工名标记：
  - 组件：`[#seq] id: text`
  - 展开片段：`[#start_seq..end_seq] id: text`
  - 展开明细（存在骨干时）：`[#seq] id: text`
  - 扁平 Top-k 对照原始行（无骨干时）：`[raw #seq topic] text`（保持不变以便公平对照）
  - 完整元数据格式（含 `kind`、`id=`、`by=`、`seg=`、`tags=[]`）仍可通过 `render_context_verbose()` / `--verbose-context`（`RenderStyle::Verbose`）获取。

### 3.5 配套基准数据集与证据密度指标

团队索引把 `cite` 转述保留给精确 ID 或序号查询。普通排序和第二阶段展开均跳过这些转述，因此同一原始出处不会因为反复引用而增加权重或挤掉原始测量。查旧转述使用 `audit`。查询审批意见仍能命中评审本身。[转述压力测试](../benchmarks/scripts/evidence_pressure.py)将三种检索模式与最近历史、关键词重合、按此案例规则手工筛选有效原始证据三种方法对照。必须在同一行找到原始 ID 和正确读数才算命中。这项指标仅衡量证据是否可见。

[SQLite 回放用例](../crates/axiomem-bench/src/track_retrieval/team_context.rs) 为工作流、研究与发布的 12 个任务快照手工列出了有效事件和预期证据，并用三种嵌入模式、两种样式和三档预算检查输出长度。下述固定事件流单独评估排序和展开。

为支持离线复现，Axiomem 提供 [correlated_collab_stream.json](../benchmarks/datasets/retrieval/correlated_collab_stream.json)（`correlated-collab-stream-v1`，MIT 许可）：包含 6 个工作段共 60 条时序事件、7 条已替代/停用记录、22 条近重复状态消息、`cache_sharding` 段内 17 条活跃事件（强制触发 $n_{\max} = 12$ 拆分）、12 个多类型查询（`multi_hop` / `temporal` / `subtle_constraint` / `conflict_update` 各 3 个，其中 4 个需阶段 II `segment_detail` 展开），以及用于对照压缩损失的 `rolling_summary` 摘要。

评估除常规召回外，还统计**证据密度**——每条查询 `required_evidence_units` 的 `2-hit` 与完整 **`multi-hit`** 覆盖率，以及 **`forbidden_stale_terms` 过期词泄漏率**（目标为 `0`）。

> **基线说明（v0.2.0）：** 在此前记录的 `v0.2.0` 基线（引入上述 v0.2.1 机制之前）中，`axiomem_xmemory` 达到 `34/35` 证据单元召回、`0/12` 过期词泄漏（对比未过滤 `flat_topk_rag` 的 `4/12` 查询 / `7` 词泄漏），旧版详尽渲染下平均 `457.2` tokens。已发布的 `v0.2.1` 确定性与实时评测结果见 [PUBLIC_COMPARISON.zh-CN.md](../benchmarks/PUBLIC_COMPARISON.zh-CN.md)。

---

## 4. 扩展指南

开发者无需修改 `axiomem-core` 或 Datalog 本体规则，即可接入自定义稠密神经编码器、预计算向量缓存、混合检索管线或 LLM 不确定性估计器。

### 4.1 接入自定义稠密 `Embedder` 或 `FnDenseEmbedder`
`Embedder::embed` 返回 L2 归一化的 `SparseVec`，外部稠密向量可通过 `SparseVec::from_dense` 直接写入连续 `dense` 数组：

```rust
use axiomem_retrieval::{Embedder, FnDenseEmbedder, SparseVec};

pub struct DenseEmbedder;

impl Embedder for DenseEmbedder {
    fn embed(&self, text: &str) -> SparseVec {
        let vec_f32: Vec<f32> = call_encoder(text); // 例如 384 维或 1024 维
        SparseVec::from_dense(&vec_f32)
    }
}

// 也可直接包装闭包：
let fn_embedder = FnDenseEmbedder::new(|text| call_encoder(text));
```

离线或可复现评测可使用 `PrecomputedDenseEmbedder` 加载 `{ "原文或sha256:hex": [f32, ...] }` JSON 映射（支持可选回退 `Box<dyn Embedder>`）；`HybridEmbedder` 可通过 `SparseVec::from_hybrid` 融合任意稀疏与稠密 `Embedder`。

### 4.2 接入自定义 `UncertaintyEstimator`
可用代理 LLM logprob 熵或重排模型置信度替换默认双通道覆盖率估计器：

```rust
use axiomem_retrieval::UncertaintyEstimator;

pub struct LogprobUncertainty;

impl UncertaintyEstimator for LogprobUncertainty {
    fn uncertainty(&self, query: &str, context_texts: &[&str]) -> f32 {
        let joined = context_texts.join("\n");
        let entropy: f32 = score_answer_entropy(query, &joined);
        entropy.clamp(0.0, 1.0)
    }
}
```

---

## 5. 坦诚边界与后续路线

**v0.2.1 当前边界：**
- `TfIdfCharWordEmbedder` 是零外部依赖的词法/字符表示；`SemanticHashDenseEmbedder` 在连续 `Vec<f32>` 上提供确定性词干与子词哈希投影，不含预训练神经权重。两者结合（`HybridEmbedder`）擅长精确标识符与词形变体匹配，**不等同于**深度跨句语义改写理解。
- `CoverageUncertaintyEstimator` 在 `[0, 1]` 区间融合 IDF 加权词法覆盖与锚定结构化特异性（`U_lex` + `U_spec`），**不是**神经网络 token 级 logit 熵。
- `chars / 4` 是快速确定的 token 近似值，不等价于特定模型的 BPE 分词计数。

**后续路线：**
- 以可选 Cargo feature 形式接入本地 ONNX 稠密嵌入（如 `bge-small` / `e5-small`），复用 `FnDenseEmbedder` / `PrecomputedDenseEmbedder`。
- 以非默认 feature 形式提供代理 LLM 熵估计适配器。
- 扩充更长周期、多会话、跨语言改写基准与公开基线对照。
