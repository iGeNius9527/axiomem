# Changelog

All notable changes to Axiomem (矩刻) are documented in this file.

## [Unreleased]

### Added
- `axiomem.inbox.Inbox` and `python3 -m axiomem.inbox` persist per-actor, per-consumer sync positions separately from the team log, with explicit acknowledgement and replay across restarts.
- `python3 -m axiomem.report` exports a private, offline Chinese view of history, corrections and local artifact checks from verified read-only snapshots.
- Explicit format 3 teams with human principals, one-hop agent delegation, principal-level review and provider independence, and pinned primary evidence across transfers and branch merges. Formats 1 and 2 keep their existing rule sets.
- Optional typed measurements and downstream claims. Disagreement blocks approval. A correction invalidates the old basis and its derived reports. Historical `fact:field=value` queries distinguish original observations from downstream assertions.
- `sync` with per-observer prefix cursors and derived changes, and `audit` with actor, principal, task, operation, exact event and one-hop relation filters. `verify` accepts a trusted anchor, semantic replay and exact historical file comparison.
- Persistent Python MCP sessions, read-only access, optional metadata logs and typed Rust and Python write helpers. [Collaboration benchmarks](benchmarks/TEAM_MEMORY.zh-CN.md) cover real client attempts, offline workers, repeated citations and 3,888 independent observation checks.
- Search for an exact active citation by component ID (`id:fix`) or rendered sequence marker (`[#17]`) within the requested scope and time horizons.
- Search now returns `data.rendered_context`. Supply `--task` in either CLI search form, `task` in Python or MCP, or `SearchOptions.task` in Rust to read the compact handoff and relevant evidence from a single snapshot. Existing unscoped search remains team-wide.
- Research citations carry the original attestation and independent source root. Blockers show relevant objections, counterevidence and withdrawals. The Python example follows a correction through resubmission and independent review.
- Three retrieval metrics exercise the SQLite projection at 12 snapshots with 216 budget checks. The terminal report marks metrics missing from the historical baseline as `+ NEW`.
- The CPython replay checks the fixture's expected handoff action and owner on a synthetic draft before formal review. It also tests pending CI replay and rejects a worker's attempt to attest a release.

### Fixed
- Reject ambiguous duplicate JSON keys before applying an action or accepting a roster. A read-only session advertises no write operations or write head.
- Reuse verified events and one immutable projection on unchanged connections. Invalidate after external commits and local writes. Repeated citations stay accessible by exact ID and no longer dominate the ranking of primary evidence.
- Search excludes stale focus records, associated reviews and evidence, and outdated correction reasons from active results. A later source retirement can invalidate a historical record without importing future prose. Dynamic detachment also protects raw and segment expansion.
- Both stages share the rendered evidence budget, including citations and line breaks. Oversized first hits can use a marked excerpt. Decision fields and JSON metadata remain outside the estimate.
- Both handoff views agree with the write gate when an adoption needs renewal after an evidence change. Stale checkpoint instructions are omitted from the brief. No store migration or ontology change is required.
- MCP and Python tool dispatchers reject unknown top-level fields, nulls and incompatible types. Omit optional fields to use defaults. Python no longer coerces fractional or boolean values to a valid write head.

## [0.2.1] - 2026-12-19

### Added
- **Direct component-to-detail linkage & dual-channel Stage II uncertainty** in `axiomem-retrieval`: `MemoryComponent::detail_entry_ids`, two-tier `adaptive_expand` (Tier 1 linked details, Tier 2 sibling entries with Jaccard `>= 0.62` suppression unless `delta U_lex > 0`), and `CoverageUncertaintyEstimator` combining morphological-stem lexical coverage (`U_lex`) with anchored specificity deficit (`U_spec`), lifting `multi_fact_recall` from `34/35 (0.9714)` to **`35/35 (1.0000)`** (`axiomem-bench-v1` **`39/39 = 1.0000`**, `973ms`, `0` Hard Safety Gate violations) and solving `q08` with zero dataset hardcoding.
- **Compact context rendering & Stage I tail pruning**: `RenderStyle::Compact` (default `[#seq] id: text`, keeping `[raw #seq topic] text` for empty-backbone flat baselines and `render_context_verbose()` / `--verbose-context` for verbose metadata) + `min_relative_component_score = 0.18`. Cut correlated-stream `xmemory_revisable` from `457.2` to **`309.2` avg est. tokens** (`-32.4%`, below `flat_topk_active` `317.7`) and budget-sweep `retrieval_coverage_token_cost` from `573.67` to **`271.25` est. tokens (`-52.7%`)**.
- **Native contiguous dense & hybrid embedder backends**: zero-alloc `SparseVec::dense: Vec<f32>` (`EmbeddingVec`), `SparseVec::from_dense` / `from_hybrid`, `EmbedderMode::{TfIdf, Dense, Hybrid}`, `SemanticHashDenseEmbedder` (256-dim signed JL multi-hash with morphological stems), `HybridEmbedder`, `FnDenseEmbedder`, `PrecomputedDenseEmbedder`, `ConfiguredEmbedder`, and `TeamMemoryIndex::from_world_with_mode` / `from_world_with_embedder` / `search_store_with_mode`.
- **SDK, CLI, stdio MCP, and Python SDK v0.2.1 flags**: `AgentSession::search_with_options`, `--embedder tfidf|dense|hybrid` + `--verbose-context` on `axiomem search` and `query ... search`, matching MCP `axiomem_query` schema properties, and Python SDK `0.2.1` (`session.search(..., embedder=..., verbose_context=...)`).
- **v0.2.1 evaluation report (`benchmarks/results/public_comparison_v0.2.1.json`)** adding `xmemory_hybrid_dense` (`35/35` deterministic, `33/35` live, `0/12` stale, `4.50` cited IDs/query) and fresh 60-call `model="flash"` QA (`xmemory_revisable`: **`34/35 = 97.1%`**, `0/12` abstentions, `0/12` stale, `4.42` cited IDs/query, `309.2` avg tok; `rolling_summary`: `14/35 = 40.0%`, `7/12` abstentions).

### Fixed
- Scoped `DENSE_ABS_FLOOR` (`0.08`) in `axiomem-retrieval/src/retrieve.rs` strictly to pure-dense vectors (`vec.has_dense() && vec.entries.is_empty()`), restoring sparse lexical floor on `EmbedderMode::Hybrid` vectors (`q07` lifted `0/3 -> 3/3`).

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
