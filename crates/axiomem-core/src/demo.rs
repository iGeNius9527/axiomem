//! Reproducible synthetic collaboration scenarios for demos and verification.

use std::collections::BTreeMap;
use std::path::Path;

use axiomem_ontology::sha256_hex_bytes;
use serde_json::{json, Value};

use crate::error::{require, AxiomemError};
use crate::schema::{PolicyKind, Role, SlotConfig, TaskPolicy};
use crate::store::{create_store, TeamStore};

/// One scripted command in a synthetic scenario trace.
#[derive(Debug, Clone)]
pub struct ScriptEvent {
    pub id: String,
    pub actor: String,
    pub op: String,
    pub data: Value,
}

/// Complete self-contained synthetic scenario.
#[derive(Debug, Clone)]
pub struct Scenario {
    pub title: String,
    pub roster: BTreeMap<String, Role>,
    pub policies: Option<BTreeMap<String, TaskPolicy>>,
    pub events: Vec<ScriptEvent>,
}

impl Scenario {
    /// Returns the 1-based sequence index for an event ID.
    pub fn index_of(&self, event_id: &str) -> usize {
        self.events
            .iter()
            .position(|e| e.id == event_id)
            .map(|i| i + 1)
            .expect("scenario event ID must exist")
    }

    /// Creates a store at `path` and applies events up to optional `stop_event_id`.
    pub fn apply(
        &self,
        path: impl AsRef<Path>,
        stop_count: Option<usize>,
    ) -> Result<usize, AxiomemError> {
        let limit = stop_count.unwrap_or(self.events.len());
        require(
            limit <= self.events.len(),
            format!(
                "stop count {limit} exceeds scenario length {}",
                self.events.len()
            ),
        )?;
        create_store(
            path.as_ref(),
            &self.title,
            self.roster.clone(),
            self.policies.clone(),
        )?;
        for (i, ev) in self.events[..limit].iter().enumerate() {
            let mut store = TeamStore::open(path.as_ref(), &ev.actor)?;
            let receipt = store.command(&ev.id, i, &ev.op, ev.data.clone())?;
            require(
                receipt.seq == i + 1 && !receipt.duplicate,
                format!("unexpected receipt applying event '{}'", ev.id),
            )?;
        }
        Ok(limit)
    }
}

fn ev(id: &str, actor: &str, op: &str, data: Value) -> ScriptEvent {
    ScriptEvent {
        id: id.into(),
        actor: actor.into(),
        op: op.into(),
        data,
    }
}

fn sha(s: &str) -> String {
    sha256_hex_bytes(s.as_bytes())
}

/// Builds the 24-event synthetic playtest workflow scenario (handoff, conflict, withdrawal, version replacement).
pub fn workflow_scenario() -> Scenario {
    let roster = BTreeMap::from([
        ("lin".into(), Role::Lead),
        ("yan".into(), Role::Worker),
        ("yu".into(), Role::Worker),
        ("fei".into(), Role::Worker),
        ("mo".into(), Role::Reviewer),
        ("he".into(), Role::Reviewer),
    ]);
    let tasks = json!([
        {"id": "source", "goal": "Verify playtest sample", "criteria": "One row per unique player with replay flag.", "requires": []},
        {"id": "metric", "goal": "Compute replay rate", "criteria": "Report numerator, denominator, and percentage using current verified sample.", "requires": ["source"]},
        {"id": "notes", "goal": "Summarize interview feedback", "criteria": "Separate quotes from inference.", "requires": []},
        {"id": "brief", "goal": "Draft next-round playtest brief", "criteria": "Cite exact metric version, interview limits, and one testable question.", "requires": ["metric", "notes"]}
    ]);
    let events = vec![
        ev("plan1", "lin", "plan", json!({"tasks": tasks})),
        ev(
            "own-source",
            "lin",
            "assign",
            json!({"task": "source", "to": "yan", "reason": "initial assignment"}),
        ),
        ev(
            "own-metric",
            "lin",
            "assign",
            json!({"task": "metric", "to": "yan", "reason": "initial assignment"}),
        ),
        ev(
            "own-notes",
            "lin",
            "assign",
            json!({"task": "notes", "to": "fei", "reason": "initial assignment"}),
        ),
        ev(
            "own-brief",
            "lin",
            "assign",
            json!({"task": "brief", "to": "fei", "reason": "initial assignment"}),
        ),
        ev(
            "log1",
            "yan",
            "submit",
            json!({"task": "source", "inputs": {}, "summary": "Initial 5 session rows", "content": "session,replay\nS1,1\nS2,1\nS3,1\nS4,0\nS5,0"}),
        ),
        ev(
            "check1",
            "mo",
            "review",
            json!({"task": "source", "artifact": "log1", "verdict": "approve", "reason": "Row count matches raw export."}),
        ),
        ev(
            "interview",
            "fei",
            "submit",
            json!({"task": "notes", "inputs": {}, "summary": "One anonymous quote", "content": "Participant noted wanting to retry another route. Qualitative clue only."}),
        ),
        ev(
            "check2",
            "mo",
            "review",
            json!({"task": "notes", "artifact": "interview", "verdict": "approve", "reason": "Scope and limitations are properly stated."}),
        ),
        ev(
            "save1",
            "yan",
            "checkpoint",
            json!({"task": "metric", "inputs": {"source": "log1"}, "progress": "Counted 3 replay flags.", "next_step": "Compute ratio from log1 and record unit clearly.", "content": "Replays: S1, S2, S3. Denominator pending check."}),
        ),
        ev(
            "handoff1",
            "yan",
            "offer",
            json!({"task": "metric", "to": "yu", "checkpoint": "save1", "reason": "Shift change; continue from saved checkpoint."}),
        ),
        ev(
            "accept1",
            "yu",
            "accept",
            json!({"task": "metric", "offer": "handoff1"}),
        ),
        ev(
            "rate1",
            "yu",
            "submit",
            json!({"task": "metric", "inputs": {"source": "log1"}, "summary": "60% across 5 sessions", "content": "3 / 5 = 60% (session-level)"}),
        ),
        ev(
            "check3",
            "mo",
            "review",
            json!({"task": "metric", "artifact": "rate1", "verdict": "approve", "reason": "Arithmetic verified under session definition."}),
        ),
        ev(
            "report1",
            "fei",
            "submit",
            json!({"task": "brief", "inputs": {"metric": "rate1", "notes": "interview"}, "summary": "Initial playtest brief", "content": "3 of 5 sessions replayed. Single quote is non-generalizable."}),
        ),
        ev(
            "check4",
            "mo",
            "review",
            json!({"task": "brief", "artifact": "report1", "verdict": "approve", "reason": "Inputs and caveats trace cleanly."}),
        ),
        ev(
            "challenge",
            "he",
            "review",
            json!({"task": "source", "artifact": "log1", "verdict": "reject", "reason": "S2 and S3 belong to the same player; deduplicate first."}),
        ),
        ev(
            "withdraw1",
            "mo",
            "withdraw",
            json!({"task": "source", "review": "check1", "reason": "Withdrawing session-level approval pending deduplication."}),
        ),
        ev(
            "log2",
            "yan",
            "submit",
            json!({"task": "source", "inputs": {}, "summary": "Deduplicated 4 unique players", "content": "player,replay\nP1,1\nP2,1\nP3,0\nP4,0"}),
        ),
        ev(
            "verify2",
            "he",
            "review",
            json!({"task": "source", "artifact": "log2", "verdict": "approve", "reason": "Verified 4 unique players, 2 replayed."}),
        ),
        ev(
            "rate2",
            "yu",
            "submit",
            json!({"task": "metric", "inputs": {"source": "log2"}, "summary": "50% across 4 unique players", "content": "P1 and P2 replayed: 2 / 4 = 50%."}),
        ),
        ev(
            "verify3",
            "mo",
            "review",
            json!({"task": "metric", "artifact": "rate2", "verdict": "approve", "reason": "Recalculation matches log2."}),
        ),
        ev(
            "report2",
            "fei",
            "submit",
            json!({"task": "brief", "inputs": {"metric": "rate2", "notes": "interview"}, "summary": "Updated brief post-deduplication", "content": "2 of 4 unique players replayed. Next round randomizes routes."}),
        ),
        ev(
            "verify4",
            "mo",
            "review",
            json!({"task": "brief", "artifact": "report2", "verdict": "approve", "reason": "Bound to deduplicated metric and original quote."}),
        ),
    ];

    Scenario {
        title: "Playtest Retrospective (Synthetic Workflow)".into(),
        roster,
        policies: None,
        events,
    }
}

/// Builds the 28-event synthetic engineering release assurance scenario (`build -> ship`).
pub fn release_scenario() -> Scenario {
    let roster = BTreeMap::from([
        ("lead".into(), Role::Lead),
        ("author".into(), Role::Worker),
        ("next".into(), Role::Worker),
        ("editor".into(), Role::Reviewer),
        ("qa".into(), Role::Reviewer),
        ("second".into(), Role::Reviewer),
    ]);
    let slots = BTreeMap::from([
        (
            "unit".into(),
            SlotConfig {
                actors: vec!["qa".into(), "second".into()],
                root: None,
            },
        ),
        (
            "integration".into(),
            SlotConfig {
                actors: vec!["qa".into(), "second".into()],
                root: None,
            },
        ),
    ]);
    let policies = BTreeMap::from([(
        "build".into(),
        TaskPolicy {
            kind: PolicyKind::Release,
            signers: vec!["editor".into()],
            slots,
        },
    )]);
    let v1_code = "fn rate(n: i64, total: i64) -> i64 { (n * 100) / total }";
    let v2_code =
        "fn rate(n: i64, total: i64) -> i64 { ((n as f64 * 100.0) / total as f64).round() as i64 }";
    let v3_code = "fn rate(n: i64, total: i64) -> i64 { (200 * n + total) / (2 * total) }";

    let events = vec![
        ev(
            "plan",
            "lead",
            "plan",
            json!({"tasks": [
                {"id": "build", "goal": "Export non-negative integer percentage", "criteria": "Positive total, unit & integration suites pass, independent sign-off.", "requires": []},
                {"id": "ship", "goal": "Prepare release checklist", "criteria": "Bind to currently valid build artifact.", "requires": ["build"]}
            ]}),
        ),
        ev(
            "assign-build",
            "lead",
            "assign",
            json!({"task": "build", "to": "author", "reason": "initial assignment"}),
        ),
        ev(
            "assign-ship",
            "lead",
            "assign",
            json!({"task": "ship", "to": "author", "reason": "initial assignment"}),
        ),
        ev(
            "v1",
            "author",
            "submit",
            json!({"task": "build", "inputs": {}, "summary": "Truncating rate v1", "content": v1_code}),
        ),
        ev(
            "u1",
            "qa",
            "attest",
            json!({"task": "build", "artifact": "v1", "sha256": sha(v1_code), "slot": "unit", "result": "pass", "evidence": "[{\"case\":\"3/5\",\"expected\":60,\"actual\":60}]", "replaces": null}),
        ),
        ev(
            "i1",
            "qa",
            "attest",
            json!({"task": "build", "artifact": "v1", "sha256": sha(v1_code), "slot": "integration", "result": "pass", "evidence": "[{\"case\":\"3/4\",\"expected\":\"75%\",\"actual\":\"75%\"}]", "replaces": null}),
        ),
        ev(
            "ok1",
            "editor",
            "review",
            json!({"task": "build", "artifact": "v1", "verdict": "approve", "reason": "v1 meets initial spec"}),
        ),
        ev(
            "spec",
            "lead",
            "reopen",
            json!({"task": "build", "reason": "New requirement: round half up to nearest integer"}),
        ),
        ev(
            "v2",
            "author",
            "submit",
            json!({"task": "build", "inputs": {}, "summary": "Half-even rounding v2", "content": v2_code}),
        ),
        ev(
            "ok2",
            "editor",
            "review",
            json!({"task": "build", "artifact": "v2", "verdict": "approve", "reason": "Early sign-off; tests still required"}),
        ),
        ev(
            "u2",
            "qa",
            "attest",
            json!({"task": "build", "artifact": "v2", "sha256": sha(v2_code), "slot": "unit", "result": "pass", "evidence": "[{\"case\":\"2/3\",\"expected\":67,\"actual\":67}]", "replaces": null}),
        ),
        ev(
            "i2",
            "qa",
            "attest",
            json!({"task": "build", "artifact": "v2", "sha256": sha(v2_code), "slot": "integration", "result": "pass", "evidence": "[{\"case\":\"3/4\",\"expected\":\"75%\",\"actual\":\"75%\"}]", "replaces": null}),
        ),
        ev(
            "save",
            "author",
            "checkpoint",
            json!({"task": "ship", "inputs": {"build": "v2"}, "progress": "Recorded build v2 digest", "next_step": "Verify rounding edge cases and finalize checklist.", "content": "Checklist draft targeting v2."}),
        ),
        ev(
            "hand",
            "author",
            "offer",
            json!({"task": "ship", "checkpoint": "save", "to": "next", "reason": "Shift handoff"}),
        ),
        ev(
            "take",
            "next",
            "accept",
            json!({"task": "ship", "offer": "hand"}),
        ),
        ev(
            "unsign",
            "editor",
            "withdraw",
            json!({"task": "build", "review": "ok2", "reason": "Re-checking release window"}),
        ),
        ev(
            "confirm",
            "editor",
            "review",
            json!({"task": "build", "artifact": "v2", "verdict": "approve", "reason": "Re-confirmed for v2"}),
        ),
        ev(
            "sheet",
            "next",
            "submit",
            json!({"task": "ship", "inputs": {"build": "v2"}, "summary": "Release checklist for v2", "content": "Release checklist bound to v2."}),
        ),
        ev(
            "listOK",
            "editor",
            "review",
            json!({"task": "ship", "artifact": "sheet", "verdict": "approve", "reason": "Checklist approved for v2"}),
        ),
        ev(
            "edge2",
            "second",
            "attest",
            json!({"task": "build", "artifact": "v2", "sha256": sha(v2_code), "slot": "integration", "result": "fail", "evidence": "[{\"case\":\"1/8\",\"expected\":\"13%\",\"actual\":\"12%\"}]", "replaces": null}),
        ),
        ev(
            "pull",
            "qa",
            "revoke",
            json!({"task": "build", "evidence": "i2", "reason": "Prior suite missed half-way tie edge case"}),
        ),
        ev(
            "repair",
            "lead",
            "reopen",
            json!({"task": "build", "reason": "Fix half-up integer rounding"}),
        ),
        ev(
            "v3",
            "author",
            "submit",
            json!({"task": "build", "inputs": {}, "summary": "Exact integer half-up v3", "content": v3_code}),
        ),
        ev(
            "u3",
            "qa",
            "attest",
            json!({"task": "build", "artifact": "v3", "sha256": sha(v3_code), "slot": "unit", "result": "pass", "evidence": "[{\"case\":\"1/8\",\"expected\":13,\"actual\":13}]", "replaces": null}),
        ),
        ev(
            "i3",
            "second",
            "attest",
            json!({"task": "build", "artifact": "v3", "sha256": sha(v3_code), "slot": "integration", "result": "pass", "evidence": "[{\"case\":\"1/8\",\"expected\":\"13%\",\"actual\":\"13%\"}]", "replaces": null}),
        ),
        ev(
            "ok3",
            "editor",
            "review",
            json!({"task": "build", "artifact": "v3", "verdict": "approve", "reason": "v3 passes all suites"}),
        ),
        ev(
            "sheet3",
            "next",
            "submit",
            json!({"task": "ship", "inputs": {"build": "v3"}, "summary": "Release checklist for v3", "content": "Release checklist bound to v3; 1/8 = 13% verified."}),
        ),
        ev(
            "list3",
            "editor",
            "review",
            json!({"task": "ship", "artifact": "sheet3", "verdict": "approve", "reason": "Re-bound to v3 and approved"}),
        ),
    ];

    Scenario {
        title: "Non-Negative Percentage Export (Synthetic Release)".into(),
        roster,
        policies: Some(policies),
        events,
    }
}

/// Builds the 24-event synthetic research evidence scenario (`claim -> report`).
pub fn research_scenario() -> Scenario {
    let roster = BTreeMap::from([
        ("lead".into(), Role::Lead),
        ("author".into(), Role::Worker),
        ("next".into(), Role::Worker),
        ("editor".into(), Role::Reviewer),
        ("qa".into(), Role::Reviewer),
        ("second".into(), Role::Reviewer),
        ("third".into(), Role::Reviewer),
    ]);
    let slots = BTreeMap::from([
        (
            "labA".into(),
            SlotConfig {
                actors: vec!["qa".into()],
                root: Some("sampleA".into()),
            },
        ),
        (
            "mirror".into(),
            SlotConfig {
                actors: vec!["second".into()],
                root: Some("sampleA".into()),
            },
        ),
        (
            "labB".into(),
            SlotConfig {
                actors: vec!["second".into()],
                root: Some("sampleB".into()),
            },
        ),
        (
            "labC".into(),
            SlotConfig {
                actors: vec!["third".into()],
                root: Some("sampleC".into()),
            },
        ),
    ]);
    let policies = BTreeMap::from([(
        "claim".into(),
        TaskPolicy {
            kind: PolicyKind::Research,
            signers: vec!["editor".into()],
            slots,
        },
    )]);
    let hyp_text =
        "Across observed synthetic cohorts, variant B shows a higher replay rate than variant A.";
    let hyp_sha = sha(hyp_text);

    let events = vec![
        ev(
            "plan",
            "lead",
            "plan",
            json!({"tasks": [
                {"id": "claim", "goal": "Verify directional replay-rate claim", "criteria": "At least 2 independent source roots supporting, zero counterexamples, independent sign-off.", "requires": []},
                {"id": "report", "goal": "Draft provenance-backed research brief", "criteria": "Input must be valid and rechecked after any evidence change.", "requires": ["claim"]}
            ]}),
        ),
        ev(
            "assign-claim",
            "lead",
            "assign",
            json!({"task": "claim", "to": "author", "reason": "initial assignment"}),
        ),
        ev(
            "assign-report",
            "lead",
            "assign",
            json!({"task": "report", "to": "author", "reason": "initial assignment"}),
        ),
        ev(
            "hyp",
            "author",
            "submit",
            json!({"task": "claim", "inputs": {}, "summary": hyp_text, "content": hyp_text}),
        ),
        ev(
            "first",
            "qa",
            "attest",
            json!({"task": "claim", "artifact": "hyp", "sha256": hyp_sha, "slot": "labA", "result": "support", "evidence": "{\"A\":[4,10],\"B\":[6,10],\"note\":\"cohort A\"}", "replaces": null}),
        ),
        ev(
            "copy1",
            "author",
            "cite",
            json!({"task": "claim", "source": "first", "note": "Citation of cohort A (no new data)"}),
        ),
        ev(
            "copy2",
            "next",
            "cite",
            json!({"task": "claim", "source": "copy1", "note": "Second-hop citation of cohort A"}),
        ),
        ev(
            "alias",
            "second",
            "attest",
            json!({"task": "claim", "artifact": "hyp", "sha256": hyp_sha, "slot": "mirror", "result": "support", "evidence": "{\"A\":[4,10],\"B\":[6,10],\"note\":\"re-export of cohort A\"}", "replaces": null}),
        ),
        ev(
            "replicate",
            "second",
            "attest",
            json!({"task": "claim", "artifact": "hyp", "sha256": hyp_sha, "slot": "labB", "result": "support", "evidence": "{\"A\":[8,20],\"B\":[11,20],\"note\":\"independent cohort B\"}", "replaces": null}),
        ),
        ev(
            "publish",
            "editor",
            "review",
            json!({"task": "claim", "artifact": "hyp", "verdict": "approve", "reason": "Supported by sampleA and sampleB"}),
        ),
        ev(
            "save",
            "author",
            "checkpoint",
            json!({"task": "report", "inputs": {"claim": "hyp"}, "progress": "Recorded claim lineage", "next_step": "Cross-check primary sources and write brief.", "content": "Draft citing sampleA and sampleB."}),
        ),
        ev(
            "hand",
            "author",
            "offer",
            json!({"task": "report", "checkpoint": "save", "to": "next", "reason": "Shift handoff"}),
        ),
        ev(
            "take",
            "next",
            "accept",
            json!({"task": "report", "offer": "hand"}),
        ),
        ev(
            "paper",
            "next",
            "submit",
            json!({"task": "report", "inputs": {"claim": "hyp"}, "summary": "Cohorts A and B agree on direction.", "content": "Brief citing synthetic cohorts A and B."}),
        ),
        ev(
            "passPaper",
            "editor",
            "review",
            json!({"task": "report", "artifact": "paper", "verdict": "approve", "reason": "Matches claim evidence at seq 14"}),
        ),
        ev(
            "contrary",
            "third",
            "attest",
            json!({"task": "claim", "artifact": "hyp", "sha256": hyp_sha, "slot": "labC", "result": "refute", "evidence": "{\"A\":[7,10],\"B\":[5,10],\"note\":\"cohort C initial entry\"}", "replaces": null}),
        ),
        ev(
            "fix",
            "third",
            "attest",
            json!({"task": "claim", "artifact": "hyp", "sha256": hyp_sha, "slot": "labC", "result": "support", "evidence": "{\"A\":[5,10],\"B\":[7,10],\"note\":\"corrected swapped A/B columns\"}", "replaces": "contrary"}),
        ),
        ev(
            "audit",
            "editor",
            "review",
            json!({"task": "claim", "artifact": "hyp", "verdict": "approve", "reason": "Re-signed after cohort C amendment"}),
        ),
        ev(
            "paper2",
            "next",
            "submit",
            json!({"task": "report", "inputs": {"claim": "hyp"}, "summary": "Cohorts A, B, and corrected C align.", "content": "Updated brief incorporating amended cohort C."}),
        ),
        ev(
            "pass2",
            "editor",
            "review",
            json!({"task": "report", "artifact": "paper2", "verdict": "approve", "reason": "Re-verified after amendment"}),
        ),
        ev(
            "removeA",
            "lead",
            "retire",
            json!({"task": "claim", "root": "sampleA", "reason": "Synthetic cohort A withdrawn from study"}),
        ),
        ev(
            "again",
            "editor",
            "review",
            json!({"task": "claim", "artifact": "hyp", "verdict": "approve", "reason": "Re-signed using remaining cohorts B and C"}),
        ),
        ev(
            "finalPaper",
            "next",
            "submit",
            json!({"task": "report", "inputs": {"claim": "hyp"}, "summary": "Cohorts B and C support (A excluded).", "content": "Final brief excluding retired cohort A."}),
        ),
        ev(
            "finalVote",
            "editor",
            "review",
            json!({"task": "report", "artifact": "finalPaper", "verdict": "approve", "reason": "Verified exclusion of cohort A"}),
        ),
    ];

    Scenario {
        title: "Directional Replay-Rate Claim (Synthetic Research)".into(),
        roster,
        policies: Some(policies),
        events,
    }
}
