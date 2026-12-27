# xMemory Integration & Retrieval Architecture

This document describes how **Axiomem (v0.2.1)** adapts core ideas from **xMemory** (`arXiv:2602.02007v4`, *"Beyond RAG for Agent Memory: Retrieval by Decoupling and Aggregation"*) inside the pure-Rust `crates/axiomem-retrieval` crate — while preserving Axiomem's local-first, zero-LLM-dependency, provenance-accountable guarantees.

---

## 1. Core Diagnosis: Why Flat Top-k RAG and Summarization Fail

Multi-agent collaboration logs differ sharply from independent document collections:

- **High correlation floods flat Top-k RAG.** Continuous status checkpoints, canary monitors, and soak checks share nearly identical vocabulary. Standard cosine Top-k retrieval wastes budget returning near-duplicate progress updates while missing orthogonal facts (e.g., active configuration, retirement events, or incident fixes).
- **Progressive summarization erases subtle anchors.** Rolling prose compaction preserves headline outcomes, yet naturally drops exact deprecation cutoffs, hardware/region pinning rules, and reviewer veto conditions.
- **Unfiltered vector indices leak superseded truth.** When a timeout, shard count, endpoint, or TLS attestation is replaced, flat similarity search continues surfacing the invalidated version beside (or instead of) the current one.
- **Lexical-only uncertainty stops early on summary echoes.** When a concise event summary already repeats a query's surface words, purely lexical Stage II uncertainty can drop to zero before expanding the linked raw detail record holding structured tokens (dates, error codes, hashes, or region IDs).

xMemory addresses the structural mismatch by **decoupling before aggregation**: break correlated streams into typed, compact memory components retaining back-pointers to raw episodes, organize them into bounded semantic groups, then retrieve in two stages (diverse backbone first, uncertainty-gated raw expansion second).

---

## 2. What Axiomem Absorbs vs. What Axiomem Intentionally Rejects

| Dimension | Axiomem Absorbs from xMemory | Axiomem Intentionally Rejects (Default Backend) |
| --- | --- | --- |
| **Structuring** | Decoupling correlated episodes into typed `MemoryComponent`s linked to source `Segment`s, `detail_entry_ids`, and `#seq` Maker's Marks | LLM-driven extraction/rewriting loops at ingestion (xMemory reports ~`421.9k` construction tokens in its evaluation setting) |
| **Clustering** | Fano-bounded groups ($n_{\max} = 12$, Corollary C.2), Eq. (1)–(3) balance + cohesion objective, online `Attach` / `Split` / `Merge` | Silent in-place deletion or prose merging of historical records (Axiomem keeps immutable audit history) |
| **Embeddings** | Pluggable `Embedder` trait with sparse TF-IDF, contiguous dense (`Vec<f32>`), and hybrid vector similarity | Mandatory cloud embedding API lock-in or GPU runtime |
| **Stage I Retrieval** | Eq. (4) submodular diversity backbone over active components, top-$k$ cosine group links, and relative relevance tail pruning | Returning invalidated/superseded records alongside active truth |
| **Stage II Expansion** | Eq. (5) marginal uncertainty reduction $\Delta U$ gating two-tier raw/detail expansion within a token budget | Mandatory proxy-LLM logit-entropy scoring in the default retrieval path |
| **Evaluation** | Evidence density (`2-hit` / `multi-hit` multi-fact coverage) alongside stale-term leak tracking | Claiming neural-embedding or LLM-prompting leaderboard parity without running those models |

---

## 3. Architecture & Mathematical Overview

`axiomem-retrieval` obeys the acyclic workspace dependency DAG:

```text
axiomem-ontology -> axiomem-core -> axiomem-retrieval
```

`TeamStore::project_world(at, known)` supplies a read-only snapshot with `0 <= at <= known <= head`. Task search uses this same projection for the decision and evidence.

```mermaid
flowchart LR
    A["World / Event Stream"] --> B["Decouple<br/>Segment -> MemoryComponent<br/>(#seq + detail_entry_ids)"]
    B --> C["Apply record, vote and evidence status"]
    C --> D["Fano-Bounded Groups<br/>Attach / Split (<=12) / Merge"]
    D --> E["Stage I: Eq. (4)<br/>Submodular Backbone + Tail Prune"]
    E --> F["Stage II: Eq. (5)<br/>Two-Tier U_lex + U_spec Expansion"]
    F --> G["Compact Context<br/>([#seq] id: text)"]
```

### 3.1 Decoupling, Direct Detail Linkage & Maker's Mark Preservation
Each contiguous episode forms a `Segment { id, topic, start_seq, end_seq, raw_entry_ids, text }`. Atomic records are decoupled into typed `MemoryComponent`s (`Fact`, `Artifact`, `Checkpoint`, `Attestation`, `Review`, `Handoff`, `Adoption`, `Retirement`, `Event`, `Constraint`).

Starting in **v0.2.1**, every `MemoryComponent` also supports direct provenance linkage via:

```rust
#[serde(default, skip_serializing_if = "Vec::is_empty")]
pub detail_entry_ids: Vec<String>
```

Each component retains its `segment_id`, `#seq` Maker's Mark, and any linked raw detail entry IDs (for example, `FactStreamIndex::build` automatically links active raw lines sharing `entry.seq == fact.seq`). Expanded evidence traces directly back to immutable events.

`TeamMemoryIndex::for_task` restricts the corpus before building segments. It includes the task's own work and constraint, its usable direct inputs and its actively adopted findings with their votes, attestations and citations. It leaves out unrelated plans and source-task ownership history. Team-wide search uses `from_world_with_mode`.

Both raw entries and components use the same eligibility decision. Replaced or stale records leave active search together with their votes and evidence. An active, disputed local submission can still help explain the dispute. Its `record_usable=false` label warns that it cannot serve as a verified input. Research evidence includes the independent source `root` and citations also name the `original` primary. A later retirement affecting the work prefix may contribute a correction pointer without its free-text reason. For audit history, read `record` or `trace`.

For dynamic indexes, `detach_superseded` excludes a component's matching raw entry and exclusively associated details from active retrieval. Shared details remain available to active parents. Expansion skips a cached segment body if it could reintroduce inactive entries.

### 3.2 Vector Storage & Embedder Modes (v0.2.1)
`SparseVec` (re-exported with alias `pub type EmbeddingVec = SparseVec;`) carries two backward-compatible L2-normalized channels:

```rust
#[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
pub entries: BTreeMap<String, f32>,
#[serde(default, skip_serializing_if = "Vec::is_empty")]
pub dense: Vec<f32>,
```

- `SparseVec::from_dense(&[f32])` writes straight into contiguous `dense` storage and L2-normalizes with zero `"d0"` `String`/`BTreeMap` heap allocations.
- `SparseVec::from_hybrid(entries, dense, dense_weight)` scales the sparse channel by $\sqrt{1 - w}$ and the dense channel by $\sqrt{w}$ (with $w$ clamped to $[0, 1]$), then L2-normalizes. `is_empty`, `norm`, `normalize`, `dot`, `cosine`, and `centroid` handle sparse, dense, and hybrid vectors uniformly.
- `EmbedderMode` (`#[serde(rename_all = "snake_case")]`, `FromStr` accepting `"tfidf"`, `"dense"`, `"hybrid"`) selects one of three deterministic local backends:
  - **`EmbedderMode::TfIdf` (default)** — `TfIdfCharWordEmbedder`: lowercased English tokens, CJK character bigrams/trigrams, split compound identifiers, and hashes with sublinear TF × smooth IDF.
  - **`EmbedderMode::Dense`** — `SemanticHashDenseEmbedder`: deterministic signed Johnson–Lindenstrauss multi-hash projection (default `256` dims) over English morphological stems (`-ing`, `-ed`, `-es`, `-s`, `-ation`, `-tion`, `-ment`, `-ity`, `-ly`), boundary-padded char 3/4-grams, CJK n-grams, and local word bigrams (corpus-IDF-weighted when fit), matching morphological variants such as `"vetoes"` ↔ `"veto"` or `"deprecation"` ↔ `"deprecated"`.
  - **`EmbedderMode::Hybrid`** — `HybridEmbedder<S = TfIdfCharWordEmbedder, D = SemanticHashDenseEmbedder>`: fuses exact lexical matching and morphological dense hashing via `SparseVec::from_hybrid` (default `dense_weight: 0.35`).

`TeamMemoryIndex` adds `from_world_with_mode`, `from_world_with_embedder`, and `search_store_with_mode` while keeping `from_world` and `search_store` backward-compatible.

### 3.3 Fano-Bounded Dynamic Grouping (Eq. 1–3)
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

### 3.4 Two-Stage Retrieval, Specificity-Aware Expansion & Compact Rendering (Eq. 4–5)

Both stages share one limit for the final `data.rendered_context`, including citations, metadata printed in the chosen style and line breaks. `estimated_tokens` equals the Unicode scalar count divided by four and rounded up. Stage I skips lines that will not fit. An oversized first hit can be shortened to a marked `excerpt` with an ellipsis and a window around matching text when space permits. Stage II spends only the remaining characters. At a very small budget, the text may be empty. A task's `data.resume` and JSON metadata are outside the limit. The CLI flag `--compact` only changes JSON whitespace.

- **Stage I — Submodular Backbone with Tail Pruning (Eq. 4):** builds a candidate pool (`candidate_pool_size: 20`) from matching active groups and components expanded through group kNN neighbors, then greedily selects complementary groups/components (capped at `max_backbone_groups: 6`, `max_backbone_components: 12`) maximizing:

$$\sum_{u \in \Delta(i; R)} \frac{w_{iu}}{Z} + \tilde{s}(q, i)$$

where $\Delta(i; R) = (\{i\} \cup N(i)) \setminus C(R)$ rewards newly covered neighborhood mass and $\tilde{s}(q, i) \in [0, 1]$ is normalized query similarity. In **v0.2.1**, `select_backbone` and `greedy_eq4_select` also apply:
  - An absolute cosine noise floor: `0.08` applies strictly to pure-dense vectors (`vec.has_dense() && vec.entries.is_empty()`), while sparse and hybrid vectors retain their lexical floors (`1e-4` in `select_backbone`, `0.0` in `flat_topk_retrieve_with` / `count_matching_superseded`).
  - Relative tail pruning after the top hit ($\tilde{s} = 1.0$): skip components below `RetrievalConfig::min_relative_component_score` (default `0.18`) and groups below `0.15`, trimming low-signal tail entries before rendering.

- **Stage II — Two-Tier Specificity-Aware Expansion (Eq. 5):** evaluates active raw detail entries in two ordered tiers and admits candidate $s$ only when marginal uncertainty reduction exceeds `min_uncertainty_reduction` (`0.01`) and estimated tokens (`chars / 4`, measured in the active `RenderStyle`) stay within `default_token_budget` (`250`):

$$\Delta U = U(C, q) - U(C \cup \{s\}, q) > \tau$$

  - **Tier 1:** active `RawEntry` records explicitly linked via `comp.detail_entry_ids` (ordered by parent `comp.score` descending).
  - **Tier 2:** remaining active sibling `RawEntry` records from `seg.raw_entry_ids`, skipping exact text duplicates and near-duplicate siblings (word-set Jaccard $\ge 0.62$) unless they cover a new uncovered query term ($\Delta U_{\text{lex}} > 0$).

- **Dual-Channel `CoverageUncertaintyEstimator` (v0.2.1):** remains 100% deterministic and zero-LLM, preserving $U(q \mid \emptyset) = 1.0$ (non-empty $q$), $U(\text{""} \mid C) = 0.0$, and monotonicity as passages are added:

$$U(q \mid C) = (1 - \beta(q))\,U_{\text{lex}}(q \mid C) + \beta(q)\,U_{\text{spec}}(q \mid C)$$

  - $U_{\text{lex}}(q \mid C)$: IDF-weighted uncovered query content words with lightweight morphological stem matching.
  - $\beta(q) \in [0.0, 0.35]$: `0.35` when $q$ contains `?` or general interrogative/specificity cues (e.g., `when`, `what`, `which`, `how`, `exact`, `condition`, `threshold`, `date`, `cause`, `commit`, `region`, `rate`, `timeout`, or CJK `何时`/`什么`/`条件`/`阈值`/`原因` etc.); `0.20` otherwise when $q$ has $\ge 3$ content words; `0.0` for 1–2 token keyword probes without interrogative cues.
  - $U_{\text{spec}}(q \mid C) = \frac{1}{1 + 0.55\,M_{\text{spec}}(q, C)}$: $M_{\text{spec}}$ accumulates unique novel structured-specificity tokens (tokens not already in $q$ that contain digits, internal technical separators `-`/`_`/`/`/`:`/`.`, or uppercase acronyms of length $\ge 3$), weighted by max topical anchor overlap $\operatorname{anchor}(q, p)$ for monotonic non-increase (zero overlap contributes `0.0`, so unrelated filler yields $\Delta U = 0$). This prevents summary-echo early stopping while continuing to suppress near-duplicate soak chatter.

- **Compact vs. Verbose Rendering (`RenderStyle`, v0.2.1):** `RetrievalConfig::render_style` defaults to `RenderStyle::Compact` (`#[serde(rename_all = "snake_case")]`), designed to cut metadata token overhead below `flat_topk_active` while preserving literal `[#seq]` Maker's Marks:
  - Component: `[#seq] id: text`
  - Expanded segment: `[#start_seq..end_seq] id: text`
  - Expanded detail/raw entry (when backbone is non-empty): `[#seq] id: text`
  - Flat Top-k baseline raw entry (empty backbone): `[raw #seq topic] text` (preserved verbatim for apples-to-apples controls)
  - Full metadata output (`kind`, `id=`, `by=`, `seg=`, `tags=[]`) remains available via `render_context_verbose()` / `--verbose-context` (`RenderStyle::Verbose`).

### 3.5 Companion Benchmark & Evidence Density Metrics

When indexing a team, repeated `cite` notes remain available by exact active ID or sequence. Ordinary ranking and Stage II skip these retellings. A copy cannot multiply a primary observation's weight or crowd it out during expansion. For historical copies, use `audit`. A question about an approval can still retrieve the review itself. The [citation pressure test](../benchmarks/scripts/evidence_pressure.py) compares three search modes with recent history, keyword overlap and a control that explicitly filters for active primaries in this fixture. It scores the ID and value on the same line, separately from model accuracy.

The [SQLite replay cases](../crates/axiomem-bench/src/track_retrieval/team_context.rs) check hand-written active event sets and expected evidence at 12 snapshots of the workflow, research and release demos. They also test the rendered size across three embedding modes, two styles and three budgets. The separate fixed stream below isolates ranking and expansion.

To evaluate these hypotheses offline without cloud calls, Axiomem includes [correlated_collab_stream.json](../benchmarks/datasets/retrieval/correlated_collab_stream.json) (`correlated-collab-stream-v1`, MIT, 60 events across 6 segments, 7 superseded/retired items, 22 near-duplicate status checkpoints, 17 active entries in `cache_sharding` to force splitting past $n_{\max} = 12$, 12 queries across `multi_hop` / `temporal` / `subtle_constraint` / `conflict_update` with 4 `needs_segment_expansion` cases, and an honest `rolling_summary` compaction baseline).

Beyond single-hit recall, evaluation tracks **evidence density** — `2-hit` and full **`multi-hit`** coverage of each query's `required_evidence_units` — alongside **`forbidden_stale_terms` leaks** (target: `0`).

> **Reference baseline note (v0.2.0):** In the recorded `v0.2.0` baseline (before the v0.2.1 mechanisms above), `axiomem_xmemory` achieved `34/35` unit recall, `0/12` stale leaks (vs. `4/12` queries / `7` terms leaked in unfiltered `flat_topk_rag`), and `457.2` avg tokens using the older verbose renderer. See [PUBLIC_COMPARISON.md](../benchmarks/PUBLIC_COMPARISON.md) for the published `v0.2.1` deterministic and live evaluation tables.

---

## 4. Extension Guide

Contributors can plug in custom dense neural encoders, precomputed embedding caches, hybrid pipelines, or LLM-based uncertainty estimators without modifying `axiomem-core` or Datalog ontology rules.

### 4.1 Custom Dense `Embedder` or `FnDenseEmbedder`
`Embedder::embed` returns an L2-normalized `SparseVec`. Dense float slices write directly into contiguous `dense` storage via `SparseVec::from_dense`:

```rust
use axiomem_retrieval::{Embedder, FnDenseEmbedder, SparseVec};

pub struct DenseEmbedder;

impl Embedder for DenseEmbedder {
    fn embed(&self, text: &str) -> SparseVec {
        let vec_f32: Vec<f32> = call_encoder(text); // e.g., 384-d or 1024-d
        SparseVec::from_dense(&vec_f32)
    }
}

// Or wrap any closure directly:
let fn_embedder = FnDenseEmbedder::new(|text| call_encoder(text));
```

For offline or reproducible benchmarks, `PrecomputedDenseEmbedder` loads a JSON map (`{ "exact_text_or_sha256:hex": [f32, ...] }`) with an optional fallback `Box<dyn Embedder>`, and `HybridEmbedder` fuses any sparse and dense `Embedder` pair via `SparseVec::from_hybrid`.

### 4.2 Custom `UncertaintyEstimator`
Replace the default dual-channel coverage estimator with a proxy-LLM logprob or cross-encoder scorer:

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

## 5. Honest Boundaries & Roadmap

**Current v0.2.1 boundaries:**
- `TfIdfCharWordEmbedder` is a zero-dependency lexical/character representation; `SemanticHashDenseEmbedder` adds deterministic morphological and subword projection in contiguous `Vec<f32>` without pretrained neural weights. Together (`HybridEmbedder`) they handle exact identifiers and word-form variants well, **not** deep cross-sentence paraphrase semantics.
- `CoverageUncertaintyEstimator` combines IDF-weighted lexical coverage with anchored structured-token specificity (`U_lex` + `U_spec`) in `[0, 1]`, **not** neural token-level logit entropy.
- `chars / 4` token budgeting is a fast, deterministic approximation rather than a model-specific BPE tokenizer.

**Planned roadmap:**
- Optional Cargo feature flag for local ONNX dense embeddings (`bge-small` / `e5-small`) via `FnDenseEmbedder` / `PrecomputedDenseEmbedder`.
- Optional proxy-LLM entropy estimator adapter behind a non-default feature flag.
- Longer multi-session longitudinal benchmarks with cross-lingual paraphrase queries and official baseline comparisons.
