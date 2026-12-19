# xMemory Integration & Retrieval Architecture

This document describes how **Axiomem (v0.2.0)** adapts core ideas from **xMemory** (`arXiv:2602.02007v4`, *"Beyond RAG for Agent Memory: Retrieval by Decoupling and Aggregation"*) inside the pure-Rust `crates/axiomem-retrieval` crate — while preserving Axiomem's local-first, zero-LLM-dependency, provenance-accountable guarantees.

---

## 1. Core Diagnosis: Why Flat Top-k RAG and Summarization Fail

Multi-agent collaboration logs differ sharply from independent document collections:

- **High correlation floods flat Top-k RAG.** Continuous status checkpoints, canary monitors, and soak checks share nearly identical vocabulary. Standard cosine Top-k retrieval wastes budget returning near-duplicate progress updates while missing orthogonal facts (e.g., active configuration, retirement events, or incident fixes).
- **Progressive summarization erases subtle anchors.** Rolling prose compaction preserves headline outcomes, yet naturally drops exact deprecation cutoffs, hardware/region pinning rules, and reviewer veto conditions.
- **Unfiltered vector indices leak superseded truth.** When a timeout, shard count, endpoint, or TLS attestation is replaced, flat similarity search continues surfacing the invalidated version beside (or instead of) the current one.

xMemory addresses the structural mismatch by **decoupling before aggregation**: break correlated streams into typed, compact memory components retaining back-pointers to raw episodes, organize them into bounded semantic groups, then retrieve in two stages (diverse backbone first, uncertainty-gated raw expansion second).

---

## 2. What Axiomem Absorbs vs. What Axiomem Intentionally Rejects

| Dimension | Axiomem Absorbs from xMemory | Axiomem Intentionally Rejects (Default Backend) |
| --- | --- | --- |
| **Structuring** | Decoupling correlated episodes into typed `MemoryComponent`s linked to source `Segment`s and `#seq` Maker's Marks | LLM-driven extraction/rewriting loops at ingestion (xMemory reports ~`421.9k` construction tokens in its evaluation setting) |
| **Clustering** | Fano-bounded groups ($n_{\max} = 12$, Corollary C.2), Eq. (1)–(3) balance + cohesion objective, online `Attach` / `Split` / `Merge` | Silent in-place deletion or prose merging of historical records (Axiomem keeps immutable audit history) |
| **Embeddings** | Pluggable `Embedder` trait operating on L2-normalized vector similarity | Mandatory cloud embedding API lock-in or GPU runtime |
| **Stage I Retrieval** | Eq. (4) submodular diversity backbone over active components and top-$k$ cosine group links | Returning invalidated/superseded records alongside active truth |
| **Stage II Expansion** | Eq. (5) marginal uncertainty reduction $\Delta U$ gating raw `Segment` expansion within a token budget | Mandatory proxy-LLM logit-entropy scoring in the default retrieval path |
| **Evaluation** | Evidence density (`2-hit` / `multi-hit` multi-fact coverage) alongside stale-term leak tracking | Claiming neural-embedding or LLM-prompting leaderboard parity without running those models |

---

## 3. Architecture & Mathematical Overview

`axiomem-retrieval` obeys the acyclic workspace dependency DAG:

```text
axiomem-ontology -> axiomem-core -> axiomem-retrieval
```

`axiomem-core` adds only a read-only projection helper (`TeamStore::project_world(at, known)`) so retrieval respects bi-horizon time (`0 <= at <= known <= head`) without mutating ontology semantics.

```mermaid
flowchart LR
    A["World / Event Stream"] --> B["Decouple<br/>Segment -> MemoryComponent (#seq)"]
    B --> C["Active Ontology Gate<br/>detach_superseded"]
    C --> D["Fano-Bounded Groups<br/>Attach / Split (<=12) / Merge"]
    D --> E["Stage I: Eq. (4)<br/>Submodular Backbone"]
    E --> F["Stage II: Eq. (5)<br/>Delta-U Segment Expansion"]
    F --> G["Compact Context<br/>with Maker's Marks"]
```

### 3.1 Decoupling & Maker's Mark Preservation
Each contiguous episode forms a `Segment { id, topic, start_seq, end_seq, raw_entry_ids, text }`. Atomic records are decoupled into typed `MemoryComponent`s (`Fact`, `Artifact`, `Checkpoint`, `Attestation`, `Review`, `Handoff`, `Adoption`, `Retirement`, `Event`, `Constraint`). Every component keeps its `segment_id` pointer and `#seq` Maker's Mark so expanded evidence traces straight back to immutable events.

In `TeamMemoryIndex`, supersession status is derived deterministically from Axiomem's ledger state (`world.focus`, `world.removed`, `world.evidence.voided`, `world.evidence.retired`, and `world.evidence.obsolete_vote`). Superseded components are detached via `detach_superseded` — retained for auditability, excluded from active groups and retrieval.

### 3.2 Fano-Bounded Dynamic Grouping (Eq. 1–3)
Following Corollary C.2 in xMemory, branching/group capacity is capped at $n_{\max} = 12$ (`max_group_size: 12`) to bound routing ambiguity in correlated streams. Active partition $P = \{C_1, \dots, C_K\}$ over $N$ active components with centroids $\mu_k$ is evaluated by:

- **Balance (Eq. 2):**

$$\text{SparsityScore}(P) = \frac{N^2}{K \sum_{k=1}^{K} n_k^2}$$

- **Cohesion with Separation Weighting (Eq. 3):**

$$\text{SemScore}(P) = \frac{1}{K} \sum_{k=1}^{K} \left[ \frac{1}{n_k} \sum_{i \in C_k} \cos(x_i, \mu_k) \cdot g(s_k) \right]$$

where $s_k = \max_{j \neq k} \cos(\mu_k, \mu_j)$, $\bar{s} = \operatorname{median}(\{s_k\})$, $\sigma = \operatorname{median}(|s_k - \bar{s}|) + 10^{-6}$, and $g(s_k) = \exp\!\left(-\frac{(s_k - \bar{s})^2}{2\sigma^2}\right)$ (for $K \le 1$, $g = 1$).

- **Combined Objective (Eq. 1):**

$$f(P) = \text{SparsityScore}(P) + \text{SemScore}(P)$$

Online maintenance applies three operations while maintaining top-`knn_k` (`10`) cosine neighbor links across active groups:
1. **`Attach`**: join nearest active centroid if cosine similarity $\ge$ `attach_threshold` (`0.60`); otherwise open a new group.
2. **`Split`**: when $|C_k| > 12$ and `enable_split` is enabled, partition the oversized group (`split_cluster_threshold: 0.65`) and record `dynamic_reassignments`.
3. **`Merge`**: when `enable_merge` is enabled, merge compatible neighboring groups ($\ge$ `merge_threshold: 0.65`) provided the merged size stays $\le n_{\max}$ and $f(P)$ does not regress.

### 3.3 Two-Stage Retrieval (Eq. 4–5)
- **Stage I — Submodular Backbone (Eq. 4):** builds a candidate pool (`candidate_pool_size: 20`) from matching active groups and components expanded through group kNN neighbors, then greedily selects complementary groups/components (capped at `max_backbone_groups: 6`, `max_backbone_components: 12`) maximizing:

$$\sum_{u \in \Delta(i; R)} \frac{w_{iu}}{Z} + \tilde{s}(q, i)$$

where $\Delta(i; R) = (\{i\} \cup N(i)) \setminus C(R)$ rewards newly covered neighborhood mass and $\tilde{s}(q, i) \in [0, 1]$ is normalized query similarity. Near-duplicate checkpoints collapse after the first representative is selected.

- **Stage II — Adaptive Expansion (Eq. 5):** evaluates raw `Segment` / entry details linked to the backbone and admits a candidate $s$ only when marginal uncertainty reduction exceeds `min_uncertainty_reduction` (`0.01`) and estimated tokens (`chars / 4`) stay within `default_token_budget` (`250`):

$$\Delta U = U(C, q) - U(C \cup \{s\}, q) > \tau$$

Expansion halts immediately when no remaining candidate yields positive gain past $\tau$.

### 3.4 Companion Benchmark & Evidence Density Metrics
To evaluate these hypotheses offline without cloud calls, Axiomem v0.2.0 includes [correlated_collab_stream.json](../benchmarks/datasets/retrieval/correlated_collab_stream.json) (`correlated-collab-stream-v1`, MIT, 60 events across 6 segments, 7 superseded/retired items, 22 near-duplicate status checkpoints, 17 active entries in `cache_sharding` to force splitting past $n_{\max} = 12$, 12 queries across `multi_hop` / `temporal` / `subtle_constraint` / `conflict_update` with 4 `needs_segment_expansion` cases, and an honest `rolling_summary` compaction baseline).

Beyond single-hit recall, evaluation tracks **evidence density** — `2-hit` and full **`multi-hit`** coverage of each query's `required_evidence_units` — alongside **`forbidden_stale_terms` leaks** (target: `0`).

---

## 4. Extension Guide

Contributors can swap in dense neural encoders or LLM-based uncertainty estimators without modifying `axiomem-core` or Datalog ontology rules.

### 4.1 Custom Dense `Embedder`
The `Embedder` trait returns an L2-normalized `SparseVec`. Dense float vectors integrate directly via `SparseVec::from_dense`:

```rust
use axiomem_retrieval::{Embedder, SparseVec};

pub struct DenseEmbedder {
    // Wrap your local ONNX/BGE model or HTTP client here.
}

impl Embedder for DenseEmbedder {
    fn embed(&self, text: &str) -> SparseVec {
        let vec_f32: Vec<f32> = call_encoder(text); // e.g., 384-d or 1024-d
        SparseVec::from_dense(&vec_f32)
    }
}
```

### 4.2 Custom `UncertaintyEstimator`
Replace the default coverage estimator with a proxy-LLM logprob or cross-encoder scorer:

```rust
use axiomem_retrieval::UncertaintyEstimator;

pub struct LogprobUncertainty {
    // Wrap a local or remote scoring endpoint returning normalized entropy in [0, 1].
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

## 5. Honest Boundaries & Roadmap

**Current v0.2.0 boundaries:**
- Default embeddings use `TfIdfCharWordEmbedder` — a deterministic, zero-dependency local embedder combining lowercased English tokens, CJK character bigrams/trigrams, split compound identifiers (`backport_314`, `statement/174`, `task:claim`), and hashes with sublinear TF × smooth IDF. It captures exact identifiers and lexical overlap well, **not** deep paraphrase semantics.
- Default uncertainty uses `CoverageUncertaintyEstimator` (IDF-weighted uncovered query-term ratio in `[0, 1]`), **not** neural token-level entropy.
- `chars / 4` token budgeting is a fast, deterministic approximation rather than a model-specific BPE tokenizer.

**Planned roadmap:**
- Optional Cargo feature flag for local ONNX dense embeddings (`bge-small` / `e5-small`).
- Optional proxy-LLM entropy estimator adapter behind a non-default feature flag.
- Longer multi-session longitudinal benchmarks with cross-lingual paraphrase queries and official baseline comparisons.
