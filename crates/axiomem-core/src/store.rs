use std::cell::{Ref, RefCell};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axiomem_ontology::{canonical_digest, canonical_json};
use chrono::Utc;
use rusqlite::{params, Connection, OpenFlags, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::assurance::validate_policies;
use crate::error::{require, AxiomemError};
use crate::schema::{
    check_id, check_text, classify_operation, required_fields, validate_roster, CommandReceipt,
    Event, ProjectConfig, Role, TaskPolicy, TITLE_LIMIT,
};
use crate::team::validate_delegations;
use crate::trace::{build_trace, TraceReport};
use crate::verify::{VerificationReport, VerifyOptions};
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
#[serde(deny_unknown_fields)]
pub struct InitConfig {
    pub title: String,
    pub roster: BTreeMap<String, Role>,
    #[serde(default)]
    pub policies: Option<BTreeMap<String, TaskPolicy>>,
    #[serde(default, deserialize_with = "present")]
    pub delegations: Option<BTreeMap<String, String>>,
    #[serde(default, deserialize_with = "present")]
    pub fact_schema: Option<crate::FactSchema>,
}

// A supplied control cannot silently downgrade to an absent one via JSON null.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn validate_project(config: &ProjectConfig) -> Result<u32, AxiomemError> {
    check_text(&config.title, TITLE_LIMIT)?;
    validate_roster(&config.roster)?;
    if let Some(policies) = &config.policies {
        validate_policies(policies, &config.roster)?;
    }
    if let Some(schema) = &config.fact_schema {
        crate::observations::validate_schema(config, schema)?;
    }
    if let Some(delegations) = &config.delegations {
        validate_delegations(delegations, config)?;
        Ok(3)
    } else if config.policies.is_some() {
        Ok(2)
    } else {
        Ok(1)
    }
}

fn immutable_trigger(table: &str, op: &str) -> String {
    format!(
        "CREATE TRIGGER immutable_{table}_{op} BEFORE {op} ON {table} \
         BEGIN SELECT RAISE(ABORT, 'append only'); END"
    )
}

/// Creates a brand-new append-only SQLite memory store at `path`.
pub fn create_store(
    path: impl AsRef<Path>,
    title: &str,
    roster: BTreeMap<String, Role>,
    policies: Option<BTreeMap<String, TaskPolicy>>,
) -> Result<ProjectConfig, AxiomemError> {
    create_configured_store(
        path,
        InitConfig {
            title: title.to_string(),
            roster,
            policies,
            delegations: None,
            fact_schema: None,
        },
    )
}

/// Create a store with optional explicit agent-to-human delegations. Enabling
/// them selects a new ontology and format that older binaries must refuse.
pub fn create_configured_store(
    path: impl AsRef<Path>,
    init: InitConfig,
) -> Result<ProjectConfig, AxiomemError> {
    let mut config = ProjectConfig {
        title: init.title,
        roster: init.roster,
        policies: init.policies,
        delegations: init.delegations,
        fact_schema: init.fact_schema,
        format: 0,
        ontology: String::new(),
    };
    config.format = validate_project(&config)?;
    config.ontology = config.rules().fingerprint().to_string();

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
                let sql = immutable_trigger(table, op);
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
    // Only this connection can populate this cache. External commits change
    // data_version. Writes on this connection clear it explicitly.
    cache: RefCell<Option<(i64, VerifiedLog)>>,
}

impl TeamStore {
    /// Opens an existing store bound to `actor`.
    pub fn open(path: impl AsRef<Path>, actor: &str) -> Result<Self, AxiomemError> {
        Self::open_session(path.as_ref(), actor, false)
    }

    /// Bind an actor with only read access, including at the SQLite layer.
    pub fn open_read_only(path: impl AsRef<Path>, actor: &str) -> Result<Self, AxiomemError> {
        Self::open_session(path.as_ref(), actor, true)
    }

    fn open_session(path: &Path, actor: &str, read_only: bool) -> Result<Self, AxiomemError> {
        check_id(actor)?;
        let conn = open_existing(path, read_only)?;
        let config = load_and_check_config(&conn)?;
        require(
            config.roster.contains_key(actor),
            format!("unauthorized team member '{actor}'"),
        )?;
        Ok(Self {
            conn,
            config,
            actor: actor.to_string(),
            cache: RefCell::new(None),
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

    /// The host can narrow a role to observation-only on this connection.
    pub fn is_read_only(&self) -> Result<bool, AxiomemError> {
        Ok(self.conn.is_readonly(rusqlite::DatabaseName::Main)?)
    }

    /// Verifies immutability triggers, config fingerprint, sequence contiguity,
    /// and the entire SHA-256 hash chain without modifying the database.
    pub fn verify_integrity(path: impl AsRef<Path>) -> Result<IntegrityReport, AxiomemError> {
        Ok(Self::verify_with(path, VerifyOptions::default())?.integrity)
    }

    /// Verify an optional external prefix, replay permissions and compare a
    /// historical artifact in the same read-only SQLite snapshot.
    pub fn verify_with(
        path: impl AsRef<Path>,
        options: VerifyOptions<'_>,
    ) -> Result<VerificationReport, AxiomemError> {
        let mut conn = open_existing(path.as_ref(), true)?;
        let tx = conn.transaction()?;
        let config = load_and_check_config(&tx)?;
        let log = replay_events(&tx, &config)?;
        // Finish the read before doing any potentially expensive inference.
        tx.rollback()?;
        log.verify(&config, options)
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
            let log = replay_events(&conn, &config)?;
            let (t, k) = log.horizons(at, known)?;
            build_trace(
                &config,
                &log.events,
                log.head_hash().to_owned(),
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
        require(!self.is_read_only()?, "read-only session")?;
        check_id(event_id)?;
        require(
            required_fields(op).is_some() && data.is_object(),
            "unknown operation or non-object payload",
        )?;
        let normalized_data: Value = serde_json::from_str(&canonical_json(&data)?)?;

        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let log = replay_events(&tx, &self.config)?;
        let events = &log.events;
        for existing in events {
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

        let world = World::from_project(&self.config, events, &[])?;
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
        let next_hash = canonical_digest(&json!([log.head_hash(), &event]))?;

        tx.execute(
            "INSERT INTO events(seq, id, payload, hash) VALUES(?1, ?2, ?3, ?4)",
            params![seq as i64, event.id, payload_json, next_hash],
        )?;

        tx.commit()?;
        self.cache.get_mut().take();
        Ok(CommandReceipt {
            id: event.id,
            seq,
            head: seq,
            duplicate: false,
            category: classify_operation(&event.op, &event.data),
        })
    }

    /// Pin a SQLite read snapshot before consulting the connection's change
    /// counter. Don't hold a WAL snapshot during inference or tool I/O.
    pub(crate) fn verified_log(&self) -> Result<Ref<'_, VerifiedLog>, AxiomemError> {
        let tx = self.conn.unchecked_transaction()?;
        tx.query_row("SELECT 1 FROM project LIMIT 1", [], |_| Ok(()))?;
        let version: i64 = tx.query_row("PRAGMA main.data_version", [], |r| r.get(0))?;
        let mut cache = self.cache.borrow_mut();
        if cache.as_ref().map(|(v, _)| *v) != Some(version) {
            cache.take();
            let log = replay_events(&tx, &self.config)?;
            *cache = Some((version, log));
        }
        drop(cache);
        tx.rollback()?;
        Ok(Ref::map(self.cache.borrow(), |c| &c.as_ref().unwrap().1))
    }

    /// Projects a caller-owned world at a validated logical horizon.
    pub fn project_world(
        &self,
        at: Option<usize>,
        known: Option<usize>,
    ) -> Result<(usize, usize, usize, World), AxiomemError> {
        let log = self.verified_log()?;
        let (t, k) = log.horizons(at, known)?;
        Ok((log.events.len(), t, k, log.build(&self.config, t, k)?))
    }

    /// Shares an immutable projection across reads in a long-lived session.
    pub fn shared_world(
        &self,
        at: Option<usize>,
        known: Option<usize>,
    ) -> Result<(usize, usize, usize, Arc<World>), AxiomemError> {
        let log = self.verified_log()?;
        let (t, k) = log.horizons(at, known)?;
        Ok((log.events.len(), t, k, log.project(&self.config, t, k)?))
    }

    /// Reads a projected view, historical audit, or incremental team update.
    pub fn read(
        &self,
        kind: &str,
        target: Option<&str>,
        at: Option<usize>,
        known: Option<usize>,
        after: usize,
        limit: usize,
    ) -> Result<Value, AxiomemError> {
        if kind == "sync" {
            require(
                at.is_none() && known.is_none() && after == 0,
                "sync uses a cursor, not at, known or after",
            )?;
            return self.sync(target, limit);
        }
        if kind == "audit" {
            return self.audit(
                target,
                crate::AuditOptions {
                    at,
                    known,
                    after,
                    limit,
                    ..Default::default()
                },
            );
        }
        let log = self.verified_log()?;
        let (t, k) = log.horizons(at, known)?;
        let events = &log.events;
        if kind == "trace" {
            let report = build_trace(
                &self.config,
                events,
                log.head_hash().to_owned(),
                t,
                k,
                target,
                None,
            )?;
            return Ok(json!({
                "actor": self.actor, "head": events.len(), "at": t, "known": k, "data": report,
            }));
        }
        let world = log.project(&self.config, t, k)?;
        let data = match kind {
            "contract" => {
                let mut contract = world.contract(&self.actor);
                if self.is_read_only()? {
                    contract["read_only"] = json!(true);
                    contract["allowed"] = json!({});
                }
                contract
            }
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
                    AxiomemError::Rejected(format!("record '{rec_id}' not found at horizon {t}. Only checkpoints and submissions are records. Use audit target 'id:{rec_id}' for an evidence event or vote."))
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
                    if target.is_some_and(|tf| !crate::audit::tasks_of(e).contains(&tf)) {
                        continue;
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
    let config: ProjectConfig = serde_json::from_value(crate::parse_unique_json(&rows[0])?)?;
    let expected_format = validate_project(&config)?;
    require(
        config.format == expected_format && config.ontology == config.rules().fingerprint(),
        "ontology or storage format mismatch; refusing to replay incompatible store",
    )?;
    Ok(config)
}

/// Index zero holds the project digest, including roles and policies. Each
/// following position is the verified chain digest at that event sequence.
pub(crate) struct VerifiedLog {
    pub events: Vec<Event>,
    pub hashes: Vec<String>,
    view: RefCell<Option<(usize, usize, Arc<World>)>>,
}

impl VerifiedLog {
    pub(crate) fn head_hash(&self) -> &str {
        &self.hashes[self.events.len()]
    }

    pub fn horizons(
        &self,
        at: Option<usize>,
        known: Option<usize>,
    ) -> Result<(usize, usize), AxiomemError> {
        let head = self.events.len();
        let k = known.unwrap_or(head);
        let t = at.unwrap_or(k);
        require(
            t <= k && k <= head,
            format!("require 0 <= at ({t}) <= known ({k}) <= head ({head})"),
        )?;
        Ok((t, k))
    }

    fn build(&self, config: &ProjectConfig, t: usize, k: usize) -> Result<World, AxiomemError> {
        World::from_project(config, &self.events[..t], &self.events[t..k])
    }

    pub fn project(
        &self,
        config: &ProjectConfig,
        t: usize,
        k: usize,
    ) -> Result<Arc<World>, AxiomemError> {
        let mut cached = self.view.borrow_mut();
        if let Some((at, known, world)) = &*cached {
            if (*at, *known) == (t, k) {
                return Ok(Arc::clone(world));
            }
        }
        let world = Arc::new(self.build(config, t, k)?);
        *cached = Some((t, k, Arc::clone(&world)));
        Ok(world)
    }
}

fn replay_events(conn: &Connection, config: &ProjectConfig) -> Result<VerifiedLog, AxiomemError> {
    require(
        &load_and_check_config(conn)? == config,
        "project configuration changed since this session opened",
    )?;
    let mut stmt = conn.prepare(
        "SELECT sql FROM sqlite_master WHERE type='trigger' AND name LIKE 'immutable_%'",
    )?;
    let triggers: Vec<String> = stmt
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    require(
        triggers.len() == 4
            && ["events", "project"].iter().all(|table| {
                ["UPDATE", "DELETE"]
                    .iter()
                    .all(|op| triggers.contains(&immutable_trigger(table, op)))
            }),
        "missing or modified append-only immutability trigger",
    )?;
    let mut hashes = vec![canonical_digest(config)?];
    let mut stmt = conn.prepare("SELECT seq, id, payload, hash FROM events ORDER BY seq ASC")?;
    let mut rows = stmt.query([])?;
    let mut events = Vec::new();
    let mut expected_seq = 1usize;

    while let Some(row) = rows.next()? {
        let seq_col: i64 = row.get(0)?;
        let id_col: String = row.get(1)?;
        let payload: String = row.get(2)?;
        let hash_col: String = row.get(3)?;
        let event: Event = serde_json::from_value(crate::parse_unique_json(&payload)?)?;
        let expected_hash = canonical_digest(&json!([&hashes[events.len()], &event]))?;
        require(
            event.seq == expected_seq
                && seq_col == expected_seq as i64
                && event.id == id_col
                && hash_col == expected_hash,
            "event sequence or SHA-256 hash chain mismatch; replay halted",
        )?;
        hashes.push(hash_col);
        events.push(event);
        expected_seq += 1;
    }

    Ok(VerifiedLog {
        events,
        hashes,
        view: RefCell::new(None),
    })
}
