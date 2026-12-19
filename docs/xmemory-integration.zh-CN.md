# xMemory 借鉴与检索架构说明

本文档说明 **矩刻（Axiomem）v0.2.0** 如何在纯 Rust crate `crates/axiomem-retrieval` 中吸收 **xMemory**（`arXiv:2602.02007v4`，*"Beyond RAG for Agent Memory: Retrieval by Decoupling and Aggregation"*）的核心思想，同时守住 Axiomem 本地优先、零 LLM 依赖和物勒工名可追溯的工程边界。

---

## 1. 核心诊断：为什么扁平 Top-k RAG 与滚动摘要会失效

多 Agent 协作日志与彼此独立的静态文档库有本质差异：

- **高相关性消息挤占扁平 Top-k 预算。** 连续的进度检查点、金丝雀监控和预发 soak 日志拥有高度相似的词汇。普通余弦 Top-k 检索往往返回多条近重复状态消息，却漏掉关键的互补事实（如现行配置、来源停用记录或故障修复提交）。
- **渐进式摘要抹平早期细节锚点。** 滚动文本压缩能够保留主干结论，但极易吞掉精确的弃用截止日期、合规地域/HSM 绑定要求以及评审否决条件。
- **未过滤的向量索引会泄漏过期状态。** 当超时、分片数、接口路径或 TLS 证明发生替代更新时，扁平相似度检索仍会将已失效版本与当前事实混排返回。

xMemory 的核心思路是**先解耦、再聚合**：把连续相关的事件流拆分为带原始片段回溯指针的紧凑语义组件，组织进有界语义分组，再通过两阶段检索（先选互补骨干，再按不确定性收益展开原文）控制噪声与成本。

---

## 2. 吸收内容与主动舍弃内容对照表

| 维度 | Axiomem 吸收的 xMemory 思想 | Axiomem 主动舍弃的默认依赖 |
| --- | --- | --- |
| **结构化拆解** | 将连续片段解耦为强类型 `MemoryComponent`，保留 `segment_id` 与 `#seq` 工名指针 | 写入期强制调用 LLM 抽取/改写（论文评测中约需 `421.9k` 构建 tokens） |
| **分组约束** | Fano 容量上限（$n_{\max} = 12$，推论 C.2）、式 (1)–(3) 均衡度 + 内聚度目标、在线 `Attach` / `Split` / `Merge` | 原地覆盖或摘要合并历史记录（Axiomem 保持不可变审计日志） |
| **向量表示** | 可插拔 `Embedder` trait，基于 L2 归一化向量计算余弦相似度 | 强制绑定云端 Embedding API 或 GPU 运行时 |
| **阶段 I 检索** | 式 (4) 次模多样性骨干选择，结合活跃组件与组级 top-$k$ 邻接图 | 将已替代/撤回/停用的记录作为有效事实混入结果 |
| **阶段 II 展开** | 式 (5) 边际不确定性下降 $\Delta U$ 门控，在 token 预算内按需回填原始 `Segment` | 默认路径强制依赖代理 LLM 计算 logit 熵 |
| **评估指标** | 关注证据密度（`2-hit` / `multi-hit` 多事实覆盖率）与过期词泄漏计数 | 在未运行对应模型时宣称神经向量或 LLM 排行榜分数 |

---

## 3. 架构与数学概览

`axiomem-retrieval` 严格遵守无环工作区依赖链：

```text
axiomem-ontology -> axiomem-core -> axiomem-retrieval
```

`axiomem-core` 仅新增只读投影接口 `TeamStore::project_world(at, known)`，确保检索遵守双时间视界（`0 <= at <= known <= head`），不改动任何本体规则语义。

```mermaid
flowchart LR
    A["World / 事件流"] --> B["解耦<br/>Segment -> MemoryComponent (#seq)"]
    B --> C["活跃态本体门控<br/>detach_superseded"]
    C --> D["Fano 有界分组<br/>Attach / Split (<=12) / Merge"]
    D --> E["阶段 I：式 (4)<br/>次模多样性骨干"]
    E --> F["阶段 II：式 (5)<br/>Delta-U 原文展开"]
    F --> G["带工名标记的紧凑上下文"]
```

### 3.1 解耦与物勒工名保留
连续同主题事件构成 `Segment { id, topic, start_seq, end_seq, raw_entry_ids, text }`。其中每条原子记录被解耦为强类型 `MemoryComponent`（`Fact`、`Artifact`、`Checkpoint`、`Attestation`、`Review`、`Handoff`、`Adoption`、`Retirement`、`Event`、`Constraint`），并显式携带 `segment_id` 与 `#seq` 工名标记，保证回溯链条完整。

在 `TeamMemoryIndex` 中，失效状态直接由 Axiomem 账本投影（`world.focus`、`world.removed`、`world.evidence.voided`、`world.evidence.retired` 与 `world.evidence.obsolete_vote`）确定性推导。已替代组件通过 `detach_superseded` 从活跃分组摘除——审计记录完整保留，但绝不进入活跃检索。

### 3.2 Fano 有界动态分组（式 1–3）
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

### 3.3 两阶段检索（式 4–5）
- **阶段 I — 次模骨干选择（式 4）：** 取查询最匹配的组与组件并经组级 kNN 扩展形成候选池（`candidate_pool_size: 20`），再在 `max_backbone_groups: 6`、`max_backbone_components: 12` 限制内贪心最大化：

$$\sum_{u \in \Delta(i; R)} \frac{w_{iu}}{Z} + \tilde{s}(q, i)$$

其中 $\Delta(i; R) = (\{i\} \cup N(i)) \setminus C(R)$ 奖励尚未覆盖的邻域信息，$\tilde{s}(q, i) \in [0, 1]$ 为归一化查询相似度。近重复检查点在入选代表项后会被自然抑制。

- **阶段 II — 自适应展开（式 5）：** 针对骨干关联的原始 `Segment` / 明细上下文，仅当边际不确定性下降超过 `min_uncertainty_reduction`（`0.01`）且估算 token 数（`chars / 4`）不超出 `default_token_budget`（`250`）时才纳入上下文：

$$\Delta U = U(C, q) - U(C \cup \{s\}, q) > \tau$$

一旦没有候选片段带来高于 $\tau$ 的净收益，立即提前终止。

### 3.4 配套基准数据集与证据密度指标
为支持离线复现，v0.2.0 新增 [correlated_collab_stream.json](../benchmarks/datasets/retrieval/correlated_collab_stream.json)（`correlated-collab-stream-v1`，MIT 许可）：包含 6 个工作段共 60 条时序事件、7 条已替代/停用记录、22 条近重复状态消息、`cache_sharding` 段内 17 条活跃事件（强制触发 $n_{\max} = 12$ 拆分）、12 个多类型查询（`multi_hop` / `temporal` / `subtle_constraint` / `conflict_update` 各 3 个，其中 4 个需阶段 II `segment_detail` 展开），以及用于对照压缩损失的 `rolling_summary` 摘要。

评估除常规召回外，还统计**证据密度**——每条查询 `required_evidence_units` 的 `2-hit` 与完整 **`multi-hit`** 覆盖率，以及 **`forbidden_stale_terms` 过期词泄漏率**（目标为 `0`）。

---

## 4. 扩展指南

开发者无需修改 `axiomem-core` 或 Datalog 本体规则，即可用约 15 行代码接入自定义向量编码器或不确定性估计器。

### 4.1 接入自定义稠密 `Embedder`
`Embedder` trait 返回 L2 归一化的 `SparseVec`，外部稠密向量可通过 `SparseVec::from_dense` 直接转换：

```rust
use axiomem_retrieval::{Embedder, SparseVec};

pub struct DenseEmbedder {
    // 封装本地 ONNX / BGE 编码器或外部 HTTP 客户端。
}

impl Embedder for DenseEmbedder {
    fn embed(&self, text: &str) -> SparseVec {
        let vec_f32: Vec<f32> = call_encoder(text); // 例如 384 维或 1024 维
        SparseVec::from_dense(&vec_f32)
    }
}
```

### 4.2 接入自定义 `UncertaintyEstimator`
可用代理 LLM logprob 熵或重排模型置信度替换默认覆盖率估计器：

```rust
use axiomem_retrieval::UncertaintyEstimator;

pub struct LogprobUncertainty {
    // 封装返回 [0, 1] 归一化熵值的本地或远程评分服务。
}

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

**v0.2.0 当前边界：**
- 默认编码器 `TfIdfCharWordEmbedder` 是零外部依赖的确定性局部词/字符表示，支持英文词项、中日韩字符二/三元语法、复合标识符拆分（`backport_314`、`statement/174`、`task:claim`）以及哈希值，采用亚线性 TF × 平滑 IDF；它擅长精确标识符与词法重合匹配，**不等同于**深度语义改写理解。
- 默认不确定性估计器 `CoverageUncertaintyEstimator` 计算 IDF 加权的未覆盖查询词比例（`[0, 1]`），**不是**神经网络 token 级 logit 熵。
- `chars / 4` 是快速确定的 token 近似值，不等价于特定模型的 BPE 分词计数。

**后续路线：**
- 以可选 Cargo feature 形式支持本地 ONNX 稠密嵌入（如 `bge-small` / `e5-small`）。
- 以非默认 feature 形式提供代理 LLM 熵估计适配器。
- 扩充更长周期、多会话、跨语言改写基准与公开基线对照。
