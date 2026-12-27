use std::collections::{BTreeMap, BTreeSet};

use axiomem_ontology::{sha256_hex_bytes, Atom};
use serde_json::{json, Value};

use crate::error::{require, AxiomemError};
use crate::schema::{
    check_id, check_text, get_str, Event, PolicyKind, Role, TaskPolicy, EVIDENCE_LIMIT, MAX_ROSTER,
    MAX_SLOTS, MAX_TASKS,
};
use crate::world::World;

/// Validates immutable domain assurance policies against the project roster.
pub fn validate_policies(
    policies: &BTreeMap<String, TaskPolicy>,
    roster: &BTreeMap<String, Role>,
) -> Result<(), AxiomemError> {
    require(
        !policies.is_empty() && policies.len() <= MAX_TASKS,
        format!("policies must bind between 1 and {MAX_TASKS} tasks"),
    )?;

    let check_reviewers = |ids: &[String]| -> Result<(), AxiomemError> {
        require(
            !ids.is_empty() && ids.len() <= MAX_ROSTER,
            "policy actors list must be non-empty",
        )?;
        let mut seen = BTreeSet::new();
        for id in ids {
            check_id(id)?;
            require(
                roster.get(id) == Some(&Role::Reviewer),
                format!("policy actor '{id}' must have role 'reviewer'"),
            )?;
            require(
                seen.insert(id.as_str()),
                format!("duplicate reviewer '{id}' in policy"),
            )?;
        }
        Ok(())
    };

    for (task_id, policy) in policies {
        check_id(task_id)?;
        check_reviewers(&policy.signers)?;
        require(
            !policy.slots.is_empty() && policy.slots.len() <= MAX_SLOTS,
            format!("task '{task_id}' policy must declare 1..={MAX_SLOTS} evidence slots"),
        )?;
        let signer_set: BTreeSet<&str> = policy.signers.iter().map(String::as_str).collect();
        let mut roots = BTreeSet::new();

        for (slot_id, slot) in &policy.slots {
            check_id(slot_id)?;
            check_reviewers(&slot.actors)?;
            for actor in &slot.actors {
                require(
                    !signer_set.contains(actor.as_str()),
                    format!(
                        "separation of duties violated on task '{task_id}': '{actor}' cannot be both evidence provider and signer"
                    ),
                )?;
            }
            match policy.kind {
                PolicyKind::Research => {
                    let root = slot.root.as_deref().ok_or_else(|| {
                        AxiomemError::Rejected(format!(
                            "research slot '{slot_id}' on task '{task_id}' must declare a source root"
                        ))
                    })?;
                    check_id(root)?;
                    roots.insert(root.to_string());
                }
                PolicyKind::Release => {
                    require(
                        slot.root.is_none(),
                        format!(
                            "release slot '{slot_id}' on task '{task_id}' must not declare a research root"
                        ),
                    )?;
                }
            }
        }

        if policy.kind == PolicyKind::Research {
            require(
                roots.len() >= 2,
                format!(
                    "research task '{task_id}' must configure at least 2 distinct source roots"
                ),
            )?;
        }
    }

    Ok(())
}

/// Materialized domain assurance state projected from `history` and retroactive `late` corrections.
#[derive(Debug, Clone)]
pub struct EvidenceState {
    pub policies: BTreeMap<String, TaskPolicy>,
    pub(crate) fact_schema: crate::FactSchema,
    pub primary: BTreeMap<String, Event>,
    pub copies: BTreeMap<String, Event>,
    // A valid citation only points backward, so resolve each hop once on replay.
    originals: BTreeMap<String, String>,
    copy_counts: BTreeMap<String, usize>,
    /// Map from voided primary evidence ID -> voiding event ID (`revoke`, replacing `attest`, or `retire`).
    pub voided: BTreeMap<String, String>,
    /// Map from artifact ID -> latest evidence change event (including late corrections).
    pub changes: BTreeMap<String, Event>,
    /// Map from `(task_id, root_id)` -> `retire` event.
    pub retired: BTreeMap<(String, String), Event>,
}

impl EvidenceState {
    /// Projects evidence state using the work prefix `history` and optional
    /// retroactive corrections `late`. Late events can only void existing
    /// evidence or retire roots — never inject new positive evidence into the past.
    pub fn build(
        policies: &BTreeMap<String, TaskPolicy>,
        history: &[Event],
        late: &[Event],
    ) -> Self {
        let mut state = Self {
            policies: policies.clone(),
            fact_schema: Default::default(),
            primary: BTreeMap::new(),
            copies: BTreeMap::new(),
            originals: BTreeMap::new(),
            copy_counts: BTreeMap::new(),
            voided: BTreeMap::new(),
            changes: BTreeMap::new(),
            retired: BTreeMap::new(),
        };

        for e in history {
            let d = match e.data.as_object() {
                Some(m) => m,
                None => continue,
            };
            match e.op.as_str() {
                "attest" => {
                    let artifact = d.get("artifact").and_then(Value::as_str).unwrap_or("");
                    state.primary.insert(e.id.clone(), e.clone());
                    state.changes.insert(artifact.to_string(), e.clone());
                    if let Some(replaces) = d.get("replaces").and_then(Value::as_str) {
                        state.voided.insert(replaces.to_string(), e.id.clone());
                    }
                }
                "cite" => {
                    if let Some(source) = d.get("source").and_then(Value::as_str) {
                        let original = state.original_id(source).to_owned();
                        *state.copy_counts.entry(original.clone()).or_default() += 1;
                        state.originals.insert(e.id.clone(), original);
                    }
                    state.copies.insert(e.id.clone(), e.clone());
                }
                "retire" => {
                    state.apply_retire(e);
                }
                "revoke" => {
                    if let Some(ev_id) = d.get("evidence").and_then(Value::as_str) {
                        state.voided.insert(ev_id.to_string(), e.id.clone());
                        if let Some(orig) = state.primary.get(ev_id) {
                            if let Some(art) = orig.data.get("artifact").and_then(Value::as_str) {
                                state.changes.insert(art.to_string(), e.clone());
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        // Apply retroactive corrections from events[at..known].
        for e in late {
            let d = match e.data.as_object() {
                Some(m) => m,
                None => continue,
            };
            if e.op == "retire" {
                state.apply_retire(e);
            }
            let target_old = if e.op == "revoke" {
                d.get("evidence").and_then(Value::as_str)
            } else if e.op == "attest" {
                d.get("replaces").and_then(Value::as_str)
            } else {
                None
            };
            if let Some(old_id) = target_old {
                if let Some(orig) = state.primary.get(old_id) {
                    state.voided.insert(old_id.to_string(), e.id.clone());
                    if let Some(art) = orig.data.get("artifact").and_then(Value::as_str) {
                        state.changes.insert(art.to_string(), e.clone());
                    }
                }
            }
        }

        state
    }

    fn apply_retire(&mut self, e: &Event) {
        let Some(d) = e.data.as_object() else {
            return;
        };
        let Some(task) = d.get("task").and_then(Value::as_str) else {
            return;
        };
        let Some(root) = d.get("root").and_then(Value::as_str) else {
            return;
        };
        self.retired
            .insert((task.to_string(), root.to_string()), e.clone());

        let Some(policy) = self.policies.get(task) else {
            return;
        };
        let mut newly_voided = Vec::new();
        for (id, item) in &self.primary {
            if self.voided.contains_key(id) {
                continue;
            }
            let item_task = item.data.get("task").and_then(Value::as_str);
            let item_slot = item.data.get("slot").and_then(Value::as_str);
            if item_task == Some(task) {
                if let Some(slot_root) = item_slot
                    .and_then(|s| policy.slots.get(s))
                    .and_then(|cfg| cfg.root.as_deref())
                {
                    if slot_root == root {
                        let art = item
                            .data
                            .get("artifact")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        newly_voided.push((id.clone(), art));
                    }
                }
            }
        }
        for (id, art) in newly_voided {
            self.voided.insert(id, e.id.clone());
            self.changes.insert(art, e.clone());
        }
    }

    /// Walks citation chains back to the original primary attestation ID.
    pub fn original(&self, id: &str) -> String {
        self.original_id(id).to_owned()
    }

    /// Borrow the primary ID without allocating once per citation hop.
    pub fn original_id<'a>(&'a self, id: &'a str) -> &'a str {
        self.originals.get(id).map_or(id, String::as_str)
    }

    /// Includes indirect citations. Their count never increases corroboration.
    pub fn citation_count(&self, primary: &str) -> usize {
        self.copy_counts.get(primary).copied().unwrap_or_default()
    }

    /// Independent source group of an attestation or citation. Distinct
    /// primary attestations can still be exports of exactly the same root.
    pub fn source_root(&self, id: &str) -> Option<&str> {
        let primary = self.primary.get(self.original_id(id))?;
        let task = primary.data.get("task")?.as_str()?;
        let slot = primary.data.get("slot")?.as_str()?;
        self.policies.get(task)?.slots.get(slot)?.root.as_deref()
    }

    /// Returns active (non-voided) primary evidence events for an artifact ID.
    pub fn active(&self, artifact_id: &str) -> Vec<&Event> {
        self.primary
            .iter()
            .filter(|(k, e)| {
                !self.voided.contains_key(*k)
                    && e.data.get("artifact").and_then(Value::as_str) == Some(artifact_id)
            })
            .map(|(_, e)| e)
            .collect()
    }

    /// Evidence changes invalidate research approvals and approvals of
    /// release artifacts with declared measurements.
    pub fn obsolete_vote(&self, review_event: &Event) -> bool {
        let Some(d) = review_event.data.as_object() else {
            return false;
        };
        let Some(task) = d.get("task").and_then(Value::as_str) else {
            return false;
        };
        let Some(artifact) = d.get("artifact").and_then(Value::as_str) else {
            return false;
        };
        let verdict = d.get("verdict").and_then(Value::as_str);
        if verdict != Some("approve") {
            return false;
        }
        let Some(policy) = self.policies.get(task) else {
            return false;
        };
        if policy.kind != PolicyKind::Research && !self.fact_schema.contains_key(task) {
            return false;
        }
        self.changes
            .get(artifact)
            .is_some_and(|change| change.seq > review_event.seq)
    }

    /// Validates a policy-governed operation (`attest`, `cite`, `revoke`, `retire`).
    pub fn validate(
        &self,
        world: &World,
        actor: &str,
        op: &str,
        d: &serde_json::Map<String, Value>,
    ) -> Result<(), AxiomemError> {
        let task = get_str(d, "task")?;
        let policy = self.policies.get(task).ok_or_else(|| {
            AxiomemError::Rejected(format!("task '{task}' has no bound evidence policy"))
        })?;

        match op {
            "retire" => {
                let root = check_id(get_str(d, "root")?)?;
                let known_root = policy
                    .slots
                    .values()
                    .any(|s| s.root.as_deref() == Some(root));
                require(
                    policy.kind == PolicyKind::Research
                        && known_root
                        && !self
                            .retired
                            .contains_key(&(task.to_string(), root.to_string())),
                    "can only retire an active source root on a research task",
                )?;
                Ok(())
            }
            "revoke" => {
                let ev_id = check_id(get_str(d, "evidence")?)?;
                let item = self.primary.get(ev_id).ok_or_else(|| {
                    AxiomemError::Rejected(format!("unknown primary evidence '{ev_id}'"))
                })?;
                require(
                    item.actor == actor
                        && item.data.get("task").and_then(Value::as_str) == Some(task)
                        && !self.voided.contains_key(ev_id),
                    "can only revoke your own active evidence on this task",
                )?;
                check_text(get_str(d, "reason")?, crate::schema::DEFAULT_TEXT_LIMIT)?;
                Ok(())
            }
            "cite" => {
                check_text(get_str(d, "note")?, crate::schema::DEFAULT_TEXT_LIMIT)?;
                let ref_id = check_id(get_str(d, "source")?)?;
                let source = self
                    .primary
                    .get(ref_id)
                    .or_else(|| self.copies.get(ref_id))
                    .ok_or_else(|| {
                        AxiomemError::Rejected(format!(
                            "citation source '{ref_id}' must reference an existing evidence record on this task"
                        ))
                    })?;
                require(
                    policy.kind == PolicyKind::Research
                        && source.data.get("task").and_then(Value::as_str) == Some(task),
                    "citation must reference an existing source on the same research task",
                )?;
                let root_id = self.original(ref_id);
                let orig = self.primary.get(&root_id).ok_or_else(|| {
                    AxiomemError::Rejected("citation root evidence not found".into())
                })?;
                require(
                    !self.voided.contains_key(&root_id)
                        && orig.data.get("artifact").and_then(Value::as_str)
                            == world.focus.get(task).map(String::as_str),
                    "cannot cite withdrawn or superseded evidence",
                )?;
                Ok(())
            }
            "attest" => {
                let artifact = check_id(get_str(d, "artifact")?)?;
                require(
                    world.model.has(&["current", task, artifact])
                        && !world.model.has(&["stale", artifact]),
                    "evidence can only be attested for the current, non-stale submission",
                )?;
                let content = world.records[artifact]
                    .data
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let expected_sha = sha256_hex_bytes(content.as_bytes());
                require(
                    get_str(d, "sha256")? == expected_sha,
                    "content SHA-256 digest mismatch (Maker's Mark verification failed)",
                )?;
                let slot_id = check_id(get_str(d, "slot")?)?;
                let slot = policy.slots.get(slot_id).ok_or_else(|| {
                    AxiomemError::Rejected(format!("unknown evidence slot '{slot_id}'"))
                })?;
                require(
                    slot.actors.iter().any(|a| a == actor),
                    format!("actor '{actor}' is not authorized to attest slot '{slot_id}'"),
                )?;
                if let Some(ref root) = slot.root {
                    require(
                        !self.retired.contains_key(&(task.to_string(), root.clone())),
                        format!("source root '{root}' has been retired"),
                    )?;
                }
                let result = get_str(d, "result")?;
                let allowed = match policy.kind {
                    PolicyKind::Release => matches!(result, "pass" | "fail"),
                    PolicyKind::Research => matches!(result, "support" | "refute"),
                };
                require(
                    allowed,
                    format!("result '{result}' does not match policy kind"),
                )?;
                check_text(get_str(d, "evidence")?, EVIDENCE_LIMIT)?;

                let replaces = match d.get("replaces") {
                    Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(check_id(s)?),
                    _ => {
                        return Err(AxiomemError::Rejected(
                            "field 'replaces' must be null or a valid evidence ID".into(),
                        ));
                    }
                };
                let existing: Vec<&str> = self
                    .active(artifact)
                    .into_iter()
                    .filter(|e| {
                        e.actor == actor
                            && e.data.get("slot").and_then(Value::as_str) == Some(slot_id)
                    })
                    .map(|e| e.id.as_str())
                    .collect();
                let matches = match replaces {
                    None => existing.is_empty(),
                    Some(r) => existing.len() == 1 && existing[0] == r,
                };
                require(
                    matches,
                    "amendment 'replaces' must match your current active evidence for this artifact and slot",
                )?;
                Ok(())
            }
            _ => Err(AxiomemError::Rejected(format!(
                "unexpected policy op '{op}'"
            ))),
        }
    }

    /// Emits base facts for the stratified ontology reasoner.
    pub fn emit_facts(&self, world: &World, out: &mut Vec<(Atom, String)>) {
        // Emit basisChanged whenever an input or adopted finding had evidence updated after consumption.
        for (v, e) in &world.records {
            for dep in world.consumed_ids(e) {
                if let Some(change) = self.changes.get(&dep) {
                    if change.seq > e.seq {
                        out.push((
                            vec!["basisChanged".into(), v.clone(), dep],
                            change.id.clone(),
                        ));
                    }
                }
            }
            let task = e.data.get("task").and_then(Value::as_str).unwrap_or("");
            let Some(policy) = self.policies.get(task) else {
                continue;
            };
            if e.op != "submit" {
                continue;
            }
            match policy.kind {
                PolicyKind::Release => {
                    for slot in policy.slots.keys() {
                        out.push((
                            vec!["requiresTest".into(), v.clone(), slot.clone()],
                            format!("policy:{task}"),
                        ));
                    }
                }
                PolicyKind::Research => {
                    out.push((vec!["hypothesis".into(), v.clone()], v.clone()));
                    let roots: Vec<String> = policy
                        .slots
                        .values()
                        .filter_map(|s| s.root.clone())
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect();
                    for (i, r1) in roots.iter().enumerate() {
                        for r2 in &roots[i + 1..] {
                            out.push((
                                vec!["different".into(), r1.clone(), r2.clone()],
                                format!("policy:{task}"),
                            ));
                        }
                    }
                }
            }
            for item in self.active(v) {
                let result = item
                    .data
                    .get("result")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let slot = item.data.get("slot").and_then(Value::as_str).unwrap_or("");
                let pred = match result {
                    "pass" => "passed",
                    "fail" => "failed",
                    "support" => "backs",
                    "refute" => "rebuts",
                    _ => continue,
                };
                let target = policy
                    .slots
                    .get(slot)
                    .and_then(|s| s.root.clone())
                    .unwrap_or_else(|| slot.to_string());
                out.push((vec![pred.into(), v.clone(), target], item.id.clone()));
            }
        }
    }

    /// Computes structured assurance metadata for a submitted artifact record.
    pub fn status(&self, world: &World, artifact_id: &str) -> Option<Value> {
        let rec = world.records.get(artifact_id)?;
        if rec.op != "submit" {
            return None;
        }
        let task = rec.data.get("task").and_then(Value::as_str)?;
        let policy = self.policies.get(task)?;
        let m = &world.model;

        let mut primary_items = Vec::new();
        for (id, e) in &self.primary {
            if e.data.get("artifact").and_then(Value::as_str) != Some(artifact_id) {
                continue;
            }
            let slot = e.data.get("slot").and_then(Value::as_str).unwrap_or("");
            let mut item = json!({
                "id": id,
                "by": e.actor,
                "slot": slot,
                "root": policy.slots.get(slot).and_then(|s| s.root.clone()),
                "result": e.data.get("result"),
                "evidence": e.data.get("evidence"),
                "replaces": e.data.get("replaces"),
                "void_by": self.voided.get(id),
            });
            if let Some(facts) = e.data.get("facts") {
                item["facts"] = facts.clone();
            }
            primary_items.push(item);
        }

        let mut copies = Vec::new();
        for (id, e) in &self.copies {
            let orig_id = self.original(id);
            if self
                .primary
                .get(&orig_id)
                .and_then(|p| p.data.get("artifact"))
                .and_then(Value::as_str)
                == Some(artifact_id)
            {
                copies.push(json!({
                    "id": id,
                    "by": e.actor,
                    "source": e.data.get("source"),
                    "original": orig_id,
                    "orphaned": self.voided.contains_key(&orig_id),
                    "note": e.data.get("note"),
                }));
            }
        }

        let missing = m.values("missingTest", artifact_id);
        let pros = m.values("backs", artifact_id);
        let cons = m.values("rebuts", artifact_id);
        let state = if m.has(&["mixedEvidence", artifact_id]) {
            "CONFLICT"
        } else if m.has(&["againstEvidence", artifact_id]) {
            "FAILED"
        } else if m.has(&["hold", artifact_id]) {
            "INCOMPLETE"
        } else {
            "SATISFIED"
        };

        let retired_roots: BTreeMap<String, String> = self
            .retired
            .iter()
            .filter(|((t, _), _)| t == task)
            .map(|((_, r), e)| (r.clone(), e.id.clone()))
            .collect();

        let mut goals: Vec<Atom> = [
            "invalid",
            "hold",
            "corroborated",
            "independentWitnesses",
            "mixedEvidence",
            "againstEvidence",
            "support",
            "objection",
        ]
        .iter()
        .map(|p| vec![(*p).into(), artifact_id.into()])
        .collect();
        for s in &missing {
            goals.push(vec!["missingTest".into(), artifact_id.into(), s.clone()]);
        }
        for s in policy.slots.keys() {
            goals.push(vec!["passed".into(), artifact_id.into(), s.clone()]);
        }
        for atom in m
            .facts_of("backs")
            .iter()
            .chain(m.facts_of("rebuts").iter())
        {
            if atom.get(1).map(String::as_str) == Some(artifact_id) {
                goals.push(atom.clone());
            }
        }

        if self.fact_schema.contains_key(task) {
            for predicate in ["measured", "missingReading", "disagreement"] {
                goals.extend(
                    m.facts_of(predicate)
                        .iter()
                        .filter(|a| a[1] == artifact_id)
                        .cloned(),
                );
            }
        }
        let mut summary = json!({
            "kind": policy.kind,
            "state": state,
            "missing_tests": missing,
            "support_roots": pros,
            "refute_roots": cons,
            "primary": primary_items,
            "copies": copies,
            "retired_roots": retired_roots,
            "signers": policy.signers,
            "proof": m.explain(&goals),
        });
        if world.delegations.is_some() && policy.kind == PolicyKind::Research {
            summary["support_principals"] = json!(m.values("supporter", artifact_id));
        }
        if self.fact_schema.contains_key(task) {
            summary["disputed_fields"] = json!(m.values("disagreement", artifact_id));
            summary["missing_readings"] = json!(m.values("missingReading", artifact_id));
            if world.is_usable_record(artifact_id) {
                summary["verified_facts"] =
                    world.required_claims([artifact_id])[artifact_id].clone();
            }
        }
        Some(summary)
    }
}
