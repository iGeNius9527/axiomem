# Changelog

All notable changes to Axiomem (矩刻) are documented in this file.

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
