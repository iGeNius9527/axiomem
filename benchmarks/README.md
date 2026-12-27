# Axiomem Benchmark Suite (`axiomem-bench-v1`)

> **18 pinned, SHA-256-verified dataset files across 6 tracks, with non-compensatory Hard Safety Gates and automatic baseline regression diffing.**

[English](README.md) | [简体中文](README.zh-CN.md) | [Public Comparison](PUBLIC_COMPARISON.md) | [Third-Party Licenses](THIRD_PARTY_NOTICES.md)

---

## Why This Suite Exists

Every change to Axiomem's ontology rules, RDF/RO-Crate adapters, storage engine, or SDK must pass `axiomem bench --fail-on-regression`. Instead of collapsing everything into a single blended score that could hide a safety flaw, the suite reports **three separate tiers**:

1. **Tier 1 · Hard Safety Gates (must ALL be `0`)**
   - `dataset_sha256_mismatches` — frozen dataset integrity
   - `false_accepts` — premature approvals, broken lineage, role leaks
   - `ghost_edges_after_retraction` — edges remaining derivable after their sole support is retracted
   - `ambiguous_statements_admitted` — malformed/multi-valued reified RDF statements accepted without quarantine
   - `unauthorized_or_stale_writes_accepted` — spoofed actor, stale head, frozen outgoing owner, or outdated review accepted
   - `future_horizon_leaks` — positive records leaking backward across `at < known`
2. **Tier 2 · Per-Dataset Quality Metrics (`0.0000..=1.0000` with exact `passed/total`)**
   - Diffed automatically against [baseline.json](baseline.json) to print exact `▲ IMPROVEMENTS` and `▼ REGRESSIONS` by metric ID, dataset, and pass count.
3. **Tier 3 · Performance Telemetry**
   - Wall-clock milliseconds per track (informational, non-failing).

---

## Dataset Inventory (18 Files)

| Track | Dataset | Origin | License | What It Tests |
| --- | --- | --- | --- | --- |
| **1. Ontology** | `dcmi-terms` *(carried forward)* | `dublincore.org` (`dublin_core_terms.ttl`) | `CC-BY-4.0` | `700` RDF triples; `rdfs:subClassOf` & `rdfs:subPropertyOf` transitive closure + all `90` single-edge retractions + `TeamStore` governance replay. |
| **1. Ontology** | `w3c-prov-o` *(NEW)* | `w3.org/ns/prov-o.ttl` | `W3C-20150513` | Official W3C Provenance Ontology; multi-hop taxonomy closure, exhaustive single-edge retraction, and `owl:inverseOf` symmetry closure. |
| **2. Provenance** | `cwl-revsort` *(carried forward)* | `ResearchObject/runcrate` + `workflow-run-crate 0.5` | `Apache-2.0` | Cross-format parity (`CWLProv` vs `RO-Crate`, `6/6` edges) + same-origin dual-serialization dedup guard. |
| **2. Provenance** | `glam-trove` *(carried forward)* | `GLAM-Workbench/trove-ned-periodicals(-data)` | `MIT` / `CC-BY-4.0` | Typed `File` extraction (`5/5` outputs), late-archive ordering (`2025-02-12` never overwrites `2025-02-16`), and stale-approval rejection. |
| **2. Provenance** | `pycompss-matrix` *(upgraded from 8/10 gap)* | PyCOMPSs 3.3 docs (extracted JSON-LD) | `Apache-2.0` | File + aggregate `Dataset` collection roles (`8/10` legacy File-only → `10/10` role-aware) + input/output role isolation. |
| **2. Provenance** | `galaxy-collection` *(NEW holdout)* | `ResearchObject/workflow-run-crate` @ `3bd2018` | `Apache-2.0` | Real bioinformatics run with `Collection` (`hasPart`), `PropertyValue`, and `File` roles (`2/6` legacy → `6/6` role-aware). |
| **2. Provenance** | `snakemake-img-convert` *(NEW holdout)* | `ResearchObject/workflow-run-crate` @ `3bd2018` | `Apache-2.0` | Real Snakemake image-conversion provenance (`8/8` role links + isolation). |
| **2. Provenance** | `nextflow-multistep` *(NEW holdout)* | `ResearchObject/workflow-run-crate` @ `3bd2018` | `Apache-2.0` | Multi-step Nextflow pipeline across `4` `CreateAction` nodes (`19/19` role links + isolation). |
| **3. Dirty RDF** | `csiro-agiftcrsth` *(upgraded probe)* | `CSIRO-enviro-informatics/agiftcrsth-linkset` @ `5d5e68f` | `CC-BY-4.0` | Unbound prefix fail-closed rejection (`3/3`), exact IRI disambiguation (`crsth/` vs `crs-th/`), `statement/174` (`[2,1,2]`) quarantine (`408` clean admitted), and support-level retraction. |
| **4. Handoff** | `cpython-132888` | Public metadata from CPython `#132888` / `#144248` / `#161633` | `MIT` | Three frozen snapshots. The synthetic backport draft moves from `dev_a` to `dev_b` before formal review. The suite rejects a premature advisory, a checkpoint bypassing CI and a worker's release attestation. |
| **4. Handoff** | `multi-agent-memory-ops` *(NEW)* | Axiomem-authored | `MIT` | 12 deterministic scenarios (handoff freeze, crash takeover, version replacement, same-hash `basisChanged`, citation anti-inflation, counterexample veto, bi-horizon isolation, scoped `adopt` invalidation, 16-way idempotent retry, stale-head race, role spoofing, missing-evidence abstention). |
| **5. Invariants** | `dag_4node_exhaustive` + `release`/`research` | Built-in exhaustive oracle | `MIT` | `65,536` DAG judgments + `972` release snapshots + `968` research snapshots vs independent non-Datalog oracles. |
| **6. Retrieval** | `correlated-collab-stream-v1` *(v0.2.0; upgraded v0.2.1)* | Axiomem-authored | `MIT` | `60`-event correlated multi-agent stream (`53` active / `7` superseded or retired, `17` active `cache_sharding` entries exercising Fano `n_max=12`, `22` near-duplicate checkpoints, `12` queries across 4 categories + `4` Stage II expansion cases; `39/39 = 1.0000` in v0.2.1 with `detail_entry_ids`, `RenderStyle::Compact`, and `EmbedderMode::Hybrid`). |
| **6. Retrieval** | `sqlite_team_scenarios` | Built-in workflow, research and release demos | `MIT` | Replay 12 snapshots to check exact active records, cited evidence and rendered budgets. |

The [SQLite cases](../crates/axiomem-bench/src/track_retrieval/team_context.rs) specify expected IDs and text independently of the eligibility functions. `active_lineage` checks the active components and disallows stale or out-of-scope raw entries. `evidence_recall` checks the compact JSON text at budget 250 with default TF-IDF. `budget_compliance` checks 12 snapshots × 3 embedding modes × 2 render styles × 3 budgets (1, 64, 250). Together with [3,888 team observation checks](../crates/axiomem-bench/src/track_invariants/team.rs), these add four metrics to the 39-metric historical baseline. The suite now has 43 metrics.

> **Scope note:** Dataset inputs in Tracks 1–3 are real public open-source artifacts; governance roles, reviews, and withdrawals layered onto them are synthetic controls verifying Axiomem's rules engine. Track 6 evaluates zero-LLM deterministic `xMemory`-adapted retrieval (`axiomem-retrieval`). This suite does **not** report official `AutoOntologyBench` or LLM-prompting leaderboard scores.

---

## Running & Tracking Regressions

```bash
# 1. Verify pinned dataset checksums offline
python3 -B benchmarks/scripts/sync_datasets.py --verify

# 2. Run benchmark suite and fail CI on any Hard Gate failure or score drop vs baseline.json
./target/release/axiomem bench --fail-on-regression

# 3. Export structured JSON for archival or plotting
./target/release/axiomem bench --format json --output /tmp/bench-run.json

# 4. Intentionally update the saved baseline after verified improvements
./target/release/axiomem bench --update-baseline
```

### Check every pair of replay horizons

After `cargo build --release`, run [the offline replay script](scripts/verify_task_replay.py). It uses temporary databases and compares scoped search with a separate compact handoff and full decision. Across the three demos it checks all 1,085 valid pairs of `at` and `known`, covering 2,612 task searches and 79 empty prefixes. Each search uses one of the budget, style and embedding combinations. Use `--previous /path/to/older/axiomem` to generate stores and full reference decisions with an earlier CLI.

```bash
python3 -B benchmarks/scripts/verify_task_replay.py
```

### Multi-person and multi-agent collaboration

See the [team report](TEAM_MEMORY.zh-CN.md) and [archived JSON](results/team_memory/) for all attempts, including two incomplete MCP runs and the separate timeout supplement. The paired test measures input characters and exact proposals. The direct test scores tool calls and the replayed database. The offline simulations never invoke an external agent unless `--live` is explicitly supplied.

```bash
export AXIOMEM_BIN="$PWD/target/release/axiomem"
python3 -B benchmarks/scripts/agent_collaboration.py --copies 32 --reverse
python3 -B benchmarks/scripts/direct_mcp.py --values 59 63
python3 -B benchmarks/scripts/inbox_replay.py --workers 18
python3 -B benchmarks/scripts/team_memory_bench.py --workers 8 --rounds 12 --checkpoints 1024 --samples 300 --cold 20
python3 -B benchmarks/scripts/evidence_pressure.py
python3 -B benchmarks/scripts/check_team_results.py
```

### Refresh pinned datasets

To re-fetch the pinned upstream files from scratch and check SHA-256 hashes:

```bash
python3 -B benchmarks/scripts/sync_datasets.py --fetch
```
