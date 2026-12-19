# Security Policy & Trust Model

## Reporting a Vulnerability

If you discover a security or integrity issue in Axiomem, please open a private security advisory on GitHub (`iGeNius9527/axiomem` → **Security** → **Report a vulnerability**) rather than posting exploit details in a public issue.

## Trust Boundaries (v0.1.0)

Axiomem is a **local-first, single-team** accountable memory store. Understanding what it guarantees — and what it does **not** guarantee — is essential:

### Guaranteed
- **Host-bound actor identity**: Callers specify `actor` at process/session construction time (`TeamStore::open`, `axiomem mcp --actor`, CLI positional arg). Event JSON payloads cannot override or spoof `actor`.
- **Separation of duties**: Configured `lead`, `worker`, and `reviewer` roles enforce allowed operations. Self-review and duplicate votes are rejected; on policy tasks, evidence providers cannot act as designated signers.
- **Append-only SQLite + SHA-256 hash chain**: Database triggers block `UPDATE` and `DELETE` on `project` and `events`, and every read/write verifies sequential numbering and the chained SHA-256 digest from genesis.
- **Untrusted text handling**: Stored artifact content and evidence strings are treated strictly as opaque UTF-8 data and never executed.

### Out of Scope / Not Guaranteed in v0.1.0
- **Network authentication or multi-tenancy**: There is no built-in TLS, OAuth, or per-member row-level confidentiality. Every member of a store can read all events in that `.sqlite` file.
- **Host compromise**: Someone with full OS write permissions to the SQLite file and host binaries can drop triggers and rewrite history from genesis unless hashes are anchored externally.
- **Semantic truth verification**: Axiomem verifies SHA-256 integrity, version binding, role permissions, and root independence declared in policies — it does not verify that natural-language claims match external reality.
