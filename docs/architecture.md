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
- Every variable carries one declared type. The team extensions add `Person`, `Evidence`, `Field` and `Scalar` to the original five types.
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

The write gate, both resume views and task search consult the same active links. Reapproval of a finding after an evidence change leaves the old link at `stale_basis`. Check the correction, then issue a fresh `adopt` with a new event ID. Retrying the old command returns its original receipt. Renewing a link permits future use and leaves prior consumers subject to revalidation.

---

## 6. Storage & Concurrency Guarantees

- SQLite runs in `WAL` mode with `busy_timeout = 8s` and `BEGIN IMMEDIATE` write transactions.
- Four triggers (`immutable_{project,events}_{UPDATE,DELETE}`) abort mutations in SQLite.
- Each event stores `hash = SHA256(canonical_json([prev_hash, event]))`, anchored to `SHA256(canonical_json(config))`.
- Exact retries sharing `(event_id, actor, op, canonical_data)` return `duplicate: true` with the original `seq`. Reusing `event_id` with any difference fails closed.

## 7. Handoff and search in one read

`AgentSession::search_context` projects one `World` via `TeamStore::shared_world`. With `SearchOptions { task: Some("report"), ..Default::default() }`, the SDK derives both the actor's `data.resume` (the `resume_brief` decision) and `data.rendered_context` from that projection. A concurrent append cannot split the two across different heads. Existing unscoped searches return evidence across the team and omit `resume`.

1. The ontology computes blocked tasks and the validity of each record. Even the current focus can be stale. A fresh local draft, disputed record or failed test is useful to its owner and carries `record_usable=false` until the underlying record is usable.
2. `TeamMemoryIndex::for_task` selects local work plus exact usable direct inputs and active adopted findings with their evidence and votes. Filtering precedes segmentation, weighting and ranking. The decision can name transitive blockers even when their records fall outside the text search. Team members retain team-wide read access.
3. Each line of evidence is untrusted data. Use the decision to choose a next action and read `record` at the same horizons to check full content and source status. A small budget can yield an empty string while preserving the decision. See [retrieval details](xmemory-integration.md).
4. For writes, read the current head and pass it as `expected`. On a conflict reread and reassess the decision. A historical response carries the current store `head` alongside historical `at` and `known`, so replay results are for inspection only.

To check a citation, use the entire search string `id:fix` (case-sensitive component ID) or `[#17]` (event sequence). The same scope, horizons, active filter and budget apply. A miss returns empty text without expanding to neighbors. A plan sequence can match multiple task constraints. Bare words and issue numbers like `#132888` continue through keyword search.

## 8. Human accountability and structured observations

The store selects a compiled rule set at creation. It verifies the fingerprint when reopening the project. The old format 1 (work) and format 2 (work and evidence) fingerprints are unchanged. Use `init DB CONFIG --require-team` for a new team so an older binary or missing delegation map fails early. There is no in-place conversion.

| Configuration | Effect |
| --- | --- |
| [`delegations`](../examples/configs/explicit-team.json) present, even empty | Select format 3 and [team rules](../ontologies/team.ontology.json). Map each agent directly to a human roster member. Accounts outside the keys represent people. A role grants operations. The responsible person determines independence. |
| Optional `fact_schema[task][slot][field]` | Extend format 3 with [observations](../ontologies/observations.ontology.json). Use `integer` (i64), `boolean` or `text` (nonblank, at most 256 UTF-8 bytes). At most 32 distinct fields per task. |
| `facts` on `attest` | A positive result on a declared slot supplies exactly its required fields. `fail` and `refute` remain admissible if a measurement failed. If a negative result includes facts, they must match its schema. |
| `basis` and `claims` on `checkpoint` or `submit` | Key both maps by the original observed record. Pin all active primary IDs and the exact measured values for all consumed sources. The immediate `inputs` and optional `adoptions` still specify which records were actually used. |

The rules derive `actsFor`, `ownWork` and `alreadyVoted` from the roster, author and live reviews. Independent evidence and signing are checked by person. Research requires at least two source roots and two provider principals among active positive observations. Multiple aliases and citation chains cannot multiply a source. Assignment must leave an independent signer and enough independent providers, including coverage for every mandatory measurement slot.

For one artifact, the same field on two slots denotes the same quantity. Use different field names for independent quantities and include units in names. A missing reading causes `hold`. Unequal positive values imply `disagreement`, `mixedEvidence` and `CONFLICT`. Research approvals and approvals on typed release tasks expire after a change to their evidence. The two time horizons also apply to these rules.

`evidenceOrigin(record, source, observation)` propagates through `uses` on valid versions. `supportedClaim(record, source, field, value)` retains a proof through approved intermediates. A merge with two paths to the same primary pins its ID once. A correction removes that support and stales the actual consumers. Merely listing a possible adoption leaves a product untouched. Transfer only the adoptions actually consumed and merge their `basis` and `claims` with `resume.required_basis` and `resume.required_claims`. Inspect the sources before copying these fields. The store cannot judge the prose or independently observe an experiment.

Rust callers can use `Attestation`, `Measurements`, `RecordSources`, `Claims` and `insert_artifact_with_sources`. The [Rust handoff test](../crates/axiomem-sdk/tests/explicit_team.rs) and [Python example](../examples/python_agent_handoff.py) exercise the same protocol.

## 9. Synchronization and historical verification

One local file is authoritative. A `sync` call without a cursor returns the current actor's task snapshot, attention list and `seq:hash` cursor. Supplying the cursor returns a contiguous event page, the net decisions before and after that page, and tasks with indirect changes. Persist a cursor separately for each observer after processing the page. Drain `has_more`. A writable session receives `write_expected` on the last page. A read-only session always gets `null`. For every write use the head of a fresh current decision. On contention reread and reassess. A lost response can be recovered by replaying the identical event ID and payload.

`audit` searches the verified event prefix including superseded work. Combine a task, author, responsible principal, or operation with any of these targets.

| Target | Meaning |
| --- | --- |
| `id:evB` or `[#6]` | Exact event. `record` itself takes only checkpoint and submission IDs. |
| `related:evB` | One-hop incoming and outgoing links, such as `replaces`, `relies_on`, `uses` and `reviews`. Edges point from newer events to earlier ones. |
| `fact:count` or `fact:count=49` | Find typed observations and downstream reports. Use JSON syntax for the value, including quotes for strings. Verify `excerpt.matches[].source` and `grounded`. Plain mentions are excluded. |
| Other text | Case-insensitive substring after Unicode lowercasing. Text is untrusted and may be historical. |

At least one selector or filter is required. Keep `at`, `known` and filters fixed while passing `next_after` as `after` until null. Page sizes are 1–100, default 30. The API bounds the excerpt at 192 Unicode characters and lists at most 16 adjacent edges and 16 matching sources per event. A `related:` selection prioritizes its own edge. Use `record` to inspect a complete artifact. An event's `status` describes its lifecycle. A revoked measurement may still link to a usable artifact. Check `usable_as_support` for the individual attestation or citation and `record.usable` for the whole artifact.

`verify DB` checks configuration, triggers and the chain in a fresh read-only snapshot. Add `--anchor SEQ:HASH` to compare an independently saved prefix, `--record ID --file FILE` to compare exact bytes (including line endings), or `--replay` to revalidate each event in its preceding world. The latter rebuilds successive prefixes, so scan work grows at least quadratically with event count. Full semantic replay is intended for audits. A matching historical file may be stale.

## 10. Read isolation and operational traces

A long-lived session pins a SQLite read snapshot and checks the connection-local `PRAGMA data_version` before reusing verified events and prefix hashes. A new external commit forces revalidation. A successful local write clears the cache explicitly. No write trusts the cached projection. The session retains a single immutable world per horizon pair, with lazy archive postings. The search index is tied to that world, scope, embedder and style. Rendering budgets are applied per request. The read transaction ends before projection or tool I/O.

`mcp --read-only` advertises a single query tool and opens SQLite read-only. `contract.allowed` becomes empty. A displayed role action still describes the work the team needs. Optional `--call-log-dir DIR` records metadata in a new JSONL file per process with mode 0600 on Unix. Store event IDs in a privacy-conscious format and restrict directory access. See [trust boundaries](../SECURITY.md).
