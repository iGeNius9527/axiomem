# Axiomem (矩刻)

> **Local shared memory for people and agents. Check who did the work, what evidence they used, and whether it still holds.**
>
> *Inspired by "物勒工名" (Wu Le Gong Ming — the ancient Qin manufacturing principle of engraving a maker's mark on every component so any failure can be traced back to its exact origin).*

[English](README.md) | [简体中文](README.zh-CN.md)

[![CI](https://github.com/iGeNius9527/axiomem/actions/workflows/ci.yml/badge.svg)](https://github.com/iGeNius9527/axiomem/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

---

## Why Axiomem?

Two agents hand off a report. After approval, a lab corrects its measurement. The team needs answers to a few concrete questions.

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
    E --> F["Stratified Datalog Reasoner<br/>(work · evidence · team · observations · Proof DAG)"]
    F -->|"resume / board / record"| B
    F --> H["Select current task inputs and their evidence"]
    H -->|"search --task · handoff and excerpts from one snapshot"| B
    F -->|"axiomem trace"| G["Human Causal Trace & Maker's Mark Tree"]
```

### Workspace Layout

| Path | Description |
| --- | --- |
| `ontologies/` | Declarative JSON ontologies for work, evidence, team identity and observations. |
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

The current checkout has 6 hard safety gates (each must be `0`) and **43 metrics**. Four extend the [39 historical metrics](benchmarks/baseline.json). Three check task retrieval and one covers 3,888 team evidence states. See [team benchmarks and raw results](benchmarks/TEAM_MEMORY.zh-CN.md) for direct MCP calls by Codex and OpenCode, concurrent writers, corrections and archive latency. The [published comparison](benchmarks/PUBLIC_COMPARISON.md) covers v0.2.1.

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
# Use --brief for just the decision, changes and causal references
./target/release/axiomem query /tmp/axiomem-demo.sqlite next resume report --at 18 --known 18 --brief

# Read the handoff and relevant evidence from the same snapshot
./target/release/axiomem search /tmp/axiomem-demo.sqlite next "labC corrected swapped columns" \
  --task report --at 18 --known 18 --budget 250

# Human-friendly causal timeline + Maker's Mark lineage tree (read-only, no actor required)
./target/release/axiomem trace /tmp/axiomem-demo.sqlite

# Zero-LLM xMemory hierarchical search (Compact [#seq] output by default; supports --embedder tfidf|dense|hybrid and --verbose-context)
./target/release/axiomem search /tmp/axiomem-demo.sqlite next "evidence amendment report" --budget 250 --embedder hybrid --compact
```

Read `data.resume` in the second query. The claim `hyp` is unchanged, but `fix` (#17) corrected swapped A/B columns and `audit` (#18) approved the claim again. The report used the earlier figures, so its state is `RECHECK` and the next action is `revalidate`. The corrected values appear in `data.rendered_context` with the #17 citation.

`--task` restricts search to the task, its usable direct inputs and active adopted findings, including their evidence. Omit it to search the team. `--budget` limits rendered evidence only, estimated as the Unicode character count divided by four and rounded up. The decision and JSON metadata are separate. See the [architecture reference](docs/architecture.md) for details.

### 3. Connect Any Python Agent

```bash
PYTHONPATH=sdks/python/src AXIOMEM_BIN=target/release/axiomem python3 examples/python_agent_handoff.py
```

```python
from axiomem import AxiomemClient, ToolDispatcher, openai_tools

client = AxiomemClient("project.sqlite")
client.init(
    title="My Project",
    roster={"lead": "lead", "mei": "worker", "agent_a": "worker", "agent_b": "worker", "reviewer": "reviewer"},
    delegations={"agent_a": "lead", "agent_b": "mei"},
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

Use the [Python Inbox](sdks/python/README.md#resume-a-subscription-after-a-restart) to persist a separate delivery position for each actor and consumer. If the process exits before acknowledging a page, its next session receives the same event range.

The default tools are `axiomem_query`, `axiomem_insert`, `axiomem_update` and `axiomem_amend`. Use one process per actor against the same local store. Add `--read-only` to expose just queries. The optional `--call-log-dir` writes per-process metadata into an existing private directory.

### 5. Check a corrected measurement

Use the binary built from this checkout. The [team configuration](examples/configs/explicit-team.json) binds the agents to people, reserves signing for a separate reviewer and names the measurement fields.

```bash
DB="$(mktemp -d)/demo.sqlite"
A=./target/release/axiomem
PYTHONPATH=sdks/python/src AXIOMEM_BIN="$A" python3 examples/python_agent_handoff.py --db "$DB"
"$A" query "$DB" editor sync
"$A" query "$DB" editor audit 'fact:b_after_pct=51'
"$A" query "$DB" editor audit 'fact:b_after_pct=49'
"$A" query "$DB" editor audit --principal mei --operation submit
"$A" verify "$DB" --replay
PAGE="$(dirname "$DB")/history.axiomem.html"
PYTHONPATH=sdks/python/src AXIOMEM_BIN="$A" python3 -m axiomem.report "$DB" editor --replay --output "$PAGE"
printf '%s\n' "$PAGE"
```

Open the printed file locally in a browser. In the Chinese report, choose `brief1` and switch between 更正前 (as known then) and 事后复核 (reassessed). The same submission goes from usable to stale. Keep the HTML private. It includes names, summaries and historical measurements.

The old value survives in `evB`, `cp1` and `brief1`. Only the corrected `evB_fix` and `brief2` have current support. Compare `--at 12 --known 12` with `--at 12 --known 14` to see the effect of the correction on the original decision. See the [architecture reference](docs/architecture.md) for the protocol.

---

## Scope & Security Boundaries

A trusted host binds all accounts for a single team. Explicit `delegations` select format 3. Existing stores retain their own rules. The engine checks declared scalar values, evidence and versions. People still need to verify the real measurements and the meaning of the prose.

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
