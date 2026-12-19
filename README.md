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
| `crates/axiomem-sdk` | Ergonomic Rust Agent SDK (`Insert` / `Update` / `Amend` / `Query`) + universal LLM tool JSON Schemas & dispatcher. |
| `crates/axiomem-cli` | `axiomem` binary (`init`, `insert`, `update`, `amend`, `write`, `query`, `trace`, `verify`, `demo`, and built-in stdio `mcp` server). |
| `sdks/python` | Zero-dependency Python 3.9+ Agent SDK with OpenAI / Anthropic tool schemas and `ToolDispatcher`. |
| `docs/` | Deep technical reference ([architecture.md](docs/architecture.md)) and Chinese guide ([guide.zh-CN.md](docs/guide.zh-CN.md)). |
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
| **Human Causal Trace** | `axiomem trace <db>` renders a concise event timeline with state-transition impacts and a per-task Maker's Mark provenance tree — built for fast root-cause debugging rather than raw log dumping. |

---

## Verified Invariants

Every `cargo test --workspace` run executes exhaustive finite-model checks against independent non-Datalog oracles:

- **65,536 task usability judgments** across all 64 forward 4-node DAGs × 256 review combinations (`16,384` snapshots): **0 discrepancies** (`local_only_errors = 7,383` prevented by transitive lineage propagation).
- **1,940 domain assurance snapshots** (`972` engineering release + `968` research evidence) against direct boolean set oracles: **0 false accepts, 0 false blocks, 0 wrong conflict flags**.
- **Concurrency & tamper tests**: `Barrier`-synchronized racing writes, 16-way concurrent idempotent adoption retries, SQLite immutability trigger enforcement, and direct hash-chain tamper detection.

*(These exhaustive checks verify the compiled rule semantics over finite states; they do not claim benchmark superiority over alternative LLM prompting strategies or production scale.)*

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
./target/release/axiomem query /tmp/axiomem-demo.sqlite next resume report --at 18 --known 18

# Human-friendly causal timeline + Maker's Mark lineage tree (read-only, no actor required)
./target/release/axiomem trace /tmp/axiomem-demo.sqlite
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

Axiomem v0.1.0 is intentionally focused as a **local-first, single-team SQLite substrate**:

- **Host-bound identity**: Actor identity is assigned by the trusted host via CLI arguments, SDK session creation, or MCP startup flags — never inside event payloads.
- **Shared team visibility**: All members of a single SQLite store can read all records inside that file. Do not store secrets, credentials, or cross-tenant confidential data in the same database.
- **Hash chain ≠ external PKI**: The SHA-256 chain detects accidental corruption and casual edits, and SQLite triggers block `UPDATE`/`DELETE`, but someone with full filesystem control over the DB file can rewrite the entire file from genesis unless anchored externally.
- **Non-goals in v0.1.0**: Distributed multi-master sync, member-level encryption, vector/embedding search, or executing external side effects (deployments, emails, payments).

See [SECURITY.md](SECURITY.md) and [docs/architecture.md](docs/architecture.md) for details.

---

## Contributing

Contributions are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request.

## License

Licensed under the [MIT License](LICENSE).
