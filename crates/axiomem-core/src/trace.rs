use std::collections::{BTreeMap, BTreeSet};

use axiomem_ontology::{sha256_hex_bytes, ProofSource};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::AxiomemError;
use crate::schema::{classify_operation, Event, MemoryCategory, ProjectConfig, Role};
use crate::world::World;

/// Output mode for rendering a [`TraceReport`] for human inspection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceFormat {
    Full,
    Timeline,
    Tree,
}

/// Integrity and horizon metadata for a causal trace report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceHeader {
    pub project: String,
    pub format: u32,
    pub ontology_id: String,
    pub head: usize,
    pub at: usize,
    pub known: usize,
    pub chain_root_hash: String,
    pub integrity_verified: bool,
}

/// One event entry in the causal timeline with state transitions & downstream impacts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceEntry {
    pub seq: usize,
    pub id: String,
    pub time: String,
    pub actor: String,
    pub role: Role,
    pub category: MemoryCategory,
    pub op: String,
    pub target_task: Option<String>,
    pub target_record: Option<String>,
    pub maker_mark_sha256: Option<String>,
    pub summary: String,
    pub causal_impacts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retroactive_notes: Vec<String>,
}

/// Per-task Maker's Mark & provenance summary tree.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskLineage {
    pub task: String,
    pub goal: String,
    pub state: String,
    pub owner: Option<String>,
    pub requires: Vec<String>,
    pub blocked_by: Vec<String>,
    pub current_record: Option<RecordMark>,
    pub inputs: BTreeMap<String, InputMark>,
    pub adoptions: Vec<AdoptionMark>,
    pub primary_evidence: Vec<EvidenceMark>,
    pub citations: Vec<CitationMark>,
    pub retired_roots: BTreeMap<String, String>,
    pub reviews: Vec<ReviewMark>,
    pub superseded_records: Vec<String>,
    pub proof_rule: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordMark {
    pub id: String,
    pub kind: String,
    pub by: String,
    pub sha256_short: String,
    pub usable: bool,
    pub stale: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputMark {
    pub record_id: String,
    pub usable: bool,
    pub basis_changed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdoptionMark {
    pub source_task: String,
    pub finding: String,
    pub purpose: String,
    pub adopted_by: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceMark {
    pub id: String,
    pub by: String,
    pub slot: String,
    pub root: Option<String>,
    pub result: String,
    pub void_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CitationMark {
    pub id: String,
    pub by: String,
    pub source: String,
    pub original: String,
    pub orphaned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewMark {
    pub id: String,
    pub by: String,
    pub verdict: String,
    pub withdrawn_by: Option<String>,
    pub outdated: bool,
}

/// Complete human-readable causal trace report (timeline + Maker's Mark lineage tree).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceReport {
    pub header: TraceHeader,
    pub timeline: Vec<TraceEntry>,
    pub lineage: Vec<TaskLineage>,
}

/// Builds a [`TraceReport`] over events `[0..at]` with optional retroactive horizon `known`.
pub fn build_trace(
    config: &ProjectConfig,
    events: &[Event],
    chain_root_hash: String,
    at: usize,
    known: usize,
    task_filter: Option<&str>,
    record_filter: Option<&str>,
) -> Result<TraceReport, AxiomemError> {
    let rules = if config.policies.is_some() {
        axiomem_ontology::extended_ontology()
    } else {
        axiomem_ontology::work_ontology()
    };

    let work_events = &events[..at];
    let late_events = &events[at..known];

    // Step-by-step replay to compute exact causal state deltas at each event.
    let mut prev_states: BTreeMap<String, String> = BTreeMap::new();
    let mut prev_voided: BTreeSet<String> = BTreeSet::new();
    let mut prev_outdated: BTreeSet<String> = BTreeSet::new();
    let mut timeline = Vec::with_capacity(at);

    for i in 1..=at {
        let e = &work_events[i - 1];
        let w = World::build(
            config.title.clone(),
            config.roster.clone(),
            &work_events[..i],
            &[],
            config.policies.as_ref(),
        )?;

        let mut impacts = Vec::new();
        for task_id in w.tasks.keys() {
            let now_state = w.state(task_id).to_string();
            match prev_states.get(task_id) {
                None => impacts.push(format!("{task_id}: -> {now_state}")),
                Some(old) if old != &now_state => {
                    impacts.push(format!("{task_id}: {old} -> {now_state}"));
                }
                _ => {}
            }
            prev_states.insert(task_id.clone(), now_state);
        }

        for (ev_id, void_by) in &w.evidence.voided {
            if prev_voided.insert(ev_id.clone()) {
                impacts.push(format!("voided evidence {ev_id} (by {void_by})"));
            }
        }
        for (rev_id, rev_ev) in &w.reviews {
            if w.evidence.obsolete_vote(rev_ev) && prev_outdated.insert(rev_id.clone()) {
                impacts.push(format!("outdated vote {rev_id}"));
            }
        }

        let target_task = e.data.get("task").and_then(Value::as_str).map(String::from);
        let target_record = e
            .data
            .get("artifact")
            .or_else(|| e.data.get("finding"))
            .or_else(|| e.data.get("checkpoint"))
            .or_else(|| e.data.get("source"))
            .or_else(|| e.data.get("evidence"))
            .or_else(|| e.data.get("review"))
            .and_then(Value::as_str)
            .map(String::from)
            .or_else(|| matches!(e.op.as_str(), "checkpoint" | "submit").then(|| e.id.clone()));

        let maker_mark = if matches!(e.op.as_str(), "checkpoint" | "submit") {
            e.data
                .get("content")
                .and_then(Value::as_str)
                .map(|s| sha256_hex_bytes(s.as_bytes())[..12].to_string())
        } else if e.op == "attest" {
            e.data
                .get("sha256")
                .and_then(Value::as_str)
                .map(|s| s.chars().take(12).collect())
        } else {
            None
        };

        let task_match = match task_filter {
            None => true,
            Some(tf) => {
                target_task.as_deref() == Some(tf)
                    || e.data.get("source_task").and_then(Value::as_str) == Some(tf)
                    || e.data
                        .get("tasks")
                        .and_then(Value::as_array)
                        .is_some_and(|arr| {
                            arr.iter()
                                .any(|item| item.get("id").and_then(Value::as_str) == Some(tf))
                        })
            }
        };
        let rec_match = match record_filter {
            None => true,
            Some(rf) => e.id == rf || target_record.as_deref() == Some(rf),
        };

        if task_match && rec_match {
            let role = config.roster.get(&e.actor).copied().unwrap_or(Role::Worker);
            timeline.push(TraceEntry {
                seq: e.seq,
                id: e.id.clone(),
                time: e.time.clone(),
                actor: e.actor.clone(),
                role,
                category: classify_operation(&e.op, &e.data),
                op: e.op.clone(),
                target_task,
                target_record,
                maker_mark_sha256: maker_mark,
                summary: summarize_event(e),
                causal_impacts: impacts,
                retroactive_notes: Vec::new(),
            });
        }
    }

    // Final horizon world (with retroactive corrections if known > at).
    let final_world = World::build(
        config.title.clone(),
        config.roster.clone(),
        work_events,
        late_events,
        config.policies.as_ref(),
    )?;

    if !late_events.is_empty() {
        let pure_world = World::build(
            config.title.clone(),
            config.roster.clone(),
            work_events,
            &[],
            config.policies.as_ref(),
        )?;
        let mut retro_notes = Vec::new();
        for task_id in final_world.tasks.keys() {
            let before = pure_world.state(task_id);
            let after = final_world.state(task_id);
            if before != after {
                retro_notes.push(format!(
                    "retroactive (known={known}): {task_id} {before} -> {after}"
                ));
            }
        }
        if !retro_notes.is_empty() {
            if let Some(last) = timeline.last_mut() {
                last.retroactive_notes = retro_notes;
            }
        }
    }

    // Build Maker's Mark provenance tree per task.
    let mut lineage = Vec::new();
    for (task_id, spec) in &final_world.tasks {
        if let Some(tf) = task_filter {
            if task_id != tf {
                continue;
            }
        }
        let focus_id = final_world.focus.get(task_id).map(String::as_str);
        if let Some(rf) = record_filter {
            let contains = focus_id == Some(rf)
                || final_world.records.iter().any(|(id, ev)| {
                    id == rf
                        && ev.data.get("task").and_then(Value::as_str) == Some(task_id.as_str())
                });
            if !contains {
                continue;
            }
        }

        let current_record = focus_id.and_then(|id| {
            let ev = final_world.records.get(id)?;
            let content = ev.data.get("content").and_then(Value::as_str).unwrap_or("");
            Some(RecordMark {
                id: id.to_string(),
                kind: ev.op.clone(),
                by: ev.actor.clone(),
                sha256_short: sha256_hex_bytes(content.as_bytes())[..12].to_string(),
                usable: final_world.model.has(&["published", id])
                    && !final_world.model.has(&["invalid", id]),
                stale: final_world.model.has(&["stale", id]),
            })
        });

        let mut inputs = BTreeMap::new();
        if let Some(rec_id) = focus_id {
            let ev = &final_world.records[rec_id];
            if let Some(inp) = ev.data.get("inputs").and_then(Value::as_object) {
                for (dep_task, dep_rec) in inp {
                    if let Some(did) = dep_rec.as_str() {
                        inputs.insert(
                            dep_task.clone(),
                            InputMark {
                                record_id: did.to_string(),
                                usable: final_world.model.has(&["published", did])
                                    && !final_world.model.has(&["invalid", did]),
                                basis_changed: final_world.model.has(&[
                                    "basisChanged",
                                    rec_id,
                                    did,
                                ]),
                            },
                        );
                    }
                }
            }
        }

        let adoptions: Vec<AdoptionMark> = final_world
            .adoptions
            .values()
            .filter(|link| link.task == *task_id)
            .map(|link| AdoptionMark {
                source_task: link.source_task.clone(),
                finding: link.finding.clone(),
                purpose: link.purpose.clone(),
                adopted_by: link.adopted_by.clone(),
                status: serde_json::to_value(final_world.adoption_status(link))
                    .ok()
                    .and_then(|v| v.as_str().map(String::from))
                    .unwrap_or_else(|| "unknown".into()),
            })
            .collect();

        let primary_evidence: Vec<EvidenceMark> = final_world
            .evidence
            .primary
            .iter()
            .filter(|(_, e)| {
                e.data.get("task").and_then(Value::as_str) == Some(task_id.as_str())
                    && (focus_id.is_none()
                        || e.data.get("artifact").and_then(Value::as_str) == focus_id)
            })
            .map(|(id, e)| {
                let slot = e.data.get("slot").and_then(Value::as_str).unwrap_or("");
                let root = final_world
                    .evidence
                    .policies
                    .get(task_id)
                    .and_then(|p| p.slots.get(slot))
                    .and_then(|s| s.root.clone());
                EvidenceMark {
                    id: id.clone(),
                    by: e.actor.clone(),
                    slot: slot.to_string(),
                    root,
                    result: e
                        .data
                        .get("result")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    void_by: final_world.evidence.voided.get(id).cloned(),
                }
            })
            .collect();

        let citations: Vec<CitationMark> = final_world
            .evidence
            .copies
            .iter()
            .filter(|(_, e)| e.data.get("task").and_then(Value::as_str) == Some(task_id.as_str()))
            .map(|(id, e)| {
                let orig = final_world.evidence.original(id);
                CitationMark {
                    id: id.clone(),
                    by: e.actor.clone(),
                    source: e
                        .data
                        .get("source")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    orphaned: final_world.evidence.voided.contains_key(&orig),
                    original: orig,
                }
            })
            .collect();

        let retired_roots: BTreeMap<String, String> = final_world
            .evidence
            .retired
            .iter()
            .filter(|((t, _), _)| t == task_id)
            .map(|((_, r), e)| (r.clone(), e.id.clone()))
            .collect();

        let reviews: Vec<ReviewMark> = final_world
            .reviews
            .iter()
            .filter(|(_, e)| {
                e.data.get("task").and_then(Value::as_str) == Some(task_id.as_str())
                    && (focus_id.is_none()
                        || e.data.get("artifact").and_then(Value::as_str) == focus_id)
            })
            .map(|(id, e)| ReviewMark {
                id: id.clone(),
                by: e.actor.clone(),
                verdict: e
                    .data
                    .get("verdict")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                withdrawn_by: final_world.removed.get(id).cloned(),
                outdated: final_world.evidence.obsolete_vote(e),
            })
            .collect();

        let superseded_records: Vec<String> = final_world
            .records
            .iter()
            .filter(|(id, e)| {
                e.data.get("task").and_then(Value::as_str) == Some(task_id.as_str())
                    && focus_id != Some(id.as_str())
            })
            .map(|(id, _)| id.clone())
            .collect();

        let proof_goal = if final_world.model.has(&["done", task_id]) {
            Some(vec!["done".into(), task_id.clone()])
        } else if final_world.model.has(&["blocked", task_id]) {
            Some(vec!["blocked".into(), task_id.clone()])
        } else if let Some(id) = focus_id {
            if final_world.model.has(&["stale", id]) {
                Some(vec!["stale".into(), id.to_string()])
            } else if final_world.model.has(&["conflict", id]) {
                Some(vec!["conflict".into(), id.to_string()])
            } else if final_world.model.has(&["invalid", id]) {
                Some(vec!["invalid".into(), id.to_string()])
            } else {
                None
            }
        } else {
            None
        };
        let proof_rule = proof_goal.and_then(|g| {
            let entries = final_world.model.explain(std::slice::from_ref(&g));
            entries
                .into_iter()
                .find(|e| e.fact == g)
                .map(|e| match e.source {
                    ProofSource::Derived { rule, .. } => rule,
                    ProofSource::Base { event } => format!("base:{event}"),
                })
        });

        lineage.push(TaskLineage {
            task: task_id.clone(),
            goal: spec.goal.clone(),
            state: final_world.state(task_id).to_string(),
            owner: final_world.owner.get(task_id).map(|(o, _)| o.clone()),
            requires: spec.requires.clone(),
            blocked_by: final_world.model.values("blockedBy", task_id),
            current_record,
            inputs,
            adoptions,
            primary_evidence,
            citations,
            retired_roots,
            reviews,
            superseded_records,
            proof_rule,
        });
    }

    Ok(TraceReport {
        header: TraceHeader {
            project: config.title.clone(),
            format: config.format,
            ontology_id: rules.id().to_string(),
            head: events.len(),
            at,
            known,
            chain_root_hash,
            integrity_verified: true,
        },
        timeline,
        lineage,
    })
}

fn summarize_event(e: &Event) -> String {
    let d = e.data.as_object();
    let s = |k: &str| {
        d.and_then(|m| m.get(k))
            .and_then(Value::as_str)
            .unwrap_or("")
    };
    match e.op.as_str() {
        "plan" => {
            let ids: Vec<&str> = d
                .and_then(|m| m.get("tasks"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|t| t.get("id").and_then(Value::as_str))
                        .collect()
                })
                .unwrap_or_default();
            format!("tasks=[{}]", ids.join(", "))
        }
        "assign" | "takeover" => format!("task={} -> {}", s("task"), s("to")),
        "checkpoint" => format!(
            "task={} progress=\"{}\"",
            s("task"),
            truncate(s("progress"), 48)
        ),
        "offer" => format!("task={} cp={} -> {}", s("task"), s("checkpoint"), s("to")),
        "accept" => format!("task={} offer={}", s("task"), s("offer")),
        "cancel" => format!(
            "task={} offer={} ({})",
            s("task"),
            s("offer"),
            truncate(s("reason"), 36)
        ),
        "submit" => format!(
            "task={} summary=\"{}\"",
            s("task"),
            truncate(s("summary"), 48)
        ),
        "review" => format!(
            "task={} artifact={} verdict={}",
            s("task"),
            s("artifact"),
            s("verdict")
        ),
        "withdraw" => format!(
            "task={} review={} ({})",
            s("task"),
            s("review"),
            truncate(s("reason"), 36)
        ),
        "reopen" => format!("task={} ({})", s("task"), truncate(s("reason"), 40)),
        "adopt" => format!(
            "{}.{} -> {} (purpose=\"{}\")",
            s("source_task"),
            s("finding"),
            s("task"),
            truncate(s("purpose"), 32)
        ),
        "attest" => {
            let repl = d
                .and_then(|m| m.get("replaces"))
                .and_then(Value::as_str)
                .map(|r| format!(" replaces={r}"))
                .unwrap_or_default();
            format!(
                "task={} artifact={} slot={} result={}{repl}",
                s("task"),
                s("artifact"),
                s("slot"),
                s("result")
            )
        }
        "cite" => format!("task={} source={}", s("task"), s("source")),
        "revoke" => format!(
            "task={} evidence={} ({})",
            s("task"),
            s("evidence"),
            truncate(s("reason"), 36)
        ),
        "retire" => format!(
            "task={} root={} ({})",
            s("task"),
            s("root"),
            truncate(s("reason"), 36)
        ),
        other => other.to_string(),
    }
}

fn truncate(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

impl TraceReport {
    /// Renders a clean, human-readable causal trace for terminal inspection.
    pub fn render_pretty(&self, mode: TraceFormat) -> String {
        let mut out = String::new();
        let h = &self.header;
        let short_root: String = h.chain_root_hash.chars().take(12).collect();
        out.push_str(&format!(
            "Axiomem (矩刻) Causal Trace\n\
             ────────────────────────────────────────────────────────────────────\n\
             Project   : {}\n\
             Ontology  : {} (format={})\n\
             Horizon   : at={} / known={} (head={})\n\
             Integrity : {} (chain_head={}…)\n",
            h.project,
            h.ontology_id,
            h.format,
            h.at,
            h.known,
            h.head,
            if h.integrity_verified {
                "VERIFIED"
            } else {
                "FAILED"
            },
            short_root
        ));

        if matches!(mode, TraceFormat::Full | TraceFormat::Timeline) {
            out.push_str("\n[Causal Event Timeline]\n");
            for entry in &self.timeline {
                let mark = entry
                    .maker_mark_sha256
                    .as_deref()
                    .map(|m| format!(" sha256:{m}"))
                    .unwrap_or_default();
                out.push_str(&format!(
                    "  #{:02} [{:<6}] {:<10} {} ({}) {}  {}{}\n",
                    entry.seq,
                    entry.category.as_str(),
                    entry.op,
                    entry.actor,
                    entry.role.as_str(),
                    entry.id,
                    entry.summary,
                    mark
                ));
                if !entry.causal_impacts.is_empty() {
                    out.push_str(&format!(
                        "       └─ impact: {}\n",
                        entry.causal_impacts.join(" | ")
                    ));
                }
                for note in &entry.retroactive_notes {
                    out.push_str(&format!("       └─ {note}\n"));
                }
            }
        }

        if matches!(mode, TraceFormat::Full | TraceFormat::Tree) {
            out.push_str("\n[Maker's Mark Lineage Tree · 物勒工名]\n");
            for node in &self.lineage {
                let owner = node.owner.as_deref().unwrap_or("<unassigned>");
                let rule = node
                    .proof_rule
                    .as_deref()
                    .map(|r| format!("  [rule: {r}]"))
                    .unwrap_or_default();
                out.push_str(&format!(
                    "  • Task {} [{}] (owner: {}){}\n",
                    node.task, node.state, owner, rule
                ));
                if !node.requires.is_empty() {
                    out.push_str(&format!("    ├─ requires: {}\n", node.requires.join(", ")));
                }
                if !node.blocked_by.is_empty() {
                    out.push_str(&format!(
                        "    ├─ blocked_by: {}\n",
                        node.blocked_by.join(", ")
                    ));
                }
                if let Some(ref rec) = node.current_record {
                    let status = if rec.usable {
                        "USABLE"
                    } else if rec.stale {
                        "STALE"
                    } else {
                        "INVALID"
                    };
                    out.push_str(&format!(
                        "    ├─ current: {} ({}, by {}, sha256:{}…, {})\n",
                        rec.id, rec.kind, rec.by, rec.sha256_short, status
                    ));
                }
                for (dep_t, inp) in &node.inputs {
                    let flag = if inp.basis_changed {
                        "EVIDENCE_CHANGED"
                    } else if inp.usable {
                        "OK"
                    } else {
                        "INVALID"
                    };
                    out.push_str(&format!(
                        "    ├─ input[{}]: {} ({})\n",
                        dep_t, inp.record_id, flag
                    ));
                }
                for adopt in &node.adoptions {
                    out.push_str(&format!(
                        "    ├─ adopted: {}.{} ({}, purpose=\"{}\", by {})\n",
                        adopt.source_task,
                        adopt.finding,
                        adopt.status,
                        adopt.purpose,
                        adopt.adopted_by
                    ));
                }
                for ev in &node.primary_evidence {
                    let root = ev
                        .root
                        .as_deref()
                        .map(|r| format!(", root={r}"))
                        .unwrap_or_default();
                    let void = ev
                        .void_by
                        .as_deref()
                        .map(|v| format!(" [VOID by {v}]"))
                        .unwrap_or_default();
                    out.push_str(&format!(
                        "    ├─ evidence: {} [{}={} by {}{}]{}\n",
                        ev.id, ev.slot, ev.result, ev.by, root, void
                    ));
                }
                for cite in &node.citations {
                    let orph = if cite.orphaned { " [ORPHANED]" } else { "" };
                    out.push_str(&format!(
                        "    ├─ citation: {} -> {} (orig={}, by {}){}\n",
                        cite.id, cite.source, cite.original, cite.by, orph
                    ));
                }
                for (root, ev_id) in &node.retired_roots {
                    out.push_str(&format!("    ├─ retired_root: {root} (by {ev_id})\n"));
                }
                for rev in &node.reviews {
                    let mut flags = Vec::new();
                    if let Some(ref w) = rev.withdrawn_by {
                        flags.push(format!("WITHDRAWN by {w}"));
                    }
                    if rev.outdated {
                        flags.push("OUTDATED".into());
                    }
                    let suffix = if flags.is_empty() {
                        String::new()
                    } else {
                        format!(" [{}]", flags.join(", "))
                    };
                    out.push_str(&format!(
                        "    ├─ review: {} ({} by {}){}\n",
                        rev.id, rev.verdict, rev.by, suffix
                    ));
                }
                if !node.superseded_records.is_empty() {
                    out.push_str(&format!(
                        "    └─ superseded: {}\n",
                        node.superseded_records.join(", ")
                    ));
                }
            }
        }

        out
    }
}
