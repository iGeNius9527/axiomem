# Axiomem (矩刻)

> **Local-first, ontology-based accountable memory for multi-agent collaboration.**
>
> *Inspired by "物勒工名" (Wu Le Gong Ming — the ancient Qin manufacturing principle of engraving a maker's mark on every component so any failure can be traced back to its exact origin).*

[English](README.md) | [简体中文](README.zh-CN.md)

[![CI](https://github.com/iGeNius9527/axiomem/actions/workflows/ci.yml/badge.svg)](https://github.com/iGeNius9527/axiomem/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

---

## Why Axiomem?

Most AI agent memory systems store **chat summaries and vector embeddings**. When one agent goes offline, hits context compaction, or gets swapped for a different model, the successor only inherits *prose impressions* — it cannot rigorously answer:

- **Who currently owns this task**, and is a handoff in flight?
- **Which exact input version** did the previous artifact consume?
- **Did underlying evidence change** even though the upstream summary text stayed byte-for-byte identical?
- **Do two supporting citations come from independent sources**, or are they copies of the same record?
- **What am I actually allowed to do next?**

**Axiomem** replaces fragile impression-based memory with **typed ontological facts, append-only SQLite event logs, SHA-256 maker's marks, and a pure-Rust stratified Datalog reasoner**. Every task state and blocking condition is deterministically derived — with an inspectable **Proof DAG** — instead of guessed by an LLM prompt.

---

## Architecture

```mermaid
flowchart TD
    A["AI Agents / Models / Humans"] --> B["Rust SDK · Python SDK · CLI · Built-in stdio MCP"]
    B -->|"Query / Insert / Update / Amend"| C["TeamStore Write Gate<br/>(host-bound role · expected head · idempotency)"]
    C --> D["SQLite Append-Only Event Log<br/>(WAL · immutability triggers · SHA-256 hash chain)"]
    D --> E["World & Evidence Projection<br/>(dual graphs · bi-horizon at/known · scoped adoption)"]
    E --> F["Stratified Datalog Reasoner<br/>(axiomem-work/1 + axiomem-evidence/1 · Proof DAG)"]
    F -->|"resume / board / record"| B
    F -->|"axiomem trace"| G["Human Causal Trace & Maker's Mark Tree"]
```

### Workspace Layout

| Path | Description |
| --- | --- |
| `ontologies/` | Declarative JSON ontologies (`work.ontology.json`, `evidence.ontology.json`). |
| `crates/axiomem-ontology` | Pure-Rust typed, stratified Datalog reasoner with deterministic Proof DAG explanations (`explain`). |
| `crates/axiomem-core` | Local SQLite append-only store (`rusqlite` bundled), SHA-256 hash chain, dual-graph projection, domain assurance, scoped adoption, and causal `trace` engine. |
| `crates/axiomem-retrieval` | Zero-LLM `xMemory`-inspired hierarchical memory, Fano-bounded grouping (`n_max=12`), supersession detachment, direct `detail_entry_ids` Stage II specificity expansion, `RenderStyle::Compact`, and native contiguous dense/hybrid `Embedder` backends (`TfIdf`, `Dense`, `Hybrid`, `PrecomputedDenseEmbedder`) + `UncertaintyEstimator` traits. |
| `crates/axiomem-sdk` | Ergonomic Rust Agent SDK (`Insert` / `Update` / `Amend` / `Query` + `search`) + universal LLM tool JSON Schemas & dispatcher. |
| `crates/axiomem-bench` | Native Rust 6-track benchmark & regression-tracking engine (`ontology`, `provenance`, `dirty_rdf`, `handoff`, `invariants`, `retrieval`). |
| `crates/axiomem-cli` | `axiomem` binary (`init`, `insert`, `update`, `amend`, `write`, `query`, `search`, `trace`, `verify`, `demo`, `bench`, and built-in stdio `mcp` server). |
| `benchmarks/` | 18 pinned, SHA-256-verified open-source & retrieval datasets, [baseline.json](benchmarks/baseline.json), license notices, and bilingual guides. |
| `sdks/python` | Zero-dependency Python 3.9+ Agent SDK with OpenAI / Anthropic tool schemas and `ToolDispatcher`. |
| `docs/` | Deep technical reference ([architecture.md](docs/architecture.md)), `xMemory` integration ([xmemory-integration.md](docs/xmemory-integration.md)), and Chinese guides ([guide.zh-CN.md](docs/guide.zh-CN.md), [xmemory-integration.zh-CN.md](docs/xmemory-integration.zh-CN.md)). |
| `examples/` | Ready-to-use team/policy configs and end-to-end multi-model handoff script. |

---

## Core Capabilities

| Capability | How Axiomem Enforces It |
| --- | --- |
| **Memory Verbs (Insert / Update / Amend)** | Clear API separation: **Insert** new facts (`plan`, `checkpoint`, `submit`, `attest`, `cite`, `review`), **Update** ownership or scoped adoptions (`assign`, `takeover`, `offer`, `accept`, `cancel`, `adopt`), and **Amend** without erasing history (`amend_attest`, `withdraw`, `revoke`, `retire`, `reopen`). |
| **Dual Dependency Graphs** | Strictly separates **plan dependencies** (`Task → Task`, `requires`) from **actual consumed versions** (`Record → Record`, `uses`). Upstream replacement puts downstream work into `RECHECK` instead of silently rebinding it. |
| **Maker's Mark & Hash Chain** | Every artifact and checkpoint carries a SHA-256 content digest. Every event is chained in SQLite protected by `BEFORE UPDATE` / `BEFORE DELETE` immutability triggers. |
| **Model & Agent Swap Safety** | Two-phase handoff (`checkpoint → offer → accept`) freezes the outgoing agent's writes. Emergency `takeover` recovers persisted checkpoints when an agent goes offline. |
| **Domain Assurance Policies** | Built-in `release` policy (content-bound test suites; approval never overrides failing/missing tests) and `research` policy (source-root deduplication; citations never inflate independent support; single counterexample blocks approval; evidence amendment invalidates downstream basis even when claim text SHA-256 is unchanged). |
| **Scoped Cross-Branch Adoption** | Parallel tasks can explicitly `adopt` a verified finding for a stated `purpose` via a stable `(task, finding, purpose)` link without merging entire histories or inheriting revoked approvals. |
| **Bi-Horizon Replay (`at` / `known`)** | `at == known` reproduces exact historical knowledge. `known > at` retroactively applies later withdrawals, amendments, or source retirements without leaking future positive artifacts backward. |
| **Zero-LLM Hierarchical Retrieval (`xMemory`)** | Decouples events into segments and typed components with `#seq` Maker's Marks, maintains Fano-bounded groups (`n_max=12`), detaches superseded/revoked entries, and runs two-stage diversity + uncertainty-gated search via pluggable `Embedder` and `UncertaintyEstimator` traits ([docs/xmemory-integration.md](docs/xmemory-integration.md)). |
| **Human Causal Trace** | `axiomem trace <db>` renders a concise event timeline with state-transition impacts and a per-task Maker's Mark provenance tree — built for fast root-cause debugging rather than raw log dumping. |

---

## Benchmarks & Regression Tracking

Axiomem ships a stable, SHA-256-pinned benchmark suite ([benchmarks/README.md](benchmarks/README.md)) covering **18 datasets across 6 tracks** (DCMI Terms, W3C PROV-O, CWLProv/RO-Crate, GLAM Workbench, PyCOMPSs, Galaxy, Snakemake, Nextflow, CSIRO dirty RDF, CPython `#132888` 3-slice timeline, 12 multi-agent memory scenarios, exhaustive `65,536` DAG + `1,940` domain checks, and the 60-event `correlated-collab-stream-v1` retrieval track):

```bash
python3 -B benchmarks/scripts/sync_datasets.py --verify
./target/release/axiomem bench --fail-on-regression
```

Every run executes in under **1 second** (release build, `973ms`), checks 6 non-compensatory **Hard Safety Gates** (all must be `0`), and diffs all **39 metrics (`39/39 = 1.0000`)** against [benchmarks/baseline.json](benchmarks/baseline.json) to pinpoint exact improvements (`▲`) or regressions (`▼`). See [benchmarks/PUBLIC_COMPARISON.md](benchmarks/PUBLIC_COMPARISON.md) and [v0.2.1 JSON](benchmarks/results/public_comparison_v0.2.1.json) for the `MemoryAgentBench`, correlated-stream `xMemory` (TF-IDF + Hybrid dense), and 4-arm multi-agent handoff comparison.

*(These checks validate Axiomem's rules, adapters, storage, and handoff contracts; they do not claim official `AutoOntologyBench` or LLM-prompting leaderboard scores.)*

---

## 60-Second Quickstart

### 1. Build the Rust Binary

Requires Rust (stable) and a C compiler (SQLite is bundled automatically via `rusqlite`).

```bash
cargo build --release
```

### 2. Run a Synthetic Demo & Inspect Causal Trace

```bash
./target/release/axiomem demo /tmp/axiomem-demo.sqlite --scenario research
./target/release/axiomem verify /tmp/axiomem-demo.sqlite

# Notice at=18/known=18: claim SHA-256 is unchanged, yet downstream report MUST RECHECK
# Add --brief for the compact causal handoff packet (~16x fewer tokens, identical decision)
./target/release/axiomem query /tmp/axiomem-demo.sqlite next resume report --at 18 --known 18 --brief

# Human-friendly causal timeline + Maker's Mark lineage tree (read-only, no actor required)
./target/release/axiomem trace /tmp/axiomem-demo.sqlite

# Zero-LLM xMemory hierarchical search (Compact [#seq] output by default; supports --embedder tfidf|dense|hybrid and --verbose-context)
./target/release/axiomem search /tmp/axiomem-demo.sqlite next "evidence amendment report" --budget 250 --embedder hybrid --compact
```

### 3. Connect Any Python Agent

```bash
PYTHONPATH=sdks/python/src python3 examples/python_agent_handoff.py
```

```python
from axiomem import AxiomemClient, ToolDispatcher, openai_tools

client = AxiomemClient("project.sqlite")
client.init(
    title="My Project",
    roster={"lead": "lead", "agent_a": "worker", "agent_b": "worker", "reviewer": "reviewer"},
)

# Drop-in tools for OpenAI / DeepSeek / Qwen / LiteLLM (or use anthropic_tools())
tools = openai_tools()
dispatcher = ToolDispatcher(client.session("agent_a"))
```

### 4. Connect via Built-in stdio MCP Server

Each MCP process is pinned to **one host-bound actor identity** — free text from a model can never escalate privileges or spoof another agent:

```json
{
  "mcpServers": {
    "axiomem": {
      "command": "/absolute/path/to/axiomem/target/release/axiomem",
      "args": ["mcp", "--db", "/absolute/path/to/project.sqlite", "--actor", "agent_a"]
    }
  }
}
```

The MCP server exposes 4 category-enforced tools: `axiomem_query`, `axiomem_insert`, `axiomem_update`, and `axiomem_amend`.

---

## Scope & Security Boundaries

Axiomem v0.2.1 is intentionally focused as a **local-first, single-team SQLite substrate**:

- **Host-bound identity**: Actor identity is assigned by the trusted host via CLI arguments, SDK session creation, or MCP startup flags — never inside event payloads.
- **Shared team visibility**: All members of a single SQLite store can read all records inside that file. Do not store secrets, credentials, or cross-tenant confidential data in the same database.
- **Hash chain ≠ external PKI**: The SHA-256 chain detects accidental corruption and casual edits, and SQLite triggers block `UPDATE`/`DELETE`, but someone with full filesystem control over the DB file can rewrite the entire file from genesis unless anchored externally.
- **Non-goals in v0.2.1**: Distributed multi-master sync, member-level encryption, built-in cloud/neural embedding models (v0.2.1 ships local zero-LLM TF-IDF, `SemanticHashDenseEmbedder`, `HybridEmbedder`, and `PrecomputedDenseEmbedder` with pluggable `Embedder`/`UncertaintyEstimator` traits), or executing external side effects (deployments, emails, payments).

See [SECURITY.md](SECURITY.md) and [docs/architecture.md](docs/architecture.md) for details.

---

## Contributing

Contributions are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request.

## License

Licensed under the [MIT License](LICENSE).
