use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use axiomem_ontology::{canonical_digest, canonical_json, extended_ontology, work_ontology};
use chrono::Utc;
use rusqlite::{params, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::assurance::validate_policies;
use crate::error::{require, AxiomemError};
use crate::schema::{
    check_id, check_text, classify_operation, required_fields, validate_roster, CommandReceipt,
    Event, ProjectConfig, Role, TaskPolicy, TITLE_LIMIT,
};
use crate::trace::{build_trace, TraceReport};
use crate::world::World;

/// Verification summary returned by [`TeamStore::verify_integrity`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrityReport {
    pub valid: bool,
    pub project: String,
    pub format: u32,
    pub ontology_id: String,
    pub event_count: usize,
    pub head_hash: String,
    pub triggers_present: usize,
}

/// Parameters for creating a new local SQLite memory store.
#[derive(Debug, Clone, Deserialize)]
pub struct InitConfig {
    pub title: String,
    pub roster: BTreeMap<String, Role>,
    #[serde(default)]
    pub policies: Option<BTreeMap<String, TaskPolicy>>,
}

/// Creates a brand-new append-only SQLite memory store at `path`.
pub fn create_store(
    path: impl AsRef<Path>,
    title: &str,
    roster: BTreeMap<String, Role>,
    policies: Option<BTreeMap<String, TaskPolicy>>,
) -> Result<ProjectConfig, AxiomemError> {
    check_text(title, TITLE_LIMIT)?;
    validate_roster(&roster)?;

    let (format, ontology_fp) = if let Some(ref pol) = policies {
        validate_policies(pol, &roster)?;
        (2u32, extended_ontology().fingerprint().to_string())
    } else {
        (1u32, work_ontology().fingerprint().to_string())
    };

    let config = ProjectConfig {
        title: title.to_string(),
        roster,
        ontology: ontology_fp,
        format,
        policies,
    };

    let conn = Connection::open(path.as_ref())?;
    conn.busy_timeout(Duration::from_secs(8))?;
    conn.execute_batch("PRAGMA journal_mode = WAL; BEGIN IMMEDIATE;")?;

    let result = (|| -> Result<(), AxiomemError> {
        let existing: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'",
            [],
            |row| row.get(0),
        )?;
        require(existing == 0, "please choose an empty database path")?;

        conn.execute("CREATE TABLE project(config TEXT NOT NULL)", [])?;
        let canonical_cfg = canonical_json(&config)?;
        conn.execute(
            "INSERT INTO project(config) VALUES(?1)",
            params![canonical_cfg],
        )?;
        conn.execute(
            "CREATE TABLE events(\
                seq INTEGER PRIMARY KEY, \
                id TEXT UNIQUE NOT NULL, \
                payload TEXT NOT NULL, \
                hash TEXT NOT NULL\
            )",
            [],
        )?;

        for table in ["events", "project"] {
            for op in ["UPDATE", "DELETE"] {
                let sql = format!(
                    "CREATE TRIGGER immutable_{table}_{op} BEFORE {op} ON {table} \
                     BEGIN SELECT RAISE(ABORT, 'append only'); END"
                );
                conn.execute(&sql, [])?;
            }
        }
        Ok(())
    })();

    match result {
        Ok(()) => {
            conn.execute_batch("COMMIT;")?;
            Ok(config)
        }
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK;");
            Err(err)
        }
    }
}

/// Host-bound session handle to a local Axiomem SQLite store.
///
/// The `actor` identity is bound when opening the store; event payloads can
/// never override or spoof it.
pub struct TeamStore {
    conn: Connection,
    config: ProjectConfig,
    actor: String,
}

impl TeamStore {
    /// Opens an existing store bound to `actor`.
    pub fn open(path: impl AsRef<Path>, actor: &str) -> Result<Self, AxiomemError> {
        check_id(actor)?;
        let conn = open_existing(path.as_ref(), false)?;
        let config = load_and_check_config(&conn)?;
        require(
            config.roster.contains_key(actor),
            format!("unauthorized team member '{actor}'"),
        )?;
        Ok(Self {
            conn,
            config,
            actor: actor.to_string(),
        })
    }

    /// Returns the loaded project configuration.
    pub fn config(&self) -> &ProjectConfig {
        &self.config
    }

    /// Returns the host-bound actor ID.
    pub fn actor(&self) -> &str {
        &self.actor
    }

    /// Verifies immutability triggers, config fingerprint, sequence contiguity,
    /// and the entire SHA-256 hash chain without modifying the database.
    pub fn verify_integrity(path: impl AsRef<Path>) -> Result<IntegrityReport, AxiomemError> {
        let conn = open_existing(path.as_ref(), true)?;
        conn.execute_batch("BEGIN;")?;
        let res = (|| -> Result<IntegrityReport, AxiomemError> {
            let config = load_and_check_config(&conn)?;
            let triggers: usize = conn.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'immutable_%'",
                [],
                |r| r.get(0),
            )?;
            require(
                triggers == 4,
                format!("expected 4 append-only immutability triggers, found {triggers}"),
            )?;
            let (events, head_hash) = replay_events(&conn, &config)?;
            let ontology_id = if config.policies.is_some() {
                extended_ontology().id().to_string()
            } else {
                work_ontology().id().to_string()
            };
            Ok(IntegrityReport {
                valid: true,
                project: config.title,
                format: config.format,
                ontology_id,
                event_count: events.len(),
                head_hash,
                triggers_present: triggers,
            })
        })();
        let _ = conn.execute_batch("ROLLBACK;");
        res
    }

    /// Generates a read-only causal trace report without requiring an actor identity.
    pub fn inspect_trace(
        path: impl AsRef<Path>,
        task_filter: Option<&str>,
        record_filter: Option<&str>,
        at: Option<usize>,
        known: Option<usize>,
    ) -> Result<TraceReport, AxiomemError> {
        let conn = open_existing(path.as_ref(), true)?;
        conn.execute_batch("BEGIN;")?;
        let res = (|| -> Result<TraceReport, AxiomemError> {
            let config = load_and_check_config(&conn)?;
            let (events, head_hash) = replay_events(&conn, &config)?;
            let k = known.unwrap_or(events.len());
            let t = at.unwrap_or(k);
            require(
                t <= k && k <= events.len(),
                format!(
                    "require 0 <= at ({t}) <= known ({k}) <= head ({})",
                    events.len()
                ),
            )?;
            build_trace(
                &config,
                &events,
                head_hash,
                t,
                k,
                task_filter,
                record_filter,
            )
        })();
        let _ = conn.execute_batch("ROLLBACK;");
        res
    }

    /// Appends a single validated event inside an immediate SQLite transaction.
    ///
    /// Exact retries with the same `(event_id, actor, op, canonical data)` are
    /// idempotent and return `duplicate: true`. Reusing `event_id` with a
    /// different actor/op/payload is rejected.
    pub fn command(
        &mut self,
        event_id: &str,
        expected: usize,
        op: &str,
        data: Value,
    ) -> Result<CommandReceipt, AxiomemError> {
        check_id(event_id)?;
        require(
            required_fields(op).is_some() && data.is_object(),
            "unknown operation or non-object payload",
        )?;
        let normalized_data: Value = serde_json::from_str(&canonical_json(&data)?)?;

        self.conn.execute_batch("BEGIN IMMEDIATE;")?;
        let result = (|| -> Result<CommandReceipt, AxiomemError> {
            let (events, prev_hash) = replay_events(&self.conn, &self.config)?;

            for existing in &events {
                if existing.id == event_id {
                    let same = existing.actor == self.actor
                        && existing.op == op
                        && existing.data == normalized_data;
                    require(
                        same,
                        "event ID collision with differing actor, operation, or payload",
                    )?;
                    return Ok(CommandReceipt {
                        id: event_id.to_string(),
                        seq: existing.seq,
                        head: events.len(),
                        duplicate: true,
                        category: classify_operation(&existing.op, &existing.data),
                    });
                }
            }

            require(
                expected == events.len(),
                format!(
                    "stale head version: expected {expected}, current head is {}; re-read state and retry",
                    events.len()
                ),
            )?;

            let world = World::build(
                self.config.title.clone(),
                self.config.roster.clone(),
                &events,
                &[],
                self.config.policies.as_ref(),
            )?;
            world.validate(&self.actor, op, &normalized_data)?;

            let seq = events.len() + 1;
            let event = Event {
                seq,
                id: event_id.to_string(),
                actor: self.actor.clone(),
                op: op.to_string(),
                data: normalized_data,
                time: Utc::now().to_rfc3339(),
            };
            let payload_json = canonical_json(&event)?;
            let next_hash = canonical_digest(&json!([prev_hash, &event]))?;

            self.conn.execute(
                "INSERT INTO events(seq, id, payload, hash) VALUES(?1, ?2, ?3, ?4)",
                params![seq as i64, event.id, payload_json, next_hash],
            )?;

            Ok(CommandReceipt {
                id: event.id,
                seq,
                head: seq,
                duplicate: false,
                category: classify_operation(&event.op, &event.data),
            })
        })();

        match result {
            Ok(receipt) => {
                self.conn.execute_batch("COMMIT;")?;
                Ok(receipt)
            }
            Err(err) => {
                let _ = self.conn.execute_batch("ROLLBACK;");
                Err(err)
            }
        }
    }

    /// Projects the materialized [`World`] at logical horizon `(at, known)` inside
    /// a read-only transaction, returning `(head, at, known, world)`.
    pub fn project_world(
        &self,
        at: Option<usize>,
        known: Option<usize>,
    ) -> Result<(usize, usize, usize, World), AxiomemError> {
        self.conn.execute_batch("BEGIN;")?;
        let res = (|| -> Result<(usize, usize, usize, World), AxiomemError> {
            let (events, _head_hash) = replay_events(&self.conn, &self.config)?;
            let head = events.len();
            let k = known.unwrap_or(head);
            let t = at.unwrap_or(k);
            require(
                t <= k && k <= head,
                format!("require 0 <= at ({t}) <= known ({k}) <= head ({head})"),
            )?;
            let world = World::build(
                self.config.title.clone(),
                self.config.roster.clone(),
                &events[..t],
                &events[t..k],
                self.config.policies.as_ref(),
            )?;
            Ok((head, t, k, world))
        })();
        let _ = self.conn.execute_batch("ROLLBACK;");
        res
    }

    /// Reads a projected view (`contract`, `board`, `resume`, `resume_brief`, `record`, `history`, `trace`).
    pub fn read(
        &self,
        kind: &str,
        target: Option<&str>,
        at: Option<usize>,
        known: Option<usize>,
        after: usize,
        limit: usize,
    ) -> Result<Value, AxiomemError> {
        self.conn.execute_batch("BEGIN;")?;
        let res = (|| -> Result<Value, AxiomemError> {
            let (events, head_hash) = replay_events(&self.conn, &self.config)?;
            let k = known.unwrap_or(events.len());
            let t = at.unwrap_or(k);
            require(
                t <= k && k <= events.len(),
                format!(
                    "require 0 <= at ({t}) <= known ({k}) <= head ({})",
                    events.len()
                ),
            )?;

            if kind == "trace" {
                let report = build_trace(&self.config, &events, head_hash, t, k, target, None)?;
                return Ok(json!({
                    "actor": self.actor,
                    "head": events.len(),
                    "at": t,
                    "known": k,
                    "data": report,
                }));
            }

            let world = World::build(
                self.config.title.clone(),
                self.config.roster.clone(),
                &events[..t],
                &events[t..k],
                self.config.policies.as_ref(),
            )?;

            let data = match kind {
                "contract" => world.contract(&self.actor),
                "board" => world.board(&self.actor),
                "resume" => {
                    let task = check_id(target.ok_or_else(|| {
                        AxiomemError::Rejected("resume requires a target task ID".into())
                    })?)?;
                    world.resume(&self.actor, task)?
                }
                "resume_brief" => {
                    let task = check_id(target.ok_or_else(|| {
                        AxiomemError::Rejected("resume_brief requires a target task ID".into())
                    })?)?;
                    world.resume_brief(&self.actor, task)?
                }
                "record" => {
                    let rec_id = check_id(target.ok_or_else(|| {
                        AxiomemError::Rejected("record requires a target record ID".into())
                    })?)?;
                    let mut desc = world.describe_record(rec_id).ok_or_else(|| {
                        AxiomemError::Rejected(format!(
                            "record '{rec_id}' not found at horizon {t}"
                        ))
                    })?;
                    let content = world.records[rec_id]
                        .data
                        .get("content")
                        .cloned()
                        .unwrap_or(Value::Null);
                    desc.as_object_mut()
                        .unwrap()
                        .insert("content".into(), content);
                    desc
                }
                "history" => {
                    require(
                        (1..=100).contains(&limit),
                        "history limit must be between 1 and 100",
                    )?;
                    let slice = if after < world.history.len() {
                        &world.history[after..]
                    } else {
                        &[]
                    };
                    let mut items = Vec::new();
                    for e in slice {
                        if let Some(tf) = target {
                            let direct = e.data.get("task").and_then(Value::as_str) == Some(tf)
                                || e.data.get("source_task").and_then(Value::as_str) == Some(tf);
                            let in_plan = e
                                .data
                                .get("tasks")
                                .and_then(Value::as_array)
                                .is_some_and(|arr| {
                                    arr.iter()
                                        .any(|x| x.get("id").and_then(Value::as_str) == Some(tf))
                                });
                            if !direct && !in_plan {
                                continue;
                            }
                        }
                        let mut stripped_data = e.data.as_object().cloned().unwrap_or_default();
                        stripped_data.remove("content");
                        items.push(json!({
                            "seq": e.seq,
                            "id": e.id,
                            "actor": e.actor,
                            "op": e.op,
                            "time": e.time,
                            "data": stripped_data,
                        }));
                        if items.len() == limit {
                            break;
                        }
                    }
                    json!({ "events": items })
                }
                other => {
                    return Err(AxiomemError::Rejected(format!(
                        "unknown query kind '{other}'"
                    )));
                }
            };

            Ok(json!({
                "actor": self.actor,
                "head": events.len(),
                "at": t,
                "known": k,
                "data": data,
            }))
        })();
        let _ = self.conn.execute_batch("ROLLBACK;");
        res
    }
}

fn open_existing(path: &Path, read_only: bool) -> Result<Connection, AxiomemError> {
    let flags = if read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    let conn = Connection::open_with_flags(path, flags)?;
    conn.busy_timeout(Duration::from_secs(8))?;
    Ok(conn)
}

fn load_and_check_config(conn: &Connection) -> Result<ProjectConfig, AxiomemError> {
    let mut stmt = conn.prepare("SELECT config FROM project")?;
    let rows: Vec<String> = stmt
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    require(rows.len() == 1, "invalid project configuration table")?;
    let config: ProjectConfig = serde_json::from_str(&rows[0])?;
    validate_roster(&config.roster)?;
    let (expected_format, expected_fp) = if let Some(ref policies) = config.policies {
        validate_policies(policies, &config.roster)?;
        (2u32, extended_ontology().fingerprint())
    } else {
        (1u32, work_ontology().fingerprint())
    };
    require(
        config.format == expected_format && config.ontology == expected_fp,
        "ontology or storage format mismatch; refusing to replay incompatible store",
    )?;
    Ok(config)
}

fn replay_events(
    conn: &Connection,
    config: &ProjectConfig,
) -> Result<(Vec<Event>, String), AxiomemError> {
    let mut prev_hash = canonical_digest(config)?;
    let mut stmt = conn.prepare("SELECT seq, id, payload, hash FROM events ORDER BY seq ASC")?;
    let mut rows = stmt.query([])?;
    let mut events = Vec::new();
    let mut expected_seq = 1usize;

    while let Some(row) = rows.next()? {
        let seq_col: i64 = row.get(0)?;
        let id_col: String = row.get(1)?;
        let payload: String = row.get(2)?;
        let hash_col: String = row.get(3)?;
        let event: Event = serde_json::from_str(&payload)?;
        let expected_hash = canonical_digest(&json!([&prev_hash, &event]))?;
        require(
            event.seq == expected_seq
                && seq_col == expected_seq as i64
                && event.id == id_col
                && hash_col == expected_hash,
            "event sequence or SHA-256 hash chain mismatch; replay halted",
        )?;
        prev_hash = hash_col;
        events.push(event);
        expected_seq += 1;
    }

    Ok((events, prev_hash))
}
