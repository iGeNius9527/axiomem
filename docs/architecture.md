# Axiomem Architecture Reference

## 1. Design Philosophy: From Chat Logs to Accountable Provenance

Axiomem treats multi-agent memory as a **verifiable state-transition ledger**, not a blob of summarized text. Following the Qin principle of *Wu Le Gong Ming* (物勒工名), every claim, artifact, test attestation, citation, approval, and handoff bears:

1. **Identity (`actor`)** — bound by the host, never spoofable in payloads.
2. **Version & Content Digest (`event_id` + `sha256`)** — tying tests and approvals to exact UTF-8 bytes.
3. **Explicit Lineage (`inputs`, `adoptions`, `source`, `replaces`)** — never inferred from prose similarity.

---

## 2. Stratified Datalog Semantics

Rules live in `ontologies/work.ontology.json` (`axiomem-work/1`) and `ontologies/evidence.ontology.json` (`axiomem-evidence/1`). Each rule takes the form:

```json
[stratum, "rule_name", "head_pred var...", "pos_premise...", "!neg_premise..."]
```

Static compile-time guarantees in `crates/axiomem-ontology`:
- Base and derived predicates are strictly disjoint.
- Every variable carries a single declared type (`Task`, `Agent`, `Record`, `Suite`, `Root`).
- Positive premises reside at `level <= stratum`; negated premises (`!pred`) reside strictly at `level < stratum`.
- Every variable in the head or negative premises appears in at least one positive premise (range restriction / safety).

Because the object universe is finite and rules never invent new constants, fixpoint evaluation terminates deterministically at every stratum.

### Strata Overview (`axiomem-work/1`)
1. **Stratum 1**: Transitive task dependencies (`upstream`), approval/objection flags (`support`, `objection`, `conflict`), `published`, and `frozen`.
2. **Stratum 2**: Invalidation (`superseded`, `unverified`, `negative`), upstream staleness propagation (`broken-input`), and `invalid-lineage`.
3. **Stratum 3**: Task completion (`done`) and review readiness (`needsReview`).
4. **Stratum 4**: Ancestor blocking (`blockedBy`, `blocked`).
5. **Stratum 5**: Permitted write capabilities (`canAccept`, `canWork`).

When domain assurance policies are configured (`format = 2`), `axiomem-evidence/1` adds `missingTest`, `againstEvidence`, `mixedEvidence`, `corroborated`, `hold`, and `basisChanged`, and appends `!againstEvidence v` to `review` so failed builds can be repaired immediately without waiting for a vote.

---

## 3. Dual Graphs & Basis-Change Detection

- **Plan Graph (`Task -> Task`, `requires`)**: Declares what work depends on what.
- **Consumption Graph (`Record -> Record`, `uses`)**: Records the exact upstream artifact IDs bound in `inputs` and `adoptions` when a checkpoint or artifact was written.

Whenever an upstream artifact `dep` receives a later evidence mutation (`attest`, `revoke`, `retire`) whose logical sequence number satisfies `change.seq > record.seq`, `basisChanged(record, dep)` fires, marking `record` as `stale` (`RECHECK`) even when `dep`'s content SHA-256 did not change.

---

## 4. Bi-Horizon Time (`at` / `known`)

Every event receives a monotonically increasing logical sequence `seq` (`1..=head`). Queries accept `0 <= at <= known <= head`:

- `events[..at]` forms the **work horizon** (what work, artifacts, and positive evidence existed at logical step `at`).
- `events[at..known]` supplies **retroactive corrections only**: `withdraw`, `revoke`, `retire`, and replacing `attest` (`replaces != null`) may invalidate items already present in `events[..at]`, never smuggling new positive artifacts or approvals backward in time.

Setting `at == known` strictly reconstructs what was known at that step.

---

## 5. Scoped Cross-Branch Adoption (`adopt`)

Parallel tasks can share verified findings without merging entire branches or inheriting revoked approvals:

- An adoption link is uniquely keyed by `(task, finding, purpose)` and records `{ source_task, finding, purpose, adopted_by, adopted_at_seq, event_id }`.
- Live status is computed dynamically:
  - `superseded` — `source_task` moved to a newer focus record.
  - `needs_review` — `finding` is currently `invalid`.
  - `stale_basis` — `finding`'s underlying evidence changed after `adopted_at_seq`.
  - `active` — safe for consumption via `adoptions: ["<finding>"]` in `checkpoint` / `submit`.

---

## 6. Storage & Concurrency Guarantees

- SQLite runs in `WAL` mode with `busy_timeout = 8s` and `BEGIN IMMEDIATE` write transactions.
- Four triggers (`immutable_{project,events}_{UPDATE,DELETE}`) abort mutations in SQLite.
- Each event stores `hash = SHA256(canonical_json([prev_hash, event]))`, anchored to `SHA256(canonical_json(config))`.
- Exact retries sharing `(event_id, actor, op, canonical_data)` return `duplicate: true` with the original `seq`. Reusing `event_id` with any difference fails closed.
