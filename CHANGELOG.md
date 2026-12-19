# Changelog

All notable changes to Axiomem (矩刻) are documented in this file.

## [0.2.0] - 2026-12-19

### Added
- **Zero-LLM `xMemory`-adapted hierarchical retrieval crate (`crates/axiomem-retrieval`)** implementing decoupling-before-aggregation (`RawEntry -> Segment -> typed MemoryComponent + #seq Maker's Mark -> Fano-bounded MemoryGroup`, `max_group_size = 12`), Eq. (1)–(3) online attach/split/merge maintenance, non-destructive `detach_superseded`, and Stage I/II adaptive retrieval (Eq. 4–5) with pluggable `Embedder` (`TfIdfCharWordEmbedder` for English, CJK, identifiers, and hashes) and `UncertaintyEstimator` (`CoverageUncertaintyEstimator`) traits.
- **Read-only world projection helper** `TeamStore::project_world(at, known)` in `axiomem-core` for single-transaction retrieval indexing.
- **SDK, CLI, stdio MCP, and Python SDK v0.2.0 search surface**: `AgentSession::search`, `axiomem_query` with `kind="search"` and `budget` (`1..=8000`, default `250`), top-level `axiomem search <db> <actor> <query> [--budget 250] [--at A] [--known K] [--compact]`, and `session.search(...)` in Python.
- **Track 6 retrieval benchmark & dataset (`benchmarks/datasets/retrieval/correlated_collab_stream.json`, 18/18 MANIFEST verified)**: `60`-event correlated collaboration stream, 4 new Tier-2 metrics (`39` total, `0` Hard Safety Gate violations, `0` regressions vs v0.1.1, `938ms` release), 3 diagnostic ablations, and `eval_correlated_stream` example binary.
- **Stage II unmatched-line fallback** in `axiomem-bench/src/fact_graph.rs` (`[unmatched-ctx]`, `120`-token cap, superseded `(subj, old_obj)` and `seq` guards), lifting deterministic `MAB-800` reachability from `719/800` to `721/800` (`0/800` stale).
- **Bilingual `xMemory` architecture & extension guides** (`docs/xmemory-integration.md`, `docs/xmemory-integration.zh-CN.md`) and `benchmarks/results/public_comparison_v0.2.0.json` (live `flash` QA/handoff clearly labeled as carried forward from v0.1.1).

### Fixed
- Relevance-gated Stage I selection in `axiomem-retrieval/src/retrieve.rs` so irrelevant near-duplicate clusters cannot crowd out higher-relevance matches during Eq. (4) backbone selection.

## [0.1.1] - 2026-12-19

### Added
- **Compact causal handoff projection (`resume_brief` / `--brief`)** across `axiomem-core`, `axiomem-cli` (`query ... resume <task> --brief`, `--compact`, `resume-brief`), `axiomem-sdk` (`AgentSession::resume_brief`, `axiomem_query` `brief=true`), stdio MCP, and Python SDK (`session.resume(..., brief=True)`). Preserves 100% decision parity with full `resume` (`15/15` snapshots) while compressing payload size **`15.7×`** (`1,687.9 → 107.5` est. tokens) and lifting live evidence attribution F1 (`0.4835 → 0.9077`, recall `1.0000`) with minimal Maker's Mark `causal_ids`.
- **Two new regression metrics & ablation** in `axiomem-bench`: `handoff.resume_brief.decision_parity`, `handoff.resume_brief.token_efficiency`, and `resume_projection_tokens` (`35/35` total metrics, `0` Hard Safety Gate violations).
- **Symmetrical intermediate-depth inverse hub pruning** in `fact_graph.rs` (`distinct_subjects <= 2` for `depth >= 1`, `<= 8` at seed depth), cutting `MAB-262K` active context from `210` to `130` est. tokens (`4.43×` smaller than `Append-Only KG`).
- **v0.1.1 paired evaluation results** in `benchmarks/results/public_comparison_v0.1.1.json`.

### Fixed
- `World::resume()` now includes scoped cross-branch `adopt` findings in its `evidence` lineage array.

## [0.1.0] - 2026-12-19

### Added
- **Stratified Datalog ontology engine** (`crates/axiomem-ontology`) with embedded `axiomem-work/1` and `axiomem-evidence/1` specifications, fail-closed static validation (type safety, variable safety, stratification), canonical JSON SHA-256 fingerprinting, and deterministic Proof DAG explanations (`explain`).
- **Local-first SQLite core** (`crates/axiomem-core`) with bundled SQLite, WAL mode, append-only immutability triggers, SHA-256 hash chain verification, optimistic concurrency (`expected == head`), exact `event_id` idempotency, dual dependency graphs (`Task -> Task` vs. `Record -> Record`), two-phase handoff (`checkpoint -> offer -> accept`), emergency `takeover`, bi-horizon replay (`at` / `known`), domain assurance policies (`release` and `research`), and scoped cross-branch `adopt` links.
- **Human causal trace engine** (`axiomem trace`) rendering chronological causal impacts and Maker's Mark provenance trees (`timeline`, `tree`, `full`, and `json` modes) without requiring an actor identity.
- **Rust Agent SDK** (`crates/axiomem-sdk`) organized around `Query`, `Insert`, `Update / Handoff`, and `Amend` verbs, plus universal LLM tool schemas and category-safe dispatcher.
- **CLI & built-in stdio MCP server** (`crates/axiomem-cli`) providing `init`, `insert`, `update`, `amend`, `write`, `query`, `trace`, `verify`, `demo`, and `mcp` subcommands.
- **Zero-dependency Python 3.9+ Agent SDK** (`sdks/python`) with OpenAI / Anthropic tool definitions, `ToolDispatcher`, and runnable multi-model handoff example.
- **Exhaustive invariant test suites** verifying `65,536` DAG task judgments and `1,940` domain assurance snapshots with zero discrepancies.
- **Bilingual documentation** (`README.md`, `README.zh-CN.md`, `docs/architecture.md`, `docs/guide.zh-CN.md`), MIT License, and GitHub Actions CI workflow.
