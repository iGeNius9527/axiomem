# Axiomem v0.1.1 vs. Public Memory & Ontology Benchmarks

[English](PUBLIC_COMPARISON.md) | [简体中文](PUBLIC_COMPARISON.zh-CN.md) | [Benchmark Suite](README.md) | [v0.1.1 JSON](results/public_comparison_v0.1.1.json) | [v0.1.0 JSON](results/public_comparison_v0.1.0.json)

> **Bottom line:** Every number below comes from one of three clearly separated evidence tiers: **(A) deterministic engine verification**, **(B) live paired `model="flash"` isolated agent runs**, and **(C) published paper figures** (cited with arXiv IDs). We do **not** claim official leaderboard parity where schemas, models, or parsers differ.

---

## 0. v0.1.0 → v0.1.1 Optimization Delta Summary

| Optimization Metric | v0.1.0 | v0.1.1 | Measured Delta |
| --- | ---: | ---: | --- |
| `axiomem-bench-v1` metrics & Hard Safety Gates | `33/33` (`0` fails) | **`35/35` (`0` fails)** | `+2` regression gates (`resume_brief` parity + size) |
| 15-snapshot `resume` avg payload (`axiomem-bench-v1`) | `1,687.9` est. tokens | **`107.5` est. tokens** | **`15.7×` smaller (`-93.6%`)**, `15/15` decision parity |
| 12-case Handoff `Axiomem` payload (`flash` eval) | `1,690` tokens (Full) | **`105` tokens (Brief)** | **`16.1×` smaller (`-93.8%`)**, `12/12` joint exact preserved |
| 12-case Handoff `Axiomem` Evidence Attribution F1 / Recall | `0.4835 / 0.5861` (Full) | **`0.9077 / 1.0000` (Brief)** | **`+0.4242` F1 / `+0.4139` Recall** |
| `MAB-262K` `Axiomem Active` avg context tokens | `210` tokens | **`130` tokens** | **`-38.1%`** (`4.43×` smaller than `Append-Only KG` `576` tok) |
| `MAB-262K` `Axiomem Active` live QA (`n=40`, `flash`) | `29/40 (72.5%)` | **`29/40 (72.5%)`** | Equal accuracy (`SH 19/20`, `MH 10/20`) at lower token cost |

---

## 1. Axiomem v0.1.1 Internal & Open-Source Track Scorecard (`axiomem-bench-v1`)

- **Overall Quality Score:** `1.0000` (`35/35` metrics; `17/17` SHA-256-verified dataset files)
- **Tier 1 Hard Safety Gates:** `0` across all 6 gates (`dataset_sha256_mismatches`, `false_accepts`, `ghost_edges_after_retraction`, `ambiguous_statements_admitted`, `unauthorized_or_stale_writes_accepted`, `future_horizon_leaks`)
- **Runtime (release build, macOS arm64):** `809 ms` total (`ontology=41ms`, `provenance=11ms`, `dirty_rdf=2ms`, `handoff=141ms`, `invariants=612ms`)

| Diagnostic Ablation | Naive / Legacy Baseline | Axiomem v0.1.1 | Measured Gain |
| --- | ---: | ---: | --- |
| DCMI `subPropertyOf` closure | `0.9878` (direct-only F1) | `1.0000` (`83/83`) | `+0.0122` F1 |
| PyCOMPSs collection roles | `0.8889` (`8/10`, file-only) | `1.0000` (`10/10`) | `+0.1111` F1 (`+2` edges) |
| Galaxy `Collection` roles | `0.5000` (`2/6`, file-only) | `1.0000` (`6/6`) | `+0.5000` F1 (`+4` edges) |
| CSIRO `statement/174` (`[2,1,2]`) | `4.0` phantom edges | `0.0` phantom edges | `-100%` phantom admission |
| `resume` projection size (15 snapshots) | `1,687.9` est. tokens (full) | **`107.5` est. tokens (brief)** | **`15.7×` compression (`-93.6%`)** |
| 4-node DAG local vote vs. lineage | `0.8873` (`58,153/65,536`) | `1.0000` (`65,536/65,536`) | `+0.1127` (`7,383` false accepts prevented) |

---

## 2. Public Benchmark 1 — `MemoryAgentBench` (`Conflict_Resolution`, MIT)

Evaluated directly against `ai-hyz/MemoryAgentBench` (`Conflict_Resolution`, 8 splits = 800 QA items; `262K` tier = `1,118,123` chars / `18,332` non-empty fact lines). Facts were parsed using the **frozen 35 full-line templates** from `arXiv:2610.09193v1` Table 3 (preserving dataset typos `univeristy` and `origianl`; `6K`: `455/455` matched, `32K`: `2,281/2,310`, `64K`: `4,520/4,580`, `262K`: `18,070/18,332`) and fed into `axiomem query-facts` (stratified Datalog `!superseded` + 4-hop bounded BFS).

### 2A. Deterministic 800-Item Reachability & Stale-Conflict Contamination

| Tier / Hop | `n` | BM25@5 Hit | BM25@15 Hit | Append-Only KG Hit *(Stale!)* | Axiomem Active Hit *(Stale!)* | Datalog Time |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `6k_sh` | 100 | 100 | 100 | 100 *(100)* | 100 *(0)* | `1 ms` |
| `6k_mh` | 100 | 11 | 38 | 100 *(100)* | 96 *(0)* | `1 ms` |
| `32k_sh` | 100 | 100 | 100 | 99 *(100)* | 97 *(0)* | `7 ms` |
| `32k_mh` | 100 | 6 | 15 | 96 *(96)* | 83 *(0)* | `7 ms` |
| `64k_sh` | 100 | 99 | 100 | 98 *(99)* | 96 *(0)* | `13 ms` |
| `64k_mh` | 100 | 4 | 16 | 97 *(99)* | 88 *(0)* | `14 ms` |
| `262k_sh` | 100 | 98 | 100 | 97 *(99)* | 94 *(0)* | `62 ms` |
| `262k_mh` | 100 | 9 | 13 | 95 *(98)* | 65 *(0)* | `61 ms` |
| **Pooled** | **800** | **427 (53.4%)** | **482 (60.3%)** | **782 (97.8%) *(791/800)*** | **719 (89.9%) *(0/800)*** | `1–62 ms` |

> **Why is Append-Only KG's substring hit higher than Axiomem's (`782` vs `719`)?** Because `Append-Only KG` leaves **`791/800` (98.9%)** of subgraphs contaminated with overwritten contradictory facts. For example, on `262k_sh_08` (*"Who founded Shingon Buddhism?"*), the dataset asserts `Kūkai` at `#8531` and later overwrites it with `William Waynflete` at `#10514`, yet the benchmark's gold label remains `Kūkai` (consistent with the `67` ambiguous/stale golds reported in `arXiv:2610.09193v1`). Similarly, on `262k_mh_04` (*Valmiki*), a later overwrite breaks the bridge to `Ramayana`. Axiomem **faithfully enforces last-write-wins (`0/800` stale facts)**.

### 2B. Live Isolated QA on `262K` Prefix (`n=40`, `model="flash"`, Official `substring_exact_match`)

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

## 4. Direct Agent Lift — 12-Case Blind Multi-Agent Handoff Eval (`48` Isolated `flash` Runs, v0.1.1)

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

## 5. Reproducing These Numbers

```bash
# 1. Build release CLI (includes `axiomem query-facts` and `resume --brief`)
cargo build --release

# 2. Fetch pinned MemoryAgentBench Conflict_Resolution (cached under /tmp) and build eval bundle
python3 benchmarks/scripts/prepare_public_eval.py

# 3. Run isolated paired agent trials into /tmp/axiomem_eval_raw_outputs_v011.json
#    (using your LLM harness or Antigravity run_workflow)

# 4. Score results into benchmarks/results/public_comparison_v0.1.1.json
python3 benchmarks/scripts/score_public_eval.py
```
