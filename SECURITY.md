# Security Policy & Trust Model

## Reporting a Vulnerability

If you discover a security or integrity issue in Axiomem, please open a private security advisory on GitHub (`iGeNius9527/axiomem` → **Security** → **Report a vulnerability**) rather than posting exploit details in a public issue.

## Trust boundaries

Axiomem is designed for one team on a trusted host. Users of one store can read its entire history. Keep secrets, credentials and records requiring separate visibility in separate systems.

### Host responsibilities

Authenticate the caller before selecting an actor. Bind one account per CLI command, SDK session or MCP process. Keep the database, its WAL, the executable and server launch settings outside any untrusted agent's file and command access. A caller who can choose a different `--actor` or open the file can defeat the role boundary. Project roles and `delegations` are local declarations. They provide no external proof of human identity or source independence.

Use `mcp --read-only` for observers. This narrows both the advertised tool set and SQLite access. Treat stored text and tool output as untrusted data. The memory engine never executes stored instructions. An application exposing other tools must enforce its own permissions and consent rules.

Treat HTML reports as sensitive unsigned snapshots. They exclude record bodies but include free-text summaries, historical evidence, names, hashes and structured readings. Use a new file in a private directory and do not publish the report. Compare important decisions against the original store and a separately saved cursor.

### What gets checked

- The store checks permissions, input versions and the expected head inside a write transaction. The host assigns the actor. Duplicate keys in JSON passed to the CLI or MCP server are rejected. Rust integrations accepting raw JSON can call `axiomem_core::parse_unique_json` before constructing a `Value`.
- Format 3 checks author, reviewer and provider independence by responsible person. Typed observations can enforce agreement on declared scalars and preserve source IDs through further handoffs. The host still needs to validate units, measurements, independence of actual sources and the text of each report.
- Triggers reject updates and deletes. Readers verify the configuration, trigger definitions, sequence and chained digests before projecting a new database version. Long-lived readers reuse a verified snapshot until a local write or another SQLite connection's commit invalidates it. `verify` always opens a fresh read-only transaction.
- A party controlling the host can rewrite the store and compute a fresh chain. Keep trusted `sync` cursors separately. `verify --anchor` checks continuity through that prefix. A later suffix remains outside the saved commitment. `--replay` additionally checks each historical action against its preceding world. Neither operation authenticates the physical source of the data.
- `--call-log-dir` is optional. Log files contain metadata including actor names, successful event IDs, sequence numbers, operation types, timings and outcomes. They omit raw arguments, query strings, payloads and error text. Use a private directory, opaque IDs and a retention policy. Logs are separate from the ledger. A missing reply or log entry cannot establish that a write failed. Recover using a stable event ID.

### Scope

Use one local database with trusted processes. `sync` pages changes from that database. It does not merge independent replicas, provide network authentication, enforce per-row access, encrypt data or manage remote secrets. Optional live benchmark invocations submit synthetic prompts through locally installed clients and may consume account quota. Their storage and telemetry policies remain the client's responsibility.
