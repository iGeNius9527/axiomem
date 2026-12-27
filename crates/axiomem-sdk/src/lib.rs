//! Ergonomic Rust Agent Memory SDK for Axiomem.
//!
//! Provides typed helpers grouped around the three core memory verbs —
//! **Insert**, **Update / Handoff**, and **Amend / Retract** — plus universal
//! JSON Schema tool definitions and dispatching for LLM agent loops.

pub mod tools;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use axiomem_core::{
    create_store, require, AxiomemError, CommandReceipt, IntegrityReport, Role, TaskPolicy,
    TeamStore, TraceReport,
};
use axiomem_ontology::sha256_hex_bytes;
use axiomem_retrieval::{EmbedderMode, RenderStyle, RetrievalConfig, TeamMemoryIndex};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub use axiomem_core::{
    AuditOptions, FactKind, FactSchema, InitConfig, VerificationReport, VerifyOptions,
};
pub use tools::{dispatch_tool_call, tool_definitions};

/// Optional task scope and replay/rendering settings for a single search.
#[derive(Debug, Default, Clone, Copy)]
pub struct SearchOptions<'a> {
    /// Include the compact decision for this task and search only its direct context.
    pub task: Option<&'a str>,
    pub at: Option<usize>,
    pub known: Option<usize>,
    /// Estimated tokens for rendered evidence, excluding the decision and JSON metadata.
    pub budget: Option<usize>,
    pub embedder: EmbedderMode,
    pub render_style: RenderStyle,
}

/// A JSON scalar in a declared observation. Floating point values are not
/// accepted. Use a field name with an explicit unit, such as `duration_ms`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FactValue {
    Integer(i64),
    Boolean(bool),
    Text(String),
}

pub type Measurements = BTreeMap<String, FactValue>;
pub type Claims = BTreeMap<String, Measurements>;

/// Exact sources the caller inspected. For optional adoptions, merge only
/// the basis and claims of findings actually consumed by this record.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct RecordSources<'a> {
    pub inputs: &'a BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adoptions: Option<&'a [&'a str]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub basis: Option<&'a BTreeMap<String, Vec<String>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claims: Option<&'a Claims>,
}

impl<'a> RecordSources<'a> {
    pub fn new(inputs: &'a BTreeMap<String, String>) -> Self {
        Self {
            inputs,
            adoptions: None,
            basis: None,
            claims: None,
        }
    }
}

/// A primary observation or an explicit correction by the original actor.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Attestation<'a> {
    pub task: &'a str,
    pub artifact: &'a str,
    pub sha256: &'a str,
    pub slot: &'a str,
    pub result: &'a str,
    pub evidence: &'a str,
    pub replaces: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub facts: Option<&'a Measurements>,
}

/// Factory handle pointing at a local Axiomem SQLite database file.
#[derive(Debug, Clone)]
pub struct AxiomemClient {
    db_path: PathBuf,
}

impl AxiomemClient {
    /// Creates a client targeting an existing or future database at `path`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            db_path: path.into(),
        }
    }

    /// Returns the path of the backing SQLite store.
    pub fn path(&self) -> &Path {
        &self.db_path
    }

    /// Initializes a new local Axiomem store.
    pub fn init(
        &self,
        title: &str,
        roster: BTreeMap<String, Role>,
        policies: Option<BTreeMap<String, TaskPolicy>>,
    ) -> Result<(), AxiomemError> {
        create_store(&self.db_path, title, roster, policies)?;
        Ok(())
    }

    /// Initializes an explicit team with optional policies and delegations.
    pub fn init_configured(&self, config: InitConfig) -> Result<(), AxiomemError> {
        axiomem_core::create_configured_store(&self.db_path, config)?;
        Ok(())
    }

    /// Opens an actor-bound [`AgentSession`].
    pub fn session(&self, actor: &str) -> Result<AgentSession, AxiomemError> {
        TeamStore::open(&self.db_path, actor).map(AgentSession::new)
    }

    /// Restrict this session to reads even when the actor has a write role.
    pub fn read_only_session(&self, actor: &str) -> Result<AgentSession, AxiomemError> {
        TeamStore::open_read_only(&self.db_path, actor).map(AgentSession::new)
    }

    /// Verifies immutability triggers, ontology fingerprint, and SHA-256 hash chain.
    pub fn verify(&self) -> Result<IntegrityReport, AxiomemError> {
        TeamStore::verify_integrity(&self.db_path)
    }

    /// Check a trusted prefix, event permissions or the bytes of a record.
    pub fn verify_with(
        &self,
        options: VerifyOptions<'_>,
    ) -> Result<VerificationReport, AxiomemError> {
        TeamStore::verify_with(&self.db_path, options)
    }

    /// Inspects the causal trace report read-only without requiring an actor identity.
    pub fn trace(
        &self,
        task_filter: Option<&str>,
        record_filter: Option<&str>,
        at: Option<usize>,
        known: Option<usize>,
    ) -> Result<TraceReport, AxiomemError> {
        TeamStore::inspect_trace(&self.db_path, task_filter, record_filter, at, known)
    }
}

/// Host-bound memory session for a single human or AI Agent identity.
pub struct AgentSession {
    store: TeamStore,
    search_index: RefCell<Option<CachedSearch>>,
}

// A single derived index belongs to exactly one verified projection. A weak
// identity prevents reusing it across commits (even with the same head),
// another time horizon or a change of task. Never cache query results.
struct CachedSearch {
    world: Weak<axiomem_core::World>,
    task: Option<String>,
    embedder: EmbedderMode,
    style: RenderStyle,
    index: TeamMemoryIndex,
}

impl AgentSession {
    fn new(store: TeamStore) -> Self {
        Self {
            store,
            search_index: RefCell::new(None),
        }
    }

    /// Returns the host-bound actor identifier.
    pub fn actor(&self) -> &str {
        self.store.actor()
    }

    /// Low-level write primitive accepting any valid Axiomem operation.
    pub fn write_raw(
        &mut self,
        event_id: &str,
        expected: usize,
        op: &str,
        data: Value,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.store.command(event_id, expected, op, data)
    }

    /// Dispatches a universal LLM tool call (`axiomem_query`, `axiomem_insert`, `axiomem_update`, `axiomem_amend`).
    pub fn dispatch_tool_call(
        &mut self,
        tool_name: &str,
        arguments: Value,
    ) -> Result<Value, AxiomemError> {
        tools::dispatch_tool_call(self, tool_name, arguments)
    }

    // ─── Queries ───────────────────────────────────────────────────────────

    pub fn query(
        &self,
        kind: &str,
        target: Option<&str>,
        at: Option<usize>,
        known: Option<usize>,
        after: usize,
        limit: usize,
    ) -> Result<Value, AxiomemError> {
        if kind == "search" {
            let q = target.ok_or_else(|| {
                AxiomemError::Rejected("missing search query in 'target' for kind='search'".into())
            })?;
            return self.search(q, None, at, known);
        }
        self.store.read(kind, target, at, known, after, limit)
    }

    /// Runs zero-LLM two-stage hierarchical memory retrieval (xMemory) over the
    /// projected world at `(at, known)` within the requested token budget (`1..=8000`),
    /// defaulting to [`EmbedderMode::TfIdf`] and [`RenderStyle::Compact`].
    pub fn search(
        &self,
        query: &str,
        budget: Option<usize>,
        at: Option<usize>,
        known: Option<usize>,
    ) -> Result<Value, AxiomemError> {
        self.search_with_options(
            query,
            budget,
            at,
            known,
            EmbedderMode::TfIdf,
            RenderStyle::Compact,
        )
    }

    /// Runs zero-LLM two-stage hierarchical memory retrieval (xMemory) with explicit
    /// embedder backend (`tfidf`, `dense`, `hybrid`) and rendering style (`compact`, `verbose`).
    pub fn search_with_options(
        &self,
        query: &str,
        budget: Option<usize>,
        at: Option<usize>,
        known: Option<usize>,
        embedder_mode: EmbedderMode,
        render_style: RenderStyle,
    ) -> Result<Value, AxiomemError> {
        self.search_context(
            query,
            SearchOptions {
                task: None,
                budget,
                at,
                known,
                embedder: embedder_mode,
                render_style,
            },
        )
    }

    /// Project once so a concurrent write cannot split the decision and its
    /// supporting material across two heads. A tiny budget or no matching text
    /// never suppresses the task's state, blockers or next action.
    pub fn search_context(
        &self,
        query: &str,
        options: SearchOptions<'_>,
    ) -> Result<Value, AxiomemError> {
        let SearchOptions {
            task,
            at,
            known,
            budget,
            embedder,
            render_style,
        } = options;
        require(!query.trim().is_empty(), "search query must not be empty")?;
        let effective_budget = budget.unwrap_or(250);
        require(
            (1..=8000).contains(&effective_budget),
            "search budget must be between 1 and 8000 tokens",
        )?;
        let (head, t, k, world) = self.store.shared_world(at, known)?;
        let snapshot = Arc::downgrade(&world);
        let mut slot = self.search_index.borrow_mut();
        if !slot.as_ref().is_some_and(|cached| {
            cached.world.ptr_eq(&snapshot)
                && cached.task.as_deref() == task
                && cached.embedder == embedder
                && cached.style == render_style
        }) {
            slot.take();
            let config = RetrievalConfig {
                render_style,
                ..RetrievalConfig::default()
            };
            let index = match task {
                Some(task) => TeamMemoryIndex::for_task(&world, task, config, embedder)?,
                None => TeamMemoryIndex::from_world_with_mode(&world, config, embedder),
            };
            *slot = Some(CachedSearch {
                world: snapshot,
                task: task.map(str::to_owned),
                embedder,
                style: render_style,
                index,
            });
        }
        let index = &slot.as_ref().expect("index built for this snapshot").index;
        let mut data = index
            .search(query, Some(effective_budget))
            .to_compact_json();
        if let Some(task) = task {
            data["resume"] = world.resume_brief(self.actor(), task)?;
        }
        Ok(json!({
            "actor": self.store.actor(),
            "head": head,
            "at": t,
            "known": k,
            "embedder": embedder.as_str(),
            "render_style": render_style.as_str(),
            "data": data,
        }))
    }

    /// Historical verification, including inactive events and their links.
    pub fn audit(
        &self,
        target: Option<&str>,
        options: AuditOptions<'_>,
    ) -> Result<Value, AxiomemError> {
        self.store.audit(target, options)
    }

    /// Get a current snapshot or catch up from a verified prefix cursor.
    pub fn sync(&self, cursor: Option<&str>, limit: usize) -> Result<Value, AxiomemError> {
        self.store.sync(cursor, limit)
    }

    pub fn contract(&self) -> Result<Value, AxiomemError> {
        self.query("contract", None, None, None, 0, 30)
    }

    pub fn board(&self) -> Result<Value, AxiomemError> {
        self.query("board", None, None, None, 0, 30)
    }

    pub fn resume(
        &self,
        task: &str,
        at: Option<usize>,
        known: Option<usize>,
    ) -> Result<Value, AxiomemError> {
        self.query("resume", Some(task), at, known, 0, 30)
    }

    /// Queries the compact causal handoff packet (`resume_brief`) with exact
    /// decision parity to [`Self::resume`].
    pub fn resume_brief(
        &self,
        task: &str,
        at: Option<usize>,
        known: Option<usize>,
    ) -> Result<Value, AxiomemError> {
        self.query("resume_brief", Some(task), at, known, 0, 30)
    }

    pub fn record(
        &self,
        record_id: &str,
        at: Option<usize>,
        known: Option<usize>,
    ) -> Result<Value, AxiomemError> {
        self.query("record", Some(record_id), at, known, 0, 30)
    }

    pub fn history(
        &self,
        task: Option<&str>,
        after: usize,
        limit: usize,
    ) -> Result<Value, AxiomemError> {
        self.query("history", task, None, None, after, limit)
    }

    pub fn trace(
        &self,
        task: Option<&str>,
        at: Option<usize>,
        known: Option<usize>,
    ) -> Result<Value, AxiomemError> {
        self.query("trace", task, at, known, 0, 30)
    }

    // ─── INSERT verbs ──────────────────────────────────────────────────────

    pub fn insert_plan(
        &mut self,
        event_id: &str,
        expected: usize,
        tasks: Value,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.store
            .command(event_id, expected, "plan", json!({ "tasks": tasks }))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_checkpoint(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        inputs: &BTreeMap<String, String>,
        progress: &str,
        next_step: &str,
        content: &str,
        adoptions: Option<&[&str]>,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.insert_checkpoint_with_sources(
            event_id,
            expected,
            task,
            RecordSources {
                adoptions: adoptions.filter(|list| !list.is_empty()),
                ..RecordSources::new(inputs)
            },
            progress,
            next_step,
            content,
        )
    }

    /// Create a checkpoint bound to the inspected versions, evidence and claims.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_checkpoint_with_sources(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        sources: RecordSources<'_>,
        progress: &str,
        next_step: &str,
        content: &str,
    ) -> Result<CommandReceipt, AxiomemError> {
        let mut payload = json!(sources);
        payload["task"] = json!(task);
        payload["progress"] = json!(progress);
        payload["next_step"] = json!(next_step);
        payload["content"] = json!(content);
        self.store
            .command(event_id, expected, "checkpoint", payload)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_artifact(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        inputs: &BTreeMap<String, String>,
        summary: &str,
        content: &str,
        adoptions: Option<&[&str]>,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.insert_artifact_with_sources(
            event_id,
            expected,
            task,
            RecordSources {
                adoptions: adoptions.filter(|list| !list.is_empty()),
                ..RecordSources::new(inputs)
            },
            summary,
            content,
        )
    }

    /// Submit an artifact bound to the inspected versions, evidence and claims.
    pub fn insert_artifact_with_sources(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        sources: RecordSources<'_>,
        summary: &str,
        content: &str,
    ) -> Result<CommandReceipt, AxiomemError> {
        let mut payload = json!(sources);
        payload["task"] = json!(task);
        payload["summary"] = json!(summary);
        payload["content"] = json!(content);
        self.store.command(event_id, expected, "submit", payload)
    }

    /// Write primary evidence, optionally with structured facts. To amend
    /// evidence, set `replaces` to your active observation on that slot.
    pub fn attest(
        &mut self,
        event_id: &str,
        expected: usize,
        observation: Attestation<'_>,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.store
            .command(event_id, expected, "attest", json!(observation))
    }

    /// Insert primary evidence using a digest from [Self::digest_content].
    #[allow(clippy::too_many_arguments)]
    pub fn insert_evidence(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        artifact: &str,
        content_sha256: &str,
        slot: &str,
        result: &str,
        evidence: &str,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.attest(
            event_id,
            expected,
            Attestation {
                task,
                artifact,
                sha256: content_sha256,
                slot,
                result,
                evidence,
                replaces: None,
                facts: None,
            },
        )
    }

    /// Convenience helper computing the SHA-256 Maker's Mark directly from content text.
    pub fn digest_content(content: &str) -> String {
        sha256_hex_bytes(content.as_bytes())
    }

    pub fn insert_citation(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        source: &str,
        note: &str,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.store.command(
            event_id,
            expected,
            "cite",
            json!({ "task": task, "source": source, "note": note }),
        )
    }

    pub fn insert_review(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        artifact: &str,
        verdict: &str,
        reason: &str,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.store.command(
            event_id,
            expected,
            "review",
            json!({
                "task": task,
                "artifact": artifact,
                "verdict": verdict,
                "reason": reason,
            }),
        )
    }

    // ─── UPDATE / HANDOFF verbs ────────────────────────────────────────────

    pub fn assign_task(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        to: &str,
        reason: &str,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.store.command(
            event_id,
            expected,
            "assign",
            json!({ "task": task, "to": to, "reason": reason }),
        )
    }

    pub fn takeover_task(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        to: &str,
        reason: &str,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.store.command(
            event_id,
            expected,
            "takeover",
            json!({ "task": task, "to": to, "reason": reason }),
        )
    }

    pub fn offer_handoff(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        to: &str,
        checkpoint: &str,
        reason: &str,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.store.command(
            event_id,
            expected,
            "offer",
            json!({
                "task": task,
                "to": to,
                "checkpoint": checkpoint,
                "reason": reason,
            }),
        )
    }

    pub fn accept_handoff(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        offer: &str,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.store.command(
            event_id,
            expected,
            "accept",
            json!({ "task": task, "offer": offer }),
        )
    }

    pub fn cancel_handoff(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        offer: &str,
        reason: &str,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.store.command(
            event_id,
            expected,
            "cancel",
            json!({ "task": task, "offer": offer, "reason": reason }),
        )
    }

    pub fn adopt_finding(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        source_task: &str,
        finding: &str,
        purpose: &str,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.store.command(
            event_id,
            expected,
            "adopt",
            json!({
                "task": task,
                "source_task": source_task,
                "finding": finding,
                "purpose": purpose,
            }),
        )
    }

    // ─── AMEND / RETRACT verbs ─────────────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    pub fn amend_evidence(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        artifact: &str,
        content_sha256: &str,
        slot: &str,
        result: &str,
        evidence: &str,
        replaces: &str,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.attest(
            event_id,
            expected,
            Attestation {
                task,
                artifact,
                sha256: content_sha256,
                slot,
                result,
                evidence,
                replaces: Some(replaces),
                facts: None,
            },
        )
    }

    pub fn withdraw_review(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        review: &str,
        reason: &str,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.store.command(
            event_id,
            expected,
            "withdraw",
            json!({ "task": task, "review": review, "reason": reason }),
        )
    }

    pub fn revoke_evidence(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        evidence: &str,
        reason: &str,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.store.command(
            event_id,
            expected,
            "revoke",
            json!({ "task": task, "evidence": evidence, "reason": reason }),
        )
    }

    pub fn retire_source(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        root: &str,
        reason: &str,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.store.command(
            event_id,
            expected,
            "retire",
            json!({ "task": task, "root": root, "reason": reason }),
        )
    }

    pub fn reopen_task(
        &mut self,
        event_id: &str,
        expected: usize,
        task: &str,
        reason: &str,
    ) -> Result<CommandReceipt, AxiomemError> {
        self.store.command(
            event_id,
            expected,
            "reopen",
            json!({ "task": task, "reason": reason }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiomem_core::TraceFormat;
    use tempfile::TempDir;

    #[test]
    fn sdk_end_to_end_insert_handoff_amend_and_tool_dispatch() {
        let dir = TempDir::new().unwrap();
        let db = dir.path().join("sdk.sqlite");
        let client = AxiomemClient::new(&db);

        let roster = BTreeMap::from([
            ("lead".into(), Role::Lead),
            ("agent_a".into(), Role::Worker),
            ("agent_b".into(), Role::Worker),
            ("reviewer".into(), Role::Reviewer),
        ]);
        client.init("SDK Handoff Demo", roster, None).unwrap();

        let mut lead = client.session("lead").unwrap();
        let r = lead
            .insert_plan(
                "p1",
                0,
                json!([{"id": "task1", "goal": "Draft spec", "criteria": "Reviewed", "requires": []}]),
            )
            .unwrap();
        assert_eq!(r.head, 1);

        // Dispatch update via LLM tool call
        let res = lead
            .dispatch_tool_call(
                "axiomem_update",
                json!({
                    "event_id": "a1",
                    "expected": 1,
                    "operation": "assign",
                    "data": {"task": "task1", "to": "agent_a", "reason": "start"}
                }),
            )
            .unwrap();
        assert_eq!(res["head"], 2);

        // Category guardrail: cannot run 'reopen' via axiomem_insert
        assert!(lead
            .dispatch_tool_call(
                "axiomem_insert",
                json!({
                    "event_id": "bad",
                    "expected": 2,
                    "operation": "reopen",
                    "data": {"task": "task1", "reason": "wrong verb"}
                })
            )
            .is_err());

        let mut a = client.session("agent_a").unwrap();
        a.insert_checkpoint(
            "cp1",
            2,
            "task1",
            &BTreeMap::new(),
            "Half done",
            "Finish",
            "draft",
            None,
        )
        .unwrap();
        a.offer_handoff("off1", 3, "task1", "agent_b", "cp1", "handoff to model B")
            .unwrap();

        let mut b = client.session("agent_b").unwrap();
        b.accept_handoff("acc1", 4, "task1", "off1").unwrap();
        b.insert_artifact(
            "art1",
            5,
            "task1",
            &BTreeMap::new(),
            "Final spec",
            "spec v1",
            None,
        )
        .unwrap();

        let mut rev = client.session("reviewer").unwrap();
        rev.insert_review("rev1", 6, "task1", "art1", "approve", "looks solid")
            .unwrap();
        rev.withdraw_review("wd1", 7, "task1", "rev1", "need extra check")
            .unwrap();

        assert_eq!(tool_definitions().len(), 4);
        let full = b.resume("task1", None, None).unwrap();
        let brief = b.resume_brief("task1", None, None).unwrap();
        assert_eq!(full["data"]["state"], brief["data"]["state"]);
        assert_eq!(full["data"]["next_action"], brief["data"]["next_action"]);
        assert!(brief["data"]["causal_ids"]
            .as_array()
            .is_some_and(|a| !a.is_empty()));
        assert!(
            serde_json::to_string(&brief).unwrap().len()
                < serde_json::to_string_pretty(&full).unwrap().len()
        );
        let via_tool = b
            .dispatch_tool_call(
                "axiomem_query",
                json!({"kind": "resume", "target": "task1", "brief": true}),
            )
            .unwrap();
        assert_eq!(via_tool["data"], brief["data"]);

        // Two-stage hierarchical search (xMemory) excludes superseded/withdrawn records.
        let search_res = b.search("Final spec task1", Some(250), None, None).unwrap();
        assert_eq!(search_res["actor"], "agent_b");
        assert_eq!(search_res["head"], 8);
        assert_eq!(search_res["at"], 8);
        assert_eq!(search_res["known"], 8);
        let search_data = &search_res["data"];
        assert!(search_data["estimated_tokens"].as_u64().unwrap() <= 250);
        let comp_ids: Vec<&str> = search_data["components"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["id"].as_str())
            .collect();
        assert!(
            comp_ids.contains(&"art1"),
            "expected active artifact art1 in {comp_ids:?}"
        );
        assert!(
            !comp_ids.contains(&"cp1"),
            "superseded checkpoint cp1 must not appear in active components: {comp_ids:?}"
        );
        assert!(
            !comp_ids.contains(&"rev1"),
            "withdrawn review rev1 must not appear in active components: {comp_ids:?}"
        );
        assert!(search_data["superseded_excluded_count"].as_u64().unwrap() >= 1);

        let search_via_tool = b
            .dispatch_tool_call(
                "axiomem_query",
                json!({"kind": "search", "target": "Final spec task1", "budget": 250}),
            )
            .unwrap();
        assert_eq!(search_via_tool["data"], search_res["data"]);

        // Bi-temporal historical search sees cp1 when it was the active focus at seq 3.
        let hist_search = b
            .search("Half done task1", Some(250), Some(3), Some(3))
            .unwrap();
        assert_eq!(hist_search["at"], 3);
        assert_eq!(hist_search["known"], 3);
        let hist_ids: Vec<&str> = hist_search["data"]["components"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["id"].as_str())
            .collect();
        assert!(
            hist_ids.contains(&"cp1"),
            "expected cp1 active at seq 3 in {hist_ids:?}"
        );

        // Budget, embedder, and missing-target validation.
        assert!(b.search("task1", Some(0), None, None).is_err());
        assert!(b.search("task1", Some(8001), None, None).is_err());
        assert!(b
            .dispatch_tool_call("axiomem_query", json!({"kind": "search"}))
            .is_err());
        assert!(b
            .dispatch_tool_call(
                "axiomem_query",
                json!({"kind": "search", "target": "task1", "embedder": "bogus"})
            )
            .is_err());
        assert!(b
            .dispatch_tool_call(
                "axiomem_query",
                json!({"kind": "search", "target": "task1", "verbose_context": "yes"})
            )
            .is_err());

        // Embedder modes (`tfidf`, `dense`, `hybrid`) and compact vs verbose rendering.
        assert_eq!(search_res["embedder"], "tfidf");
        assert_eq!(search_res["render_style"], "compact");
        for (mode_str, mode_enum) in [
            ("tfidf", EmbedderMode::TfIdf),
            ("dense", EmbedderMode::Dense),
            ("hybrid", EmbedderMode::Hybrid),
        ] {
            let direct = b
                .search_with_options(
                    "Final spec task1",
                    Some(250),
                    None,
                    None,
                    mode_enum,
                    RenderStyle::Compact,
                )
                .unwrap();
            assert_eq!(direct["embedder"], mode_str);
            assert_eq!(direct["render_style"], "compact");
            let via_mcp = b
                .dispatch_tool_call(
                    "axiomem_query",
                    json!({
                        "kind": "search",
                        "target": "Final spec task1",
                        "budget": 250,
                        "embedder": mode_str,
                        "verbose_context": false,
                    }),
                )
                .unwrap();
            assert_eq!(via_mcp["embedder"], mode_str);
            assert_eq!(via_mcp["render_style"], "compact");
            assert_eq!(via_mcp["data"], direct["data"]);
            let ids: Vec<&str> = direct["data"]["components"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|c| c["id"].as_str())
                .collect();
            assert!(
                ids.contains(&"art1"),
                "expected art1 in {mode_str} mode: {ids:?}"
            );
            assert!(
                !ids.contains(&"cp1"),
                "cp1 must stay excluded in {mode_str} mode: {ids:?}"
            );
        }

        let verbose_res = b
            .dispatch_tool_call(
                "axiomem_query",
                json!({
                    "kind": "search",
                    "target": "Final spec task1",
                    "budget": 400,
                    "embedder": "hybrid",
                    "verbose_context": true,
                }),
            )
            .unwrap();
        let compact_hybrid = b
            .search_with_options(
                "Final spec task1",
                Some(400),
                None,
                None,
                EmbedderMode::Hybrid,
                RenderStyle::Compact,
            )
            .unwrap();
        assert_eq!(verbose_res["embedder"], "hybrid");
        assert_eq!(verbose_res["render_style"], "verbose");
        assert!(
            verbose_res["data"]["estimated_tokens"].as_u64().unwrap()
                > compact_hybrid["data"]["estimated_tokens"].as_u64().unwrap(),
            "expected verbose rendering to use more tokens than compact rendering"
        );

        let trace = client.trace(None, None, None, None).unwrap();
        assert_eq!(trace.header.head, 8);
        assert!(trace.render_pretty(TraceFormat::Full).contains("off1"));
        assert!(client.verify().unwrap().valid);
    }
}
