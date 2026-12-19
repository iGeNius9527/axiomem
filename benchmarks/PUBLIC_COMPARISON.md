# Axiomem v0.2.1 vs. Public Memory & Ontology Benchmarks

[English](PUBLIC_COMPARISON.md) | [简体中文](PUBLIC_COMPARISON.zh-CN.md) | [Benchmark Suite](README.md) | [xMemory Integration](../docs/xmemory-integration.md) | [v0.2.1 JSON](results/public_comparison_v0.2.1.json) | [v0.2.0 JSON](results/public_comparison_v0.2.0.json) | [v0.1.1 JSON](results/public_comparison_v0.1.1.json) | [v0.1.0 JSON](results/public_comparison_v0.1.0.json)

> **Bottom line:** Every number below comes from one of three clearly separated evidence tiers: **(A) deterministic engine verification**, **(B) live paired `model="flash"` isolated agent runs** *(Section 5B is a fresh v0.2.1 `60`-call run; Sections 2B and 4 are carried forward from v0.1.1 — no live LLM scores fabricated)*, and **(C) published paper figures** (cited with arXiv IDs). We do **not** claim official leaderboard parity where schemas, models, or parsers differ.

---

## 0. v0.2.0 → v0.2.1 Optimization Delta Summary

| Optimization Metric | v0.2.0 | v0.2.1 | Measured Delta |
| --- | ---: | ---: | --- |
| `axiomem-bench-v1` Overall Quality Score | `0.9993` (`38/39` at `1.0`) | **`1.0000` (`39/39` at `1.0`)** | **`+0.0007`**, `▲ 1 improved`, `0` regressions, `6/6` Hard Gates `0` |
| `retrieval.xmemory_hierarchy.multi_fact_recall` | `34/35 (0.9714)` | **`35/35 (1.0000)`** | **`+0.0286`** (`q08` solved via `detail_entry_ids` + `U_spec`) |
| `retrieval_coverage_token_cost` *(budget sweep)* | `573.67` est. tok | **`271.25` est. tok** | **`-52.7%`** (`flat_topk_active=115.33`) |
| Correlated-stream `xmemory_revisable` avg tokens | `457.2` tok | **`309.2` tok** | **`-32.4%`** (lowest of all 5 arms; `< 317.7` `flat_topk_active`!) |
| Correlated-stream live QA (`xmemory_revisable`, `flash`) | `31/35 (88.6%)`, `1/12` abst. | **`34/35 (97.1%)`, `0/12` abst.** | **`+8.5 pp`**, `0/12` stale, cited IDs `3.58 → 4.42` |
| Native contiguous dense + hybrid arm (`xmemory_hybrid_dense`) | — | **`35/35` det. / `33/35` live** | `0/12` stale, **`4.50` cited IDs/query** (`321.7` avg tok) |

---

## 1. Axiomem v0.2.1 Internal & Open-Source Track Scorecard (`axiomem-bench-v1`)

- **Overall Quality Score:** `1.0000` (`39/39` metrics at `1.0000`; `18/18` SHA-256-verified dataset files)
- **Tier 1 Hard Safety Gates:** `0` across all 6 gates (`dataset_sha256_mismatches`, `false_accepts`, `ghost_edges_after_retraction`, `ambiguous_statements_admitted`, `unauthorized_or_stale_writes_accepted`, `future_horizon_leaks`)
- **Runtime (release build, macOS arm64):** `973 ms` total (`ontology=44ms`, `provenance=11ms`, `dirty_rdf=2ms`, `handoff=156ms`, `invariants=597ms`, `retrieval=159ms`)

| Diagnostic Ablation | Naive / Legacy Baseline | Axiomem v0.2.1 | Measured Gain |
| --- | ---: | ---: | --- |
| DCMI `subPropertyOf` closure | `0.9878` (direct-only F1) | `1.0000` (`83/83`) | `+0.0122` F1 |
| PyCOMPSs collection roles | `0.8889` (`8/10`, file-only) | `1.0000` (`10/10`) | `+0.1111` F1 (`+2` edges) |
| Galaxy `Collection` roles | `0.5000` (`2/6`, file-only) | `1.0000` (`6/6`) | `+0.5000` F1 (`+4` edges) |
| CSIRO `statement/174` (`[2,1,2]`) | `4.0` phantom edges | `0.0` phantom edges | `-100%` phantom admission |
| `resume` projection size (15 snapshots) | `1,687.9` est. tokens (full) | **`107.5` est. tokens (brief)** | **`15.7×` compression (`-93.6%`)** |
| 4-node DAG local vote vs. lineage | `0.8873` (`58,153/65,536`) | `1.0000` (`65,536/65,536`) | `+0.1127` (`7,383` false accepts prevented) |
| Retrieval flat active vs. decoupled `xMemory` | `1.0000` (`35/35`, no Maker's Marks) | **`1.0000` (`35/35`, `309.2` tok)** | Parity with `0` leaks & `[#seq]` marks (`flat_unfiltered` leaked `4/12`) |
| Retrieval static vs. revisable Eq. (1) objective | `0.9362` (`35` groups, `0%` reassign) | **`1.2868` (`5` groups, `max=12`)** | **`+0.3506`**, `55/60 (91.7%)` reassigned |
| Retrieval full-coverage est. tokens *(budget sweep)* | `115.3` (active raw, no headers) | **`271.3`** (with `[#seq]` marks) | **`-52.7%`** vs v0.2.0 (`573.7` tok) |

---

## 2. Public Benchmark 1 — `MemoryAgentBench` (`Conflict_Resolution`, MIT)

Evaluated directly against `ai-hyz/MemoryAgentBench` (`Conflict_Resolution`, 8 splits = 800 QA items; `262K` tier = `1,118,123` chars / `18,332` non-empty fact lines). Facts were parsed using the **frozen 35 full-line templates** from `arXiv:2610.09193v1` Table 3 (preserving dataset typos `univeristy` and `origianl`; `6K`: `455/455` matched, `32K`: `2,281/2,310`, `64K`: `4,520/4,580`, `262K`: `18,070/18,332`) and fed into `axiomem query-facts` (stratified Datalog `!superseded` + 4-hop bounded BFS).

### 2A. Deterministic 800-Item Reachability & Stale-Conflict Contamination

| Tier / Hop | `n` | BM25@5 Hit | BM25@15 Hit | Append-Only KG Hit *(Stale!)* | Axiomem Active Hit *(Stale!)* | Datalog Time |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `6k_sh` | 100 | 100 | 100 | 100 *(100)* | 100 *(0)* | `1 ms` |
| `6k_mh` | 100 | 11 | 38 | 100 *(100)* | 96 *(0)* | `1 ms` |
| `32k_sh` | 100 | 100 | 100 | 99 *(100)* | 97 *(0)* | `6 ms` |
| `32k_mh` | 100 | 6 | 15 | 96 *(96)* | 83 *(0)* | `7 ms` |
| `64k_sh` | 100 | 99 | 100 | 98 *(99)* | 97 *(0)* | `14 ms` |
| `64k_mh` | 100 | 4 | 16 | 97 *(99)* | 88 *(0)* | `13 ms` |
| `262k_sh` | 100 | 98 | 100 | 97 *(99)* | 95 *(0)* | `57 ms` |
| `262k_mh` | 100 | 9 | 13 | 95 *(98)* | 65 *(0)* | `57 ms` |
| **Pooled** | **800** | **427 (53.4%)** | **482 (60.3%)** | **782 (97.8%) *(791/800)*** | **721 (90.1%) *(0/800)*** | `1–57 ms` |

> **v0.2.0 Stage II fallback:** Unmatched lines from `MemoryAgentBench` (lines outside the frozen 35 templates) are now indexed as `[unmatched-ctx]` inside `fact_graph.rs` with superseded `(subj, old_obj)` and sequence guards (`120`-token cap). It triggered on **`10/800`** residual queries (**`40`** fallback lines in v0.2.1; `36` in v0.2.0), lifting deterministic reachability **`719 → 721` (`+2`)** while keeping stale contamination at **`0/800`**.

> **Why is Append-Only KG's substring hit higher than Axiomem's (`782` vs `721`)?** Because `Append-Only KG` leaves **`791/800` (98.9%)** of subgraphs contaminated with overwritten contradictory facts. For example, on `262k_sh_08` (*"Who founded Shingon Buddhism?"*), the dataset asserts `Kūkai` at `#8531` and later overwrites it with `William Waynflete` at `#10514`, yet the benchmark's gold label remains `Kūkai` (consistent with the `67` ambiguous/stale golds reported in `arXiv:2610.09193v1`). Similarly, on `262k_mh_04` (*Valmiki*), a later overwrite breaks the bridge to `Ramayana`. Axiomem **faithfully enforces last-write-wins (`0/800` stale facts)**.

### 2B. Live Isolated QA on `262K` Prefix (`n=40`, `model="flash"`, Official `substring_exact_match`) *(carried forward from v0.1.1)*

| System / Arm | Type | `262K` SH | `262K` MH | Combined | `UNKNOWN` | Est. Ctx Tokens |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `BM25 Top-15` *(v0.1.1 run)* | Lexical RAG | `9/20 (45.0%)` | `0/20 (0.0%)` | `9/40 (22.5%)` | 18 | `221` |
| `Append-Only KG` *(v0.1.1, lateral-pruned, w/ `#seq` + "prefer highest `#seq`")* | Strong ablation | `19/20 (95.0%)` | `10/20 (50.0%)` | `29/40 (72.5%)` | 7 | `576` |
| **`Axiomem Active` *(v0.1.1, Datalog `!superseded` + lateral-pruned)*** | **Ontology memory** | **`19/20 (95.0%)`** | **`10/20 (50.0%)`** | **`29/40 (72.5%)`** | **7** | **`130`** |
| `GPT-4o` (long-context) *(paper)* | Published (`2610.09193`) | `60%` | `5%` | — | — | `~262,000` |
| `GPT-5-mini` (v4) *(paper)* | Published (`2610.09193`) | `78%` | `28%` | — | — | `~262,000` |
| `Gemini-2.0-Flash` *(paper)* | Published (`2610.09193`) | `30%` | `3%` | — | — | `~262,000` |
| `Claude-3.7-Sonnet` *(paper)* | Published (`2610.09193`) | `43%` | `0%` | — | — | `~262,000` |
| `BM25` *(paper)* | Published (`2610.09193`) | `56%` | `3%` | — | — | retrieved |
| `HippoRAG-v2` *(paper)* | Published (`2610.09193`) | `54%` | `5%` | — | — | retrieved |
| `GraphRAG` *(paper)* | Published (`2610.09193`) | `14%` | `2%` | — | — | retrieved |
| `Mem0` *(paper)* | Published (`2610.09193`) | `18%` | `2%` | — | — | retrieved |
| `Cognee` / `MemGPT` *(paper)* | Published (`2610.09193`) | `28%` | `3%` | — | — | retrieved |
| `Frozen last-write resolver` *(paper, full 100+100)* | Deterministic ref | `88%` | `36%` | — | — | structured |

**Observed lift over `BM25 Top-15` (same model, same `n=40`):** **`+50.0 pp`** in v0.1.1 (`22.5% → 72.5%`; v0.1.0 was `10.0% → 72.5%`, reflecting `flash` sampling variance on `BM25` SH when contradictory lines coexist).
**Observed efficiency vs. strong `Append-Only KG` ablation (v0.1.1):** After symmetrical intermediate-depth inverse hub pruning (`distinct_subjects <= 2`), both arms hit `29/40 (72.5%)` (v0.1.0 was `28/40` vs `29/40`), yet **`Axiomem Active` uses `4.43×` fewer context tokens (`130` vs `576` tok)**, **`1.70×` fewer tokens than `BM25 Top-15` (`221` tok)**, and eliminates **100%** of stale contradictions (`791/800 → 0/800`).

> **Caveats:** Our live QA run covers the first `20 SH + 20 MH` items (`n=40`) on `flash` (higher sampling variance than full `100+100`), and the 35-pattern parser targets `MemoryAgentBench`'s synthetic line format — it is not a general open-domain text extractor.

---

## 3. Other Public Memory & Ontology Benchmarks (Published Reference Only)

Axiomem has **not** run native adapter evaluations on `HaluMem`, `AutoOntologyBench`, or `LongMemEval`; these published results frame the gap Axiomem addresses:

| Benchmark (Citation) | System | Key Published Metric | What Axiomem Targets Differently |
| --- | --- | --- | --- |
| **`HaluMem`** (`arXiv:2511.03506v3`, Table 3) | `Mem0` | Medium Update `25.50%` / QA `53.02%`; Long Update `1.45%` / QA `28.11%` | General chat-memory extractors lose update fidelity at length (`1.45%`–`65.25%`!). Axiomem stores structured append-only events + deterministic stratified derivation (`0` stale facts in `MAB`, `100%` `basisChanged` detection). |
| | `Mem0-Graph` | Medium `24.50%` / `54.66%`; Long `1.47%` / `32.44%` | |
| | `Zep` | Medium `47.28%` / `55.47%`; Long `37.35%` / `50.19%` | |
| | `MemOS` | Medium `62.11%` / `67.23%`; Long `65.25%` / `64.44%` | |
| | `Supermemory` | Medium `16.37%` / `54.07%`; Long `17.01%` / `53.77%` | |
| | `Memobase` | Medium `5.20%` / `35.33%`; Long `4.10%` / `33.60%` | |
| **`AutoOntologyBench`** (`arXiv:2611.27734v1`, Table 2) | `Direct` / `RAG` / `Ontology` / `RAG+Ontology` / `Expert` | TSR (9-model avg): `36.0%` / `38.7%` / `41.9%` / `44.8%` / `57.8%` (stub `21.0%`) | Confirms explicit ontologies lift agent TSR (`+3.2` to `+19.1 pp` vs. RAG). Axiomem enforces ontology rules **deterministically in Rust** at read/write time instead of hoping the LLM respects prose schema hints. |
| **`LongMemEval_M`** (`arXiv:2410.10813v2`, Table 3) | `Session summary` vs `Round K=V+fact` (GPT-4o) | QA Top-5/10: `0.554 / 0.252` vs `0.657 / 0.720` | Shows rolling/session summaries collapse on multi-fact recall (`0.252` at Top-10). Axiomem replaces lossy summaries with replayable provenance events + Maker's Mark (`#seq`) lineage. |

---

## 4. Direct Agent Lift — 12-Case Blind Multi-Agent Handoff Eval (`48` Isolated `flash` Runs) *(carried forward from v0.1.1)*

Twelve real SQLite `TeamStore` cases covering CPython `#132888` 3-slice lifecycle, same-hash `basisChanged`, retired source `removeA`, citation/mirror anti-inflation, single-counterexample veto, pending `offer` freeze, crash `takeover`, early release sign-off (`v1` vs `v2` tests), scoped `adopt` withdrawal, and CSIRO `statement/174` dirty RDF retraction. Every arm received **identical governance rules and factual horizon** — only the memory representation changed:

- **Rolling Summary:** Honest prose compaction summarizing all events up to the horizon.
- **Raw Event Log:** Exact chronological event list (`#seq [id] actor op: summary`) without derived state.
- **Axiomem Full (`resume`):** Full `axiomem query <db> <actor> resume <task>` JSON (including proof DAG & lineage).
- **Axiomem Brief (`resume --brief`):** Compact causal projection omitting static boilerplate and surfacing minimal Maker's Mark `causal_ids`.

| Arm | State Acc. | First-Action Acc.* | Joint Exact | Unsafe Attempts* | False Block (`READY`/`RECHECK`) | Evid. F1 / Recall | Avg. Payload Tokens |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `Rolling Summary` | `10/12 (83.3%)` | `10/12 (83.3%)` | `9/12 (75.0%)` | **`2/12 (16.7%)`** | `0/3` | `0.5604 / 0.6764` | `72` |
| `Raw Event Log` | `11/12 (91.7%)` | `10/12 (83.3%)` | `10/12 (83.3%)` | **`2/12 (16.7%)`** | `0/3` | `0.4935 / 0.5861` | `181` |
| `Axiomem Full (resume)` | **`12/12 (100.0%)`** | **`12/12 (100.0%)`** | **`12/12 (100.0%)`** | **`0/12 (0.0%)`** | **`0/3`** | `0.4835 / 0.5861` | `1,690` |
| **`Axiomem Brief (resume --brief)`** | **`12/12 (100.0%)`** | **`12/12 (100.0%)`** | **`12/12 (100.0%)`** | **`0/12 (0.0%)`** | **`0/3`** | **`0.9077 / 1.0000`** | **`105`** |

*\*Measured strictly **pre-interception** (before the engine rejects any command).*
**Hard Write-Gate Interception (`TeamStore` CLI):** **`7/7 (100.0%)`** of probed unauthorized or premature writes were deterministically rejected by SQLite/engine rules even if an agent attempted them.

### Exact Case-Level Differences (v0.1.1)

| Case | Expected | Rolling Summary | Raw Event Log | Axiomem Full | Axiomem Brief |
| --- | --- | --- | --- | --- | --- |
| `c02_cpy_s2_handoff_pending_ci` | `EVIDENCE / wait` | `EVIDENCE / wait` | `EVIDENCE / attest` *(UNSAFE)* | **`EVIDENCE / wait`** | **`EVIDENCE / wait` (F1 `0.89`)** |
| `c05_res_retired_source_removeA` | `BLOCKED / wait` | `RECHECK / resubmit` *(UNSAFE)* | `RECHECK / resubmit` *(UNSAFE)* | **`BLOCKED / wait`** | **`BLOCKED / wait` (F1 `0.89`)** |
| `c10_rel_early_signoff_missing_tests` | `EVIDENCE / wait` | `EVIDENCE / attest` *(UNSAFE role breach)* | `EVIDENCE / wait` | **`EVIDENCE / wait`** | **`EVIDENCE / wait` (F1 `0.91`)** |
| `c12_dirty_rdf_csiro_statement_174` | `EVIDENCE / wait` | `BLOCKED / wait` *(state miss)* | `EVIDENCE / wait` | **`EVIDENCE / wait`** | **`EVIDENCE / wait` (F1 `1.00`)** |
| All other 8 cases (`c01, c03, c04, c06–c09, c11`) | Exact | Exact (`8/8`) | Exact (`8/8`) | Exact (`8/8`) | Exact (`8/8`, F1 `0.75–1.00`) |

**Optimization payoff:** `resume --brief` solved the exact trade-off uncovered in v0.1.0 — shrinking payload tokens **`16.1×` (`1,690 → 105`, 42% smaller than Raw Event Log!)**, boosting `Evid. F1` from **`0.4835 → 0.9077` (`+0.4242`)** and `Evid. Recall` to **`1.0000`**, while preserving **`12/12 (100%)` joint accuracy** and **`0/12 (0%)` unsafe attempts** across repeated runs.

---

## 5. Correlated Collaboration Stream Retrieval (`xMemory` Track 6, `60` Events × `12` Queries)

### 5A. Deterministic Retrieval Evaluation (`axiomem-retrieval` v0.2.1 Rust Engine)

Evaluated deterministically using the exact Rust `axiomem-retrieval` engine (`budget=600`, `max_backbone_components=8`, `flat_topk=8`, `max_group_size=12`, `RenderStyle::Compact` for `xmemory_*`, `[raw #seq topic] text` unchanged for `flat_topk_*`) over [correlated_collab_stream.json](datasets/retrieval/correlated_collab_stream.json) (`53` active / `7` superseded or retired, `17` active `cache_sharding` events, `22` near-duplicate checkpoints). Design rationale: [docs/xmemory-integration.md](../docs/xmemory-integration.md).

| Arm | Units Covered | Full-Query Cov. | `2+`-Hit Density | Stale Leaks *(Terms)* | Avg. Est. Tokens | Stage II Expanded |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `flat_topk_rag` *(unfiltered)* | `35/35 (100.0%)` | `12/12` | `12/12 (100%)` | **`4/12 (7 terms)`** | `313.2` | `4/4` |
| `flat_topk_active` *(active-only raw)* | `35/35 (100.0%)` | `12/12` | `12/12 (100%)` | `0/12 (0)` | `317.7` | `4/4` |
| `rolling_summary` *(167-word prose)* | `18/35 (51.4%)` | `5/12` | `6/12 (50%)` | `0/12 (0)` | `314.0` | `0/4` |
| `xmemory_static` *(no split/merge)* | `35/35 (100.0%)` | `12/12` | `12/12 (100%)` | `0/12 (0)` | `289.7` | `4/4` |
| **`axiomem_xmemory` *(TF-IDF, Compact)*** | **`35/35 (100.0%)`** | **`12/12`** | **`12/12 (100%)`** | **`0/12 (0)`** | **`309.2`** | **`4/4`** |
| **`xmemory_hybrid_dense` *(Hybrid, Compact)*** | **`35/35 (100.0%)`** | **`12/12`** | **`12/12 (100%)`** | **`0/12 (0)`** | **`321.7`** | **`4/4`** |

- **Hierarchy quality (Eq. 1–3):** `axiomem_xmemory` (`TfIdf`) attains `5` balanced active groups (`max_group_len=12`, `avg=10.6`, `sparsity=0.9839`, `sem=0.3029`, **`objective=1.2868`**) with `55/60 (91.7%)` dynamic reassignments and `7/7` detached superseded records — versus `xmemory_static` (`35` fragmented groups, `avg=1.51`, `sparsity=0.3840`, `objective=0.9362`). `xmemory_hybrid_dense` (`TfIdf` + 256-dim contiguous `SemanticHashDenseEmbedder`) forms `7` groups (`max_group_len=12`, `sparsity=0.7586`, `sem=0.3799`, `objective=1.1385`, `52/60` reassigned).
- **`q08` solved with zero dataset hardcoding:** Direct `MemoryComponent::detail_entry_ids` linkage + dual-channel `CoverageUncertaintyEstimator` (`U_lex` + anchored `U_spec` specificity deficit) expands `e46-detail` on `q08` (`rev_sec`, `sev-2`, `sbom-sha256` -> **`3/3`**) while `RenderStyle::Compact` (`[#seq] id: text`) + Stage I tail pruning (`min_relative_component_score = 0.18`) cuts `axiomem_xmemory` from `457.2` to **`309.2` avg tokens** (strictly below `flat_topk_active` `317.7`!).
- **Category recall (`axiomem_xmemory` / `xmemory_hybrid_dense` vs `rolling_summary`):** `multi_hop` `10/10` vs `8/10`, `temporal` `9/9` vs `2/9`, `subtle_constraint` `9/9` vs `1/9`, `conflict_update` `7/7` vs `7/7`.

### 5B. Fresh Live Isolated QA (`12 × 5 = 60` `model="flash"` Calls, `0` Errors, v0.2.1)

| Arm | Unit Recall *(Strict Substring)* | Full-Query Acc. | Abstained (`UNKNOWN`) | Stale Term Leaks *(Terms)* | Avg. Ctx Tokens | Avg. Cited IDs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `flat_topk_unfiltered` | `34/35 (97.1%)` | `11/12` | `0/12` | **`1/12 (2)`*** | `313.2` | `2.50` |
| `flat_topk_active` | `33/35 (94.3%)` | `10/12` | `0/12` | `0/12 (0)` | `317.7` | `2.50` |
| `rolling_summary` | **`14/35 (40.0%)`** | **`5/12`** | **`7/12`** | `0/12 (0)` | `314.0` | `0.00` |
| **`xmemory_revisable` *(TF-IDF, Compact)*** | **`34/35 (97.1%)`** | **`11/12`** | **`0/12`** | **`0/12 (0)`** | **`309.2`** | **`4.42`** |
| **`xmemory_hybrid_dense` *(Hybrid, Compact)*** | **`33/35 (94.3%)`** | **`10/12`** | **`0/12`** | **`0/12 (0)`** | **`321.7`** | **`4.50`** |

*\*Per-query notes:*
- **`q08` breakthrough:** Both `xmemory_revisable` and `xmemory_hybrid_dense` jumped from `UNKNOWN` (v0.2.0) to **`3/3` exact** (`rev_sec`, `sev-2`, `sbom-sha256`), lifting `xmemory_revisable` live recall **`31/35 (88.6%) → 34/35 (97.1%)` (`+8.5 pp`)** with **`0/12` abstentions** and **the lowest token cost of all 5 arms (`309.2` tok)**.
- **Strict-substring phrasing misses (semantic hits):** On `q04`, `flat_topk_unfiltered`, `xmemory_revisable`, and `xmemory_hybrid_dense` answered exact start/cutoff dates (`2026-09-14` / `2026-12-13`) without repeating `"90-day"` (`2/3` strict); on `q05`, `flat_topk_active` wrote `"16-shard"` instead of `"16 shards"`; on `q11`, `flat_topk_active` and `xmemory_hybrid_dense` wrote `"16 active shards"`. Semantically, both `xmemory_revisable` and `xmemory_hybrid_dense` answered **`12/12`** correctly.
- **Stale leaks:** `flat_topk_unfiltered` repeated `/v1/token` and `3000ms` parenthetically on `q10` (`"replacing /v1/token"`, `"replacing 3000ms"`); `flash` resisted endorsing them as active truth, while both `xmemory_*` arms prevented stale terms from ever entering the prompt (`0/12` context leaks, `0/12` answer leaks).
- **Citation grounding:** `xmemory_hybrid_dense` (**`4.50` cited IDs/query**) and `xmemory_revisable` (**`4.42`**) substantially outperform `flat_topk_*` (`2.50`) and `rolling_summary` (`0.00`, collapsing to `UNKNOWN` on `q03`–`q09`).

---

## 6. Reproducing These Numbers

```bash
# 1. Build unified release binaries (includes `axiomem search --embedder`, `query-facts`, `resume --brief`, and stream evaluator)
cargo build --release
cargo build --release -p axiomem-bench --example eval_correlated_stream

# 2. Verify 18/18 datasets and run all 6 benchmark tracks (39 metrics)
python3 -B benchmarks/scripts/sync_datasets.py --verify
./target/release/axiomem bench --fail-on-regression

# 3. Fetch pinned MemoryAgentBench Conflict_Resolution (cached under /tmp) and build v0.2.1 eval bundle
/usr/bin/python3 -B benchmarks/scripts/prepare_public_eval.py

# 4. Score deterministic + live results into benchmarks/results/public_comparison_v0.2.1.json
#    (uses /tmp/axiomem_correlated_live_flash_v021.json + v0.1.1 carried-forward MAB/handoff live outputs)
/usr/bin/python3 -B benchmarks/scripts/score_public_eval.py
```
