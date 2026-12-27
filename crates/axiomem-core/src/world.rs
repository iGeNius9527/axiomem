use std::collections::{BTreeMap, BTreeSet};

use axiomem_ontology::{sha256_hex_bytes, Atom, Model};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::assurance::EvidenceState;
use crate::error::{require, AxiomemError};
use crate::schema::{
    check_id, check_text, get_str, is_policy_op, parse_adoptions, parse_inputs, required_fields,
    Event, PolicyKind, Role, TaskPolicy, TaskSpec, CONTENT_LIMIT, DEFAULT_TEXT_LIMIT, GOAL_LIMIT,
    MAX_TASKS,
};

/// Live lifecycle status of a scoped cross-task / cross-branch adoption link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdoptionStatus {
    Active,
    Superseded,
    NeedsReview,
    StaleBasis,
}

impl AdoptionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Superseded => "superseded",
            Self::NeedsReview => "needs_review",
            Self::StaleBasis => "stale_basis",
        }
    }
}

/// Stable scoped adoption link keyed by `(task, finding, purpose)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdoptionLink {
    pub task: String,
    pub source_task: String,
    pub finding: String,
    pub purpose: String,
    pub adopted_by: String,
    pub adopted_at_seq: usize,
    pub event_id: String,
}

/// Projected world state at logical horizon `(at, known)`.
pub struct World {
    pub title: String,
    pub roster: BTreeMap<String, Role>,
    pub tasks: BTreeMap<String, TaskSpec>,
    pub owner: BTreeMap<String, (String, String)>,
    pub offers: BTreeMap<String, Event>,
    pub records: BTreeMap<String, Event>,
    pub focus: BTreeMap<String, String>,
    pub reviews: BTreeMap<String, Event>,
    pub removed: BTreeMap<String, String>,
    pub adoptions: BTreeMap<(String, String, String), AdoptionLink>,
    pub history: Vec<Event>,
    pub evidence: EvidenceState,
    pub model: Model,
    pub(crate) archive: std::sync::OnceLock<crate::audit::ArchiveIndex>,
    pub(crate) delegations: Option<BTreeMap<String, String>>,
    has_policies: bool,
}

impl World {
    /// Materializes a [`World`] from the work prefix `events` and optional
    /// retroactive corrections `corrected_by`.
    pub fn build(
        title: String,
        roster: BTreeMap<String, Role>,
        events: &[Event],
        corrected_by: &[Event],
        policies: Option<&BTreeMap<String, TaskPolicy>>,
    ) -> Result<Self, AxiomemError> {
        Self::build_context(title, roster, events, corrected_by, policies, None, None)
    }

    /// Build a projection with the identity rules of its immutable project.
    pub fn from_project(
        config: &crate::ProjectConfig,
        events: &[Event],
        corrected_by: &[Event],
    ) -> Result<Self, AxiomemError> {
        Self::build_context(
            config.title.clone(),
            config.roster.clone(),
            events,
            corrected_by,
            config.policies.as_ref(),
            config.delegations.as_ref(),
            config.fact_schema.as_ref(),
        )
    }

    fn rules(&self) -> &'static axiomem_ontology::Rules {
        crate::schema::project_rules(
            self.has_policies,
            self.delegations.is_some(),
            !self.evidence.fact_schema.is_empty(),
        )
    }

    fn build_context(
        title: String,
        roster: BTreeMap<String, Role>,
        events: &[Event],
        corrected_by: &[Event],
        policies: Option<&BTreeMap<String, TaskPolicy>>,
        delegations: Option<&BTreeMap<String, String>>,
        fact_schema: Option<&crate::FactSchema>,
    ) -> Result<Self, AxiomemError> {
        let empty_policies = BTreeMap::new();
        let pol_ref = policies.unwrap_or(&empty_policies);
        let has_policies = policies.is_some();

        let mut world = Self {
            title,
            roster,
            tasks: BTreeMap::new(),
            owner: BTreeMap::new(),
            offers: BTreeMap::new(),
            records: BTreeMap::new(),
            focus: BTreeMap::new(),
            reviews: BTreeMap::new(),
            removed: BTreeMap::new(),
            adoptions: BTreeMap::new(),
            history: events.to_vec(),
            evidence: EvidenceState::build(pol_ref, events, corrected_by),
            model: Model::default(),
            archive: Default::default(),
            delegations: delegations.cloned(),
            has_policies,
        };

        if let Some(schema) = fact_schema {
            world.evidence.fact_schema.clone_from(schema);
        }
        for e in events {
            world.apply_event(e);
        }

        // Late withdrawals may retract an existing review in this snapshot without importing later work.
        for e in corrected_by {
            if e.op == "withdraw" {
                if let Some(review_id) = e.data.get("review").and_then(Value::as_str) {
                    if world.reviews.contains_key(review_id) {
                        world.removed.insert(review_id.to_string(), e.id.clone());
                    }
                }
            }
        }

        let rules = world.rules();
        let facts = world.emit_facts();
        world.model = rules.run(facts)?;
        Ok(world)
    }

    fn apply_event(&mut self, e: &Event) {
        let Some(d) = e.data.as_object() else {
            return;
        };
        match e.op.as_str() {
            "plan" => {
                if let Some(items) = d.get("tasks").and_then(Value::as_array) {
                    for item in items {
                        if let Ok(mut spec) =
                            serde_json::from_value::<PartialTaskSpec>(item.clone())
                        {
                            self.tasks.insert(
                                spec.id.clone(),
                                TaskSpec {
                                    id: spec.id,
                                    goal: spec.goal,
                                    criteria: spec.criteria,
                                    requires: std::mem::take(&mut spec.requires),
                                    plan_id: e.id.clone(),
                                },
                            );
                        }
                    }
                }
            }
            "assign" | "takeover" | "accept" => {
                if let Some(task) = d.get("task").and_then(Value::as_str) {
                    let target = if e.op == "accept" {
                        e.actor.as_str()
                    } else {
                        d.get("to").and_then(Value::as_str).unwrap_or("")
                    };
                    self.owner
                        .insert(task.to_string(), (target.to_string(), e.id.clone()));
                    self.offers.remove(task);
                }
            }
            "offer" => {
                if let Some(task) = d.get("task").and_then(Value::as_str) {
                    self.offers.insert(task.to_string(), e.clone());
                }
            }
            "cancel" => {
                if let Some(task) = d.get("task").and_then(Value::as_str) {
                    self.offers.remove(task);
                }
            }
            "checkpoint" | "submit" => {
                if let Some(task) = d.get("task").and_then(Value::as_str) {
                    self.records.insert(e.id.clone(), e.clone());
                    self.focus.insert(task.to_string(), e.id.clone());
                }
            }
            "review" => {
                self.reviews.insert(e.id.clone(), e.clone());
            }
            "withdraw" => {
                if let Some(review_id) = d.get("review").and_then(Value::as_str) {
                    self.removed.insert(review_id.to_string(), e.id.clone());
                }
            }
            "reopen" => {
                if let Some(task) = d.get("task").and_then(Value::as_str) {
                    self.focus.remove(task);
                    self.offers.remove(task);
                }
            }
            "adopt" => {
                if let (Some(task), Some(src), Some(finding), Some(purpose)) = (
                    d.get("task").and_then(Value::as_str),
                    d.get("source_task").and_then(Value::as_str),
                    d.get("finding").and_then(Value::as_str),
                    d.get("purpose").and_then(Value::as_str),
                ) {
                    let key = (task.to_string(), finding.to_string(), purpose.to_string());
                    self.adoptions.insert(
                        key,
                        AdoptionLink {
                            task: task.to_string(),
                            source_task: src.to_string(),
                            finding: finding.to_string(),
                            purpose: purpose.to_string(),
                            adopted_by: e.actor.clone(),
                            adopted_at_seq: e.seq,
                            event_id: e.id.clone(),
                        },
                    );
                }
            }
            _ => {}
        }
    }

    /// Returns all record IDs consumed by a record event (`inputs` values plus `adoptions`).
    pub fn consumed_ids(&self, record_event: &Event) -> Vec<String> {
        let mut deps = Vec::new();
        if let Some(d) = record_event.data.as_object() {
            if let Some(inputs) = d.get("inputs").and_then(Value::as_object) {
                for v in inputs.values() {
                    if let Some(id) = v.as_str() {
                        deps.push(id.to_string());
                    }
                }
            }
            if let Some(adopts) = d.get("adoptions").and_then(Value::as_array) {
                for v in adopts {
                    if let Some(id) = v.as_str() {
                        deps.push(id.to_string());
                    }
                }
            }
        }
        deps
    }

    fn emit_facts(&self) -> Vec<(Atom, String)> {
        let mut out = Vec::new();
        for (task_id, item) in &self.tasks {
            out.push((vec!["task".into(), task_id.clone()], item.plan_id.clone()));
            for dep in &item.requires {
                out.push((
                    vec!["requires".into(), task_id.clone(), dep.clone()],
                    item.plan_id.clone(),
                ));
            }
        }
        for (task_id, (agent, ev_id)) in &self.owner {
            out.push((
                vec!["assigned".into(), task_id.clone(), agent.clone()],
                ev_id.clone(),
            ));
        }
        for (task_id, e) in &self.offers {
            let to = e.data.get("to").and_then(Value::as_str).unwrap_or("");
            out.push((
                vec!["offered".into(), task_id.clone(), to.to_string()],
                e.id.clone(),
            ));
        }
        for (rec_id, e) in &self.records {
            let task = e.data.get("task").and_then(Value::as_str).unwrap_or("");
            out.push((
                vec!["author".into(), rec_id.clone(), e.actor.clone()],
                rec_id.clone(),
            ));
            if e.op == "submit" {
                out.push((vec!["artifact".into(), rec_id.clone()], rec_id.clone()));
            }
            if self.focus.get(task).map(String::as_str) == Some(rec_id.as_str()) {
                let pred = if e.op == "submit" { "current" } else { "draft" };
                out.push((
                    vec![pred.into(), task.to_string(), rec_id.clone()],
                    rec_id.clone(),
                ));
            }
            for dep in self.consumed_ids(e) {
                out.push((vec!["uses".into(), rec_id.clone(), dep], rec_id.clone()));
            }
        }
        self.evidence.emit_facts(self, &mut out);
        self.team_facts(&mut out);
        self.observation_facts(&mut out);
        for (rev_id, e) in &self.reviews {
            if !self.removed.contains_key(rev_id) && !self.evidence.obsolete_vote(e) {
                let verdict = e.data.get("verdict").and_then(Value::as_str).unwrap_or("");
                let artifact = e.data.get("artifact").and_then(Value::as_str).unwrap_or("");
                let pred = if verdict == "approve" {
                    "endorses"
                } else {
                    "opposes"
                };
                out.push((
                    vec![pred.into(), artifact.to_string(), e.actor.clone()],
                    rev_id.clone(),
                ));
            }
        }
        out
    }

    /// Computes live [`AdoptionStatus`] for a stored scoped adoption link.
    pub fn adoption_status(&self, link: &AdoptionLink) -> AdoptionStatus {
        if self.focus.get(&link.source_task).map(String::as_str) != Some(link.finding.as_str()) {
            return AdoptionStatus::Superseded;
        }
        if self.model.has(&["invalid", &link.finding]) {
            return AdoptionStatus::NeedsReview;
        }
        if self
            .evidence
            .changes
            .get(&link.finding)
            .is_some_and(|c| c.seq > link.adopted_at_seq)
        {
            return AdoptionStatus::StaleBasis;
        }
        AdoptionStatus::Active
    }

    /// A finding is consumable only through a live link on this destination.
    /// A new approval of the source alone cannot refresh a changed basis.
    pub fn active_adoptions<'a>(&'a self, task: &'a str) -> impl Iterator<Item = &'a AdoptionLink> {
        self.adoptions.values().filter(move |link| {
            link.task == task && self.adoption_status(link) == AdoptionStatus::Active
        })
    }

    fn can_consume_adoption(&self, task: &str, finding: &str) -> bool {
        self.active_adoptions(task)
            .any(|link| link.finding == finding)
    }

    fn task_adoptions(&self, task: &str) -> Vec<Value> {
        self.adoptions
            .values()
            .filter(|link| link.task == task)
            .map(|link| {
                let status = self.adoption_status(link);
                let mut row = json!({
                    "source_task": link.source_task,
                    "finding": link.finding,
                    "purpose": link.purpose,
                    "adopted_by": link.adopted_by,
                    "adopted_at_seq": link.adopted_at_seq,
                    "event_id": link.event_id,
                    "status": status,
                });
                if self.delegations.is_some() && status == AdoptionStatus::Active {
                    row["basis"] = json!(self.required_basis([link.finding.as_str()]));
                    if !self.evidence.fact_schema.is_empty() {
                        row["claims"] = self.required_claims([link.finding.as_str()]);
                    }
                }
                row
            })
            .collect()
    }

    /// Current checkpoint or submission whose own inputs have not gone stale.
    /// A fresh submission may still be awaiting evidence, rejected or disputed.
    pub fn is_fresh_record(&self, task: &str, id: &str) -> bool {
        self.focus.get(task).is_some_and(|current| current == id) && !self.model.has(&["stale", id])
    }

    /// The last reopening explains a missing focus until new work replaces it.
    pub fn active_reopen(&self, task: &str) -> Option<&Event> {
        if self.focus.contains_key(task) {
            return None;
        }
        self.history
            .iter()
            .rev()
            .find(|e| e.op == "reopen" && e.data.get("task").and_then(Value::as_str) == Some(task))
    }

    /// True only for published, valid artifacts, never for drafts.
    pub fn is_usable_record(&self, id: &str) -> bool {
        self.model.has(&["published", id])
            && !self.model.has(&["invalid", id])
            && !self.model.has(&["stale", id])
    }

    /// Computes required upstream inputs (`task -> currently usable focus record ID`).
    pub fn required_inputs(&self, task: &str) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        if let Some(spec) = self.tasks.get(task) {
            for dep in &spec.requires {
                if self.model.has(&["done", dep]) {
                    if let Some(rec) = self.focus.get(dep) {
                        out.insert(dep.clone(), rec.clone());
                    }
                }
            }
        }
        out
    }

    /// Derives the human-readable state label of a task.
    pub fn state(&self, task: &str) -> &'static str {
        let m = &self.model;
        let v = self.focus.get(task).map(String::as_str);
        if self.offers.contains_key(task) {
            return if !m.has(&["blocked", task]) {
                "OFFERED"
            } else {
                "BLOCKED"
            };
        }
        if m.has(&["done", task]) {
            return "DONE";
        }
        if m.has(&["blocked", task]) {
            return "BLOCKED";
        }
        if !self.owner.contains_key(task) {
            return "UNASSIGNED";
        }
        let Some(rec) = v else {
            return "READY";
        };
        if m.has(&["stale", rec]) {
            return "RECHECK";
        }
        if m.has(&["conflict", rec]) {
            return "CONFLICT";
        }
        if m.has(&["againstEvidence", rec]) {
            return "REWORK";
        }
        if m.has(&["hold", rec]) && !m.has(&["objection", rec]) {
            return "EVIDENCE";
        }
        if m.has(&["objection", rec]) {
            return "REWORK";
        }
        if m.has(&["needsReview", task]) {
            return "REVIEW";
        }
        "RUNNING"
    }

    fn validate_plan(&self, items: &[Value]) -> Result<(), AxiomemError> {
        require(
            !items.is_empty() && self.tasks.len() + items.len() <= MAX_TASKS,
            format!("plan must include 1..={MAX_TASKS} total tasks"),
        )?;
        let mut graph: BTreeMap<String, Vec<String>> = self
            .tasks
            .iter()
            .map(|(k, v)| (k.clone(), v.requires.clone()))
            .collect();

        for item in items {
            let obj = item
                .as_object()
                .ok_or_else(|| AxiomemError::Rejected("each task must be a JSON object".into()))?;
            let keys: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
            let expected: BTreeSet<&str> =
                ["id", "goal", "criteria", "requires"].into_iter().collect();
            require(
                keys == expected,
                "each task requires exact fields: id, goal, criteria, requires",
            )?;
            let id = check_id(get_str(obj, "id")?)?;
            check_text(get_str(obj, "goal")?, GOAL_LIMIT)?;
            check_text(get_str(obj, "criteria")?, DEFAULT_TEXT_LIMIT)?;
            require(
                !graph.contains_key(id),
                format!("task ID '{id}' already exists"),
            )?;
            let deps_val = obj
                .get("requires")
                .and_then(Value::as_array)
                .ok_or_else(|| AxiomemError::Rejected("task 'requires' must be an array".into()))?;
            let mut deps = Vec::with_capacity(deps_val.len());
            let mut seen = BTreeSet::new();
            for dep in deps_val {
                let dep_id = dep.as_str().ok_or_else(|| {
                    AxiomemError::Rejected("dependency must be a string ID".into())
                })?;
                check_id(dep_id)?;
                require(
                    seen.insert(dep_id),
                    format!("duplicate dependency '{dep_id}' on task '{id}'"),
                )?;
                deps.push(dep_id.to_string());
            }
            graph.insert(id.to_string(), deps);
        }

        // Topological sort to reject cycles and undefined dependencies.
        let mut resolved: BTreeSet<String> = BTreeSet::new();
        while !graph.is_empty() {
            let ready: Vec<String> = graph
                .iter()
                .filter(|(_, deps)| deps.iter().all(|d| resolved.contains(d)))
                .map(|(t, _)| t.clone())
                .collect();
            require(
                !ready.is_empty(),
                "plan contains cyclic or undefined task dependencies",
            )?;
            for t in ready {
                graph.remove(&t);
                resolved.insert(t);
            }
        }
        Ok(())
    }

    /// Strictly validates an incoming command against role, schema, and ontology rules.
    pub fn validate(&self, actor: &str, op: &str, data: &Value) -> Result<(), AxiomemError> {
        let role = self
            .roster
            .get(actor)
            .copied()
            .ok_or_else(|| AxiomemError::Rejected(format!("unauthorized actor '{actor}'")))?;
        require(
            role.allows(op),
            format!(
                "role '{}' is not permitted to perform '{op}'",
                role.as_str()
            ),
        )?;
        if is_policy_op(op) && !self.has_policies {
            return Err(AxiomemError::Rejected(
                "domain evidence operations require a policy-configured project".into(),
            ));
        }
        crate::schema::check_payload_keys(op, data)?;
        let d = data.as_object().expect("check_payload_keys ensured object");

        if op == "plan" {
            let tasks = d
                .get("tasks")
                .and_then(Value::as_array)
                .ok_or_else(|| AxiomemError::Rejected("field 'tasks' must be an array".into()))?;
            return self.validate_plan(tasks);
        }

        let task = check_id(get_str(d, "task")?)?;
        require(
            self.tasks.contains_key(task),
            format!("unknown task '{task}'"),
        )?;
        let owner = self.owner.get(task).map(|(o, _)| o.as_str());
        let focus = self.focus.get(task).map(String::as_str);
        let offer = self.offers.get(task);
        let m = &self.model;

        if d.contains_key("reason") {
            check_text(get_str(d, "reason")?, DEFAULT_TEXT_LIMIT)?;
        }
        if d.contains_key("to") {
            let to = check_id(get_str(d, "to")?)?;
            require(
                Some(to) != owner && self.roster.get(to) == Some(&Role::Worker),
                "target assignee must be a different worker",
            )?;
            self.check_independence(task, to)?;
        }

        if is_policy_op(op) {
            if op == "attest" {
                self.check_observation(task, data)?;
                let artifact = get_str(d, "artifact")?;
                require(
                    !m.has(&["ownWork", artifact, actor]),
                    "an author's principal cannot supply independent evidence for their own artifact",
                )?;
            }
            return self.evidence.validate(self, actor, op, d);
        }

        match op {
            "assign" => {
                require(
                    owner.is_none(),
                    "task already assigned; use handoff (offer/accept) or lead takeover",
                )?;
            }
            "takeover" => {
                require(
                    owner.is_some() && !m.has(&["done", task]) && !m.has(&["needsReview", task]),
                    "task cannot be taken over in its current state",
                )?;
            }
            "checkpoint" | "submit" => {
                require(
                    m.has(&["canWork", task, actor]),
                    "cannot write: not current owner, upstream blocked, handoff frozen, done, or awaiting review",
                )?;
                let inputs = parse_inputs(d)?;
                require(
                    inputs == self.required_inputs(task),
                    "input version mismatch; re-read resume.required_inputs and revalidate",
                )?;
                let adopted_refs = parse_adoptions(d)?;
                for finding_id in &adopted_refs {
                    require(
                        self.can_consume_adoption(task, finding_id),
                        format!(
                            "finding '{finding_id}' does not have an active adoption link on task '{task}'"
                        ),
                    )?;
                }
                let consumed = || inputs.values().chain(&adopted_refs).map(String::as_str);
                self.check_basis(d.get("basis"), consumed())?;
                self.check_claims(d.get("claims"), consumed())?;
                check_text(get_str(d, "content")?, CONTENT_LIMIT)?;
                if op == "checkpoint" {
                    check_text(get_str(d, "progress")?, DEFAULT_TEXT_LIMIT)?;
                    check_text(get_str(d, "next_step")?, DEFAULT_TEXT_LIMIT)?;
                } else {
                    check_text(get_str(d, "summary")?, DEFAULT_TEXT_LIMIT)?;
                }
            }
            "offer" => {
                let cp = check_id(get_str(d, "checkpoint")?)?;
                let ok = m.has(&["canWork", task, actor])
                    && focus == Some(cp)
                    && m.has(&["draft", task, cp])
                    && self.records.get(cp).is_some_and(|r| r.actor == actor)
                    && !m.has(&["stale", cp]);
                require(
                    ok,
                    "handoff offer requires your latest non-stale checkpoint on this task",
                )?;
            }
            "accept" | "cancel" => {
                let offer_id = check_id(get_str(d, "offer")?)?;
                let hand = offer.filter(|h| h.id == offer_id).ok_or_else(|| {
                    AxiomemError::Rejected("handoff offer is invalid or expired".into())
                })?;
                if op == "accept" {
                    require(
                        m.has(&["canAccept", task, actor]),
                        "not eligible to accept handoff or upstream dependency invalidated",
                    )?;
                } else {
                    let recipient = hand.data.get("to").and_then(Value::as_str);
                    require(
                        owner == Some(actor) || role == Role::Lead || recipient == Some(actor),
                        "only the current owner, recipient, or lead may cancel this handoff",
                    )?;
                }
            }
            "adopt" => {
                let src_task = check_id(get_str(d, "source_task")?)?;
                let finding = check_id(get_str(d, "finding")?)?;
                check_text(get_str(d, "purpose")?, DEFAULT_TEXT_LIMIT)?;
                require(
                    self.tasks.contains_key(src_task) && src_task != task,
                    "source_task must be a different existing task",
                )?;
                if role == Role::Worker {
                    require(
                        m.has(&["canWork", task, actor]),
                        "worker may only adopt findings into a task where canWork holds",
                    )?;
                }
                let src_rec = self.records.get(finding).ok_or_else(|| {
                    AxiomemError::Rejected(format!("finding record '{finding}' does not exist"))
                })?;
                require(
                    src_rec.data.get("task").and_then(Value::as_str) == Some(src_task),
                    format!("finding '{finding}' does not belong to source task '{src_task}'"),
                )?;
                require(
                    self.is_usable_record(finding),
                    format!("finding '{finding}' is not currently usable (must be published, valid, and non-stale)"),
                )?;
            }
            "review" => {
                let artifact = check_id(get_str(d, "artifact")?)?;
                let verdict = get_str(d, "verdict")?;
                if let Some(policy) = self.evidence.policies.get(task) {
                    require(
                        policy.signers.iter().any(|s| s == actor),
                        "evidence providers cannot substitute for designated independent signers",
                    )?;
                    if self.evidence.fact_schema.contains_key(task) && verdict == "approve" {
                        require(!m.has(&["hold", artifact]) && !m.has(&["againstEvidence",artifact]),
                            "approval requires complete, consistent observations and satisfied evidence policy")?;
                    } else if policy.kind == crate::schema::PolicyKind::Research
                        && verdict == "approve"
                    {
                        require(
                            !m.has(&["hold", artifact]) && !m.has(&["againstEvidence", artifact]),
                            if self.delegations.is_some() {
                                "research approval requires two independent roots, two distinct provider principals and zero counterevidence"
                            } else {
                                "research approval requires at least 2 independent supporting roots and zero counterevidence"
                            },
                        )?;
                    }
                }
                require(
                    focus == Some(artifact)
                        && m.has(&["current", task, artifact])
                        && !m.has(&["stale", artifact]),
                    "review target is not the current non-stale submission",
                )?;
                require(
                    matches!(verdict, "approve" | "reject"),
                    "review verdict must be 'approve' or 'reject'",
                )?;
                require(
                    self.independent_reviewer(task, actor)
                        && !m.has(&["author", artifact, actor])
                        && !m.has(&["endorses", artifact, actor])
                        && !m.has(&["opposes", artifact, actor]),
                    "self-review and duplicate votes are forbidden, including through another account of the same principal",
                )?;
            }
            "withdraw" => {
                let rev_id = check_id(get_str(d, "review")?)?;
                let vote = self
                    .reviews
                    .get(rev_id)
                    .ok_or_else(|| AxiomemError::Rejected(format!("unknown review '{rev_id}'")))?;
                require(
                    vote.actor == actor
                        && vote.data.get("task").and_then(Value::as_str) == Some(task)
                        && !self.removed.contains_key(rev_id),
                    "can only withdraw your own active review on this task",
                )?;
            }
            "reopen" => {
                require(
                    focus.is_some_and(|v| m.has(&["current", task, v])),
                    "can only reopen a task with a current submitted artifact",
                )?;
            }
            _ => return Err(AxiomemError::Rejected(format!("unknown operation '{op}'"))),
        }

        Ok(())
    }

    /// Computes domain-evidence actions available to `actor` on policy task `task`.
    pub fn actions_for(&self, actor: &str, task: &str) -> Vec<&'static str> {
        let Some(policy) = self.evidence.policies.get(task) else {
            return Vec::new();
        };
        let Some(v) = self.focus.get(task).map(String::as_str) else {
            return Vec::new();
        };
        let m = &self.model;
        if !self.independent_reviewer(task, actor)
            || !m.has(&["current", task, v])
            || m.has(&["stale", v])
        {
            return Vec::new();
        }
        if policy.signers.iter().any(|s| s == actor) {
            if !m.has(&["endorses", v, actor]) && !m.has(&["opposes", v, actor]) {
                if m.has(&["againstEvidence", v]) || m.has(&["mixedEvidence", v]) {
                    return vec!["investigate"];
                }
                let early_release = policy.kind == PolicyKind::Release
                    && !self.evidence.fact_schema.contains_key(task);
                if early_release || !m.has(&["hold", v]) {
                    return vec!["review"];
                }
            }
            return Vec::new();
        }
        if m.has(&["mixedEvidence", v]) || m.has(&["againstEvidence", v]) {
            let is_provider = policy
                .slots
                .values()
                .any(|s| s.actors.iter().any(|a| a == actor));
            return if is_provider {
                vec!["investigate"]
            } else {
                Vec::new()
            };
        }
        if !m.has(&["hold", v]) {
            return Vec::new();
        }
        for (slot_id, slot) in &policy.slots {
            if !slot.actors.iter().any(|a| a == actor) {
                continue;
            }
            if m.has(&["missingReading", v, slot_id])
                && !slot.root.as_ref().is_some_and(|root| {
                    self.evidence
                        .retired
                        .contains_key(&(task.to_owned(), root.clone()))
                })
            {
                return vec!["attest"];
            }
            match policy.kind {
                crate::schema::PolicyKind::Release if m.has(&["missingTest", v, slot_id]) => {
                    return vec!["attest"];
                }
                crate::schema::PolicyKind::Research => {
                    if let Some(ref root) = slot.root {
                        let adds_person = self.principal(actor).is_some_and(|person| {
                            !m.has(&["independentWitnesses", v])
                                && !m.has(&["supporter", v, person])
                        });
                        if !self
                            .evidence
                            .retired
                            .contains_key(&(task.to_string(), root.clone()))
                            && (!m.has(&["backs", v, root]) || adds_person)
                        {
                            return vec!["attest"];
                        }
                    }
                }
                _ => {}
            }
        }
        Vec::new()
    }

    /// Describes a single record without its bulky `content` body.
    pub fn describe_record(&self, id: &str) -> Option<Value> {
        let e = self.records.get(id)?;
        let d = e.data.as_object()?;
        let task = d.get("task").and_then(Value::as_str).unwrap_or("");
        let content = d.get("content").and_then(Value::as_str).unwrap_or("");
        let summary = if e.op == "checkpoint" {
            d.get("progress")
        } else {
            d.get("summary")
        };
        let adoptions = d.get("adoptions").cloned().unwrap_or_else(|| json!([]));
        let mut description = json!({
            "id": id,
            "task": task,
            "by": e.actor,
            "kind": e.op,
            "summary": summary,
            "next_step": d.get("next_step"),
            "sha256": sha256_hex_bytes(content.as_bytes()),
            "inputs": d.get("inputs"),
            "adoptions": adoptions,
            "stale": self.model.has(&["stale", id]),
            "usable": self.is_usable_record(id),
            "current": self.focus.get(task).map(String::as_str) == Some(id),
            "assurance": self.evidence.status(self, id),
        });
        if let Some(identity) = self.identity(&e.actor) {
            description["identity"] = identity;
            description["basis"] = e.data.get("basis").cloned().unwrap_or_else(|| json!({}));
        }
        if let Some(claims) = e.data.get("claims") {
            description["claims"] = claims.clone();
            let goals = self
                .model
                .facts_of("supportedClaim")
                .iter()
                .filter(|a| a[1] == id)
                .cloned()
                .collect::<Vec<_>>();
            description["claim_proof"] = json!(self.model.explain(&goals));
        }
        Some(description)
    }

    /// Builds the `contract` payload describing roles, allowed operations, and ontology identity.
    pub fn contract(&self, actor: &str) -> Value {
        let role = self.roster[actor];
        let mut allowed: BTreeMap<&str, &[&str]> = BTreeMap::new();
        for &op in role.allowed_ops() {
            if !is_policy_op(op) || self.has_policies {
                if let Some(fields) = required_fields(op) {
                    allowed.insert(op, fields);
                }
            }
        }
        let rules = self.rules();
        let mut contract = json!({
            "title": self.title,
            "roster": self.roster,
            "role": role,
            "allowed": allowed,
            "policies": self.evidence.policies,
            "ontology": rules.id(),
            "ontology_fingerprint": rules.fingerprint(),
        });
        if let Some(delegations) = &self.delegations {
            contract["delegations"] = json!(delegations);
            contract["identity"] = json!(self.identity(actor));
            contract["basis_required"] = json!(true);
            contract["research_rule"] = json!("Two distinct supporting roots, two distinct provider principals and no active counterevidence.");
            contract["basis_rule"] = json!("For checkpoint and submit, pin all active primary event IDs for each consumed record backed by evidence. Merge resume.required_basis with basis from exactly the consumed adoptions.");
        }
        if !self.evidence.fact_schema.is_empty() {
            contract["fact_schema"] = json!(self.evidence.fact_schema);
            contract["claim_rule"] = json!("Supply declared facts on positive attestations. Checkpoint and submit must match required_claims and claims from exactly the consumed adoptions.");
        }
        contract
    }

    /// Builds the `board` overview payload for `actor`.
    pub fn board(&self, actor: &str) -> Value {
        let role = self.roster[actor];
        let m = &self.model;
        let tasks: Vec<Value> = self
            .tasks
            .values()
            .map(|item| {
                let t = item.id.as_str();
                let owner = self.owner.get(t).map(|(o, _)| o.clone());
                let recipient = self
                    .offers
                    .get(t)
                    .and_then(|e| e.data.get("to").and_then(Value::as_str).map(String::from));
                let reviewer_turn = role == Role::Reviewer
                    && if self.evidence.policies.contains_key(t) {
                        !self.actions_for(actor, t).is_empty()
                    } else {
                        m.has(&["needsReview", t]) && self.independent_reviewer(t, actor)
                    };
                let my_turn = m.has(&["canWork", t, actor])
                    || m.has(&["canAccept", t, actor])
                    || reviewer_turn
                    || (role == Role::Lead && owner.is_none());
                json!({
                    "id": t,
                    "goal": item.goal,
                    "requires": item.requires,
                    "owner": owner,
                    "state": self.state(t),
                    "record": self.focus.get(t),
                    "recipient": recipient,
                    "blocked_by": m.values("blockedBy", t),
                    "my_turn": my_turn,
                })
            })
            .collect();
        json!({
            "project": self.title,
            "tasks": tasks,
        })
    }

    fn task_decision<'a>(
        &'a self,
        actor: &str,
        task: &str,
    ) -> Result<TaskDecision<'a>, AxiomemError> {
        let plan = self
            .tasks
            .get(task)
            .ok_or_else(|| AxiomemError::Rejected(format!("unknown task '{task}'")))?;
        let m = &self.model;
        let v = self.focus.get(task).map(String::as_str);
        let (owner, assignment) = match self.owner.get(task) {
            Some((o, a)) => (Some(o.as_str()), Some(a.as_str())),
            None => (None, None),
        };
        let state = self.state(task);
        let handoff = self.offers.get(task);
        let blocks = m.values("blockedBy", task);
        let parents = m.values("upstream", task);
        let role = self.roster[actor];
        let reviewers: Vec<String> = self
            .roster
            .iter()
            .filter(|(_, &r)| r == Role::Reviewer)
            .map(|(n, _)| n.clone())
            .collect();

        let action = if m.has(&["canAccept", task, actor]) {
            "accept"
        } else if m.has(&["canWork", task, actor]) {
            if state == "RECHECK" {
                "revalidate"
            } else {
                "work"
            }
        } else if role == Role::Lead && owner.is_none() {
            "assign"
        } else if role == Role::Reviewer && self.evidence.policies.contains_key(task) {
            self.actions_for(actor, task)
                .into_iter()
                .next()
                .unwrap_or(if blocks.is_empty() { "observe" } else { "wait" })
        } else if role == Role::Reviewer
            && m.has(&["needsReview", task])
            && self.independent_reviewer(task, actor)
        {
            "review"
        } else if !blocks.is_empty() {
            "wait"
        } else {
            "observe"
        };

        Ok(TaskDecision {
            plan,
            v,
            owner,
            assignment,
            state,
            handoff,
            blocks,
            parents,
            reviewers,
            action,
            req_inputs: self.required_inputs(task),
        })
    }

    /// Compact decision state for team catch-up. Compare the actual versions
    /// and evidence behind a decision even if its display label is unchanged.
    pub(crate) fn sync_state(&self, actor: &str, task: &str) -> Result<Value, AxiomemError> {
        let d = self.task_decision(actor, task)?;
        let mut state = json!({
            "state":d.state,"owner":d.owner,"next_action":d.action,
            "record":d.v,"usable":d.v.is_some_and(|id|self.is_usable_record(id)),
        });
        if let Some(h) = d.handoff {
            state["offer"] = json!({"id":h.id,"to":h.data["to"],"checkpoint":h.data["checkpoint"]});
        }
        if !d.blocks.is_empty() {
            state["blocked_by"] = json!(d.blocks);
        }
        if !d.req_inputs.is_empty() {
            state["required_inputs"] = json!(d.req_inputs);
        }
        let mut basis = BTreeMap::new();
        let mut dependencies: BTreeSet<_> = d.req_inputs.into_values().collect();
        if let Some(id) = d.v {
            dependencies.insert(id.to_string());
            dependencies.extend(self.consumed_ids(&self.records[id]));
            if self.model.has(&["stale", id]) {
                state["stale"] = json!(true);
            }
        }
        let mut links = BTreeMap::new();
        for link in self.adoptions.values().filter(|link| link.task == task) {
            links.insert(&link.event_id, self.adoption_status(link));
            dependencies.insert(link.finding.clone());
        }
        if !links.is_empty() {
            state["adoptions"] = json!(links);
        }
        for id in dependencies {
            if let Some(change) = self.evidence.changes.get(&id) {
                basis.insert(id, &change.id);
            }
        }
        if !basis.is_empty() {
            state["basis_changes"] = json!(basis);
        }
        Ok(state)
    }

    fn blocker_contact(&self, blocker: &str, status: &str, reviewers: &[String]) -> Vec<String> {
        let mut contact: Vec<String> = if matches!(status, "REVIEW" | "CONFLICT") {
            reviewers
                .iter()
                .filter(|id| self.independent_reviewer(blocker, id))
                .cloned()
                .collect()
        } else if let Some((o, _)) = self.owner.get(blocker) {
            vec![o.clone()]
        } else {
            self.roster
                .iter()
                .filter(|(_, &r)| r == Role::Lead)
                .map(|(n, _)| n.clone())
                .collect()
        };
        if self.evidence.policies.contains_key(blocker)
            && matches!(status, "REVIEW" | "CONFLICT" | "EVIDENCE" | "REWORK")
        {
            let active_rev: Vec<String> = reviewers
                .iter()
                .filter(|r| !self.actions_for(r, blocker).is_empty())
                .cloned()
                .collect();
            if !active_rev.is_empty() {
                contact = active_rev;
            }
        }
        contact
    }

    /// Cite events that still explain this blocker. A positive test on a
    /// release cannot explain a missing signature, even if it was the last test.
    fn blocker_details(&self, task: &str) -> (serde_json::Map<String, Value>, Vec<&str>) {
        let mut details = serde_json::Map::new();
        let mut causes = Vec::new();
        let Some(id) = self.focus.get(task) else {
            if let Some(event) = self.active_reopen(task) {
                details.insert("cause".into(), json!({"event": event.id, "op": event.op}));
                causes.push(event.id.as_str());
            }
            return (details, causes);
        };
        details.insert("artifact".into(), json!(id));
        if !self.is_fresh_record(task, id) {
            return (details, causes);
        }

        let mut objections = Vec::new();
        let mut withdrawn = Vec::new();
        let mut needs_new_signature = false;
        let has_support = self.model.has(&["support", id]);
        for (rid, vote) in &self.reviews {
            if vote.data.get("artifact").and_then(Value::as_str) != Some(id) {
                continue;
            }
            let approval = vote.data["verdict"] == "approve";
            if let Some(by) = self.removed.get(rid) {
                if approval && !has_support {
                    withdrawn.push(json!({"review": rid, "by": by}));
                    causes.extend([rid.as_str(), by.as_str()]);
                }
            } else if !approval {
                objections.push(rid);
                causes.push(rid.as_str());
            } else if !has_support && self.evidence.obsolete_vote(vote) {
                needs_new_signature = true;
            }
        }
        if !withdrawn.is_empty() {
            details.insert("withdrawn_reviews".into(), Value::Array(withdrawn));
        }
        if !objections.is_empty() {
            details.insert("objections".into(), json!(objections));
        }
        let negatives: Vec<_> = self
            .evidence
            .active(id)
            .into_iter()
            .filter(|e| matches!(e.data["result"].as_str(), Some("fail" | "refute")))
            .map(|e| e.id.as_str())
            .collect();
        if !negatives.is_empty() {
            causes.extend(&negatives);
            details.insert("counterevidence".into(), json!(negatives));
        }
        if let Some(ch) = self.evidence.changes.get(id).filter(|ch| {
            needs_new_signature
                || negatives.contains(&ch.id.as_str())
                || self.evidence.voided.values().any(|cause| *cause == ch.id)
        }) {
            let mut cause = json!({"event": ch.id, "op": ch.op});
            causes.push(&ch.id);
            for key in ["root", "slot"] {
                if let Some(value) = ch.data[key].as_str() {
                    cause[key] = json!(value);
                    causes.push(value);
                }
            }
            details.insert("cause".into(), cause);
        }
        (details, causes)
    }

    fn record_votes(&self, rec_id: &str) -> Vec<Value> {
        self.reviews
            .iter()
            .filter(|(_, e)| e.data.get("artifact").and_then(Value::as_str) == Some(rec_id))
            .map(|(k, e)| {
                json!({
                    "id": k,
                    "by": e.actor,
                    "verdict": e.data.get("verdict"),
                    "reason": e.data.get("reason"),
                    "withdrawn_by": self.removed.get(k),
                    "outdated": self.evidence.obsolete_vote(e),
                })
            })
            .collect()
    }

    /// Builds the rich `resume` handoff packet for a task.
    pub fn resume(&self, actor: &str, task: &str) -> Result<Value, AxiomemError> {
        let m = &self.model;
        let dec = self.task_decision(actor, task)?;
        let TaskDecision {
            plan,
            v,
            owner,
            assignment,
            state,
            handoff,
            blocks,
            parents,
            reviewers,
            action,
            req_inputs,
        } = dec;

        // Build lineage for task + upstream parents + adopted findings.
        let mut lineage = Vec::new();
        let mut seen_rec_ids = BTreeSet::new();
        let mut task_chain: Vec<&str> = vec![task];
        task_chain.extend(parents.iter().map(String::as_str));
        for t in task_chain {
            if let Some(rec_id) = self.focus.get(t) {
                if seen_rec_ids.insert(rec_id.clone()) {
                    if let Some(mut rec) = self.describe_record(rec_id) {
                        let votes = self.record_votes(rec_id);
                        rec.as_object_mut()
                            .expect("describe_record returns object")
                            .insert("votes".into(), Value::Array(votes));
                        if t == task {
                            rec.as_object_mut()
                                .expect("describe_record returns object")
                                .remove("assurance");
                        }
                        lineage.push(rec);
                    }
                }
            }
        }
        // Include scoped cross-branch adopted findings in lineage as well.
        for link in self.adoptions.values().filter(|link| link.task == task) {
            if seen_rec_ids.insert(link.finding.clone()) {
                if let Some(mut rec) = self.describe_record(&link.finding) {
                    let votes = self.record_votes(&link.finding);
                    rec.as_object_mut()
                        .expect("describe_record returns object")
                        .insert("votes".into(), Value::Array(votes));
                    lineage.push(rec);
                }
            }
        }

        // Compute explicit old/new diff for required inputs and adopted findings.
        let mut diff = Vec::new();
        if let Some(rec_id) = v {
            let rec_ev = &self.records[rec_id];
            if let Some(inputs) = rec_ev.data.get("inputs").and_then(Value::as_object) {
                for (dep_task, old_val) in inputs {
                    if let Some(old_id) = old_val.as_str() {
                        let usable_now = req_inputs.get(dep_task).map(String::as_str);
                        let basis_changed = m.has(&["basisChanged", rec_id, old_id]);
                        if usable_now != Some(old_id) || basis_changed {
                            let mut entry = json!({
                                "task": dep_task,
                                "used": old_id,
                                "usable_now": usable_now,
                            });
                            if basis_changed {
                                entry
                                    .as_object_mut()
                                    .unwrap()
                                    .insert("evidence_changed".into(), Value::Bool(true));
                            }
                            diff.push(entry);
                        }
                    }
                }
            }
            if let Some(adopts) = rec_ev.data.get("adoptions").and_then(Value::as_array) {
                for val in adopts {
                    if let Some(finding_id) = val.as_str() {
                        let src_task = self
                            .records
                            .get(finding_id)
                            .and_then(|e| e.data.get("task").and_then(Value::as_str))
                            .unwrap_or("");
                        let is_usable = self.can_consume_adoption(task, finding_id);
                        let basis_changed = m.has(&["basisChanged", rec_id, finding_id]);
                        if !is_usable || basis_changed {
                            let mut entry = json!({
                                "task": src_task,
                                "used": finding_id,
                                "usable_now": if is_usable { Some(finding_id) } else { None },
                                "kind": "adoption",
                            });
                            if basis_changed {
                                entry
                                    .as_object_mut()
                                    .unwrap()
                                    .insert("evidence_changed".into(), Value::Bool(true));
                            }
                            diff.push(entry);
                        }
                    }
                }
            }
        }

        let mut goals: Vec<Atom> = vec![
            vec!["done".into(), task.into()],
            vec!["canWork".into(), task.into(), actor.into()],
            vec!["canAccept".into(), task.into(), actor.into()],
            vec!["needsReview".into(), task.into()],
        ];
        if let Some(o) = owner {
            goals.push(vec!["assigned".into(), task.into(), o.into()]);
        }
        if let Some(rec_id) = v {
            goals.push(vec!["stale".into(), rec_id.into()]);
            goals.push(vec!["conflict".into(), rec_id.into()]);
            goals.push(vec!["invalid".into(), rec_id.into()]);
            if self.delegations.is_some() {
                if self.roster.get(actor) == Some(&Role::Reviewer) {
                    for predicate in ["ownWork", "alreadyVoted"] {
                        goals.push(vec![predicate.into(), rec_id.into(), actor.into()]);
                    }
                }
                for witness in m.values("lostWitness", rec_id) {
                    goals.push(vec!["lostWitness".into(), rec_id.into(), witness]);
                }
            }
        }
        for b in &blocks {
            goals.push(vec!["blockedBy".into(), task.into(), b.clone()]);
        }
        for x in &parents {
            goals.push(vec!["done".into(), x.clone()]);
            if let Some(k) = self.focus.get(x) {
                goals.push(vec!["invalid".into(), k.clone()]);
                goals.push(vec!["conflict".into(), k.clone()]);
            }
        }

        let mut transfers = Vec::new();
        for e in self.history.iter().rev() {
            let matches_task = e.data.get("task").and_then(Value::as_str) == Some(task);
            if matches_task
                && matches!(
                    e.op.as_str(),
                    "takeover" | "offer" | "accept" | "assign" | "cancel" | "reopen"
                )
            {
                let mut map = e.data.as_object().cloned().unwrap_or_default();
                map.insert("event".into(), Value::String(e.id.clone()));
                map.insert("actor".into(), Value::String(e.actor.clone()));
                map.insert("operation".into(), Value::String(e.op.clone()));
                transfers.push(Value::Object(map));
                if transfers.len() == 4 {
                    break;
                }
            }
        }

        let latest = v.and_then(|id| self.describe_record(id));
        let suggestion: Option<String> = if action == "work"
            && matches!(state, "CONFLICT" | "REWORK")
        {
            Some(
                "Inspect review objections and submit a repaired artifact for independent review."
                    .into(),
            )
        } else if action == "revalidate" {
            Some("Compare used vs. usable_now inputs/evidence, refresh adoptions if needed, and submit a revalidated record.".into())
        } else if action == "work" {
            let next_step = latest
                .as_ref()
                .filter(|r| r.get("kind").and_then(Value::as_str) == Some("checkpoint"))
                .and_then(|r| r.get("next_step").and_then(Value::as_str));
            Some(
                next_step
                    .unwrap_or("Execute according to acceptance criteria and submit the artifact.")
                    .to_string(),
            )
        } else if action == "wait" {
            Some("Wait for blocking upstream tasks to recover, then re-read resume.".into())
        } else if action == "accept" {
            Some(
                if diff.is_empty() {
                    "Verify the handoff offer and input versions, then accept."
                } else {
                    "Upstream inputs changed since checkpoint; accept then immediately revalidate."
                }
                .into(),
            )
        } else if action == "review" {
            Some("Read the current artifact and verify criteria before recording a verdict.".into())
        } else if action == "attest" {
            Some("Read the artifact content & SHA-256 digest, verify the slot, and attest.".into())
        } else if action == "investigate" {
            Some("Inspect conflicting evidence or counterexamples; preserve objections and amend explicitly if needed.".into())
        } else if action == "assign" {
            Some("Assign a worker to this task.".into())
        } else {
            None
        };

        let blockers: Vec<Value> = blocks
            .iter()
            .map(|b| {
                let status = self.state(b);
                let contact = self.blocker_contact(b, status, &reviewers);
                let (mut details, _) = self.blocker_details(b);
                details.insert("task".into(), json!(b));
                details.insert("state".into(), json!(status));
                details.insert("contact".into(), json!(contact));
                Value::Object(details)
            })
            .collect();

        let mut packet = json!({
            "project": self.title,
            "task": plan,
            "policy": self.evidence.policies.get(task),
            "state": state,
            "owner": owner,
            "assignment": assignment,
            "handoff": handoff,
            "transitions": transfers,
            "last_record": latest,
            "required_inputs": req_inputs,
            "adoptions": self.task_adoptions(task),
            "changes": diff,
            "blockers": blockers,
            "evidence": lineage,
            "next_action": action,
            "next_step": suggestion,
            "proof": m.explain(&goals),
        });
        if self.delegations.is_some() {
            packet["identity"] = json!(self.identity(actor));
            if self.roster.get(actor) == Some(&Role::Reviewer) {
                if let Some(rec_id) = v {
                    let restrictions: Vec<_> = ["ownWork", "alreadyVoted"]
                        .into_iter()
                        .filter(|predicate| m.has(&[predicate, rec_id, actor]))
                        .collect();
                    if !restrictions.is_empty() {
                        packet["review_constraints"] = json!(restrictions);
                    }
                }
            }
            packet["required_basis"] =
                json!(self.required_basis(req_inputs.values().map(String::as_str)));
        }
        if !self.evidence.fact_schema.is_empty() {
            packet["required_claims"] =
                self.required_claims(req_inputs.values().map(String::as_str));
        }
        Ok(packet)
    }

    /// Builds a compact causal handoff packet with exact decision parity to [`World::resume`].
    ///
    /// Omits verbose boilerplate and proof DAG expansion while surfacing active
    /// blockers, basis/version diffs, policy assurance gaps, and minimal
    /// Maker's Mark `causal_ids`.
    pub fn resume_brief(&self, actor: &str, task: &str) -> Result<Value, AxiomemError> {
        let m = &self.model;
        let dec = self.task_decision(actor, task)?;
        let TaskDecision {
            plan: _,
            v,
            owner,
            assignment,
            state,
            handoff,
            blocks,
            parents,
            reviewers,
            action,
            req_inputs,
        } = dec;

        let mut out = serde_json::Map::new();
        out.insert("task".into(), json!(task));
        out.insert("state".into(), json!(state));
        out.insert("owner".into(), json!(owner));
        out.insert("next_action".into(), json!(action));
        if self.delegations.is_some() {
            out.insert(
                "required_basis".into(),
                json!(self.required_basis(req_inputs.values().map(String::as_str))),
            );
        }
        if !self.evidence.fact_schema.is_empty() {
            out.insert(
                "required_claims".into(),
                self.required_claims(req_inputs.values().map(String::as_str)),
            );
        }
        if !req_inputs.is_empty() {
            out.insert("required_inputs".into(), json!(req_inputs));
        }
        let links = self.task_adoptions(task);
        if !links.is_empty() {
            out.insert("adoptions".into(), Value::Array(links));
        }

        let mut causal_ids: Vec<String> = Vec::new();
        let push_causal = |ids: &mut Vec<String>, val: &str| {
            if !val.is_empty() && !ids.iter().any(|existing| existing == val) {
                ids.push(val.to_string());
            }
        };

        if let Some(rec_id) = v {
            if let Some(rec_ev) = self.records.get(rec_id) {
                let mut rec_obj = serde_json::Map::new();
                rec_obj.insert("id".into(), json!(rec_id));
                rec_obj.insert("kind".into(), json!(rec_ev.op));
                rec_obj.insert("by".into(), json!(rec_ev.actor));
                if let Some(inputs) = rec_ev.data.get("inputs").and_then(Value::as_object) {
                    if !inputs.is_empty() {
                        rec_obj.insert("inputs".into(), Value::Object(inputs.clone()));
                    }
                }
                if let Some(adopts) = rec_ev.data.get("adoptions").and_then(Value::as_array) {
                    if !adopts.is_empty() {
                        rec_obj.insert("adoptions".into(), Value::Array(adopts.clone()));
                    }
                }
                if m.has(&["stale", rec_id]) {
                    rec_obj.insert("stale".into(), Value::Bool(true));
                } else if rec_ev.op == "checkpoint" {
                    if let Some(ns) = rec_ev.data.get("next_step") {
                        rec_obj.insert("next_step".into(), ns.clone());
                    }
                }
                if action == "attest" {
                    let content = rec_ev
                        .data
                        .get("content")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    rec_obj.insert("sha256".into(), json!(sha256_hex_bytes(content.as_bytes())));
                }
                out.insert("record".into(), Value::Object(rec_obj));
            }
        }

        if let Some(h) = handoff {
            let mut hoff = serde_json::Map::new();
            hoff.insert("offer".into(), json!(h.id));
            hoff.insert("from".into(), json!(h.actor));
            if let Some(to) = h.data.get("to") {
                hoff.insert("to".into(), to.clone());
            }
            if let Some(cp) = h.data.get("checkpoint") {
                hoff.insert("checkpoint".into(), cp.clone());
            }
            out.insert("handoff".into(), Value::Object(hoff));

            push_causal(&mut causal_ids, &h.id);
            if let Some(cp) = h.data.get("checkpoint").and_then(Value::as_str) {
                push_causal(&mut causal_ids, cp);
            }
            if let Some(to) = h.data.get("to").and_then(Value::as_str) {
                push_causal(&mut causal_ids, to);
            }
        } else if let Some(rec_id) = v {
            push_causal(&mut causal_ids, rec_id);
            if let Some(rec_ev) = self.records.get(rec_id) {
                if rec_ev.op == "checkpoint" {
                    push_causal(&mut causal_ids, &rec_ev.actor);
                    for up_rec in req_inputs.values() {
                        push_causal(&mut causal_ids, up_rec);
                    }
                }
            }
        }

        if !blocks.is_empty() {
            let mut satisfied_upstream: BTreeMap<String, String> = BTreeMap::new();
            for x in &parents {
                if m.has(&["done", x]) {
                    if let Some(rec) = self.focus.get(x) {
                        satisfied_upstream.insert(x.clone(), rec.clone());
                    }
                }
            }
            if !satisfied_upstream.is_empty() {
                out.insert("satisfied_upstream".into(), json!(satisfied_upstream));
            }

            let mut blocker_items = Vec::with_capacity(blocks.len());
            for b in &blocks {
                let b_state = self.state(b);
                let contact = self.blocker_contact(b, b_state, &reviewers);
                let mut b_obj = serde_json::Map::new();
                b_obj.insert("task".into(), json!(b));
                b_obj.insert("state".into(), json!(b_state));
                b_obj.insert("waiting_on".into(), json!(contact));

                let (details, causes) = self.blocker_details(b);
                b_obj.extend(details);
                if handoff.is_none() {
                    push_causal(&mut causal_ids, b);
                    if causes.is_empty() {
                        for (up_task, up_rec) in &satisfied_upstream {
                            push_causal(&mut causal_ids, up_task);
                            push_causal(&mut causal_ids, up_rec);
                        }
                    } else {
                        for id in causes {
                            push_causal(&mut causal_ids, id);
                        }
                    }
                }
                blocker_items.push(Value::Object(b_obj));
            }
            out.insert("blockers".into(), Value::Array(blocker_items));
        }

        // Diffs for outdated / basis-changed inputs and scoped adoptions.
        let mut diff_items = Vec::new();
        if let Some(rec_id) = v {
            let rec_ev = &self.records[rec_id];
            if let Some(inputs) = rec_ev.data.get("inputs").and_then(Value::as_object) {
                for (dep_task, old_val) in inputs {
                    if let Some(old_id) = old_val.as_str() {
                        let usable_now = req_inputs.get(dep_task).map(String::as_str);
                        let basis_changed = m.has(&["basisChanged", rec_id, old_id]);
                        if usable_now != Some(old_id) || basis_changed {
                            let mut entry = serde_json::Map::new();
                            entry.insert("task".into(), json!(dep_task));
                            entry.insert("used".into(), json!(old_id));
                            entry.insert("usable_now".into(), json!(usable_now));
                            if handoff.is_none() {
                                push_causal(&mut causal_ids, dep_task);
                                push_causal(&mut causal_ids, old_id);
                                if let Some(un) = usable_now.filter(|&u| u != old_id) {
                                    push_causal(&mut causal_ids, un);
                                }
                            }
                            if basis_changed {
                                entry.insert("evidence_changed".into(), Value::Bool(true));
                                if let Some(ch) = self.evidence.changes.get(old_id) {
                                    entry.insert("changed_by".into(), json!(ch.id));
                                    if handoff.is_none() {
                                        push_causal(&mut causal_ids, &ch.id);
                                    }
                                }
                                if let Some((rev_id, _)) = self
                                    .reviews
                                    .iter()
                                    .filter(|(rid, e)| {
                                        usable_now == Some(old_id)
                                            && e.data.get("artifact").and_then(Value::as_str)
                                                == Some(old_id)
                                            && e.data.get("verdict").and_then(Value::as_str)
                                                == Some("approve")
                                            && !self.removed.contains_key(*rid)
                                            && !self.evidence.obsolete_vote(e)
                                    })
                                    .max_by_key(|(_, e)| e.seq)
                                {
                                    entry.insert("approved_by".into(), json!(rev_id));
                                    if handoff.is_none() {
                                        push_causal(&mut causal_ids, rev_id);
                                    }
                                }
                            }
                            diff_items.push(Value::Object(entry));
                        }
                    }
                }
            }
            if let Some(adopts) = rec_ev.data.get("adoptions").and_then(Value::as_array) {
                for val in adopts {
                    if let Some(finding_id) = val.as_str() {
                        let src_task = self
                            .records
                            .get(finding_id)
                            .and_then(|e| e.data.get("task").and_then(Value::as_str))
                            .unwrap_or("");
                        let is_usable = self.can_consume_adoption(task, finding_id);
                        let basis_changed = m.has(&["basisChanged", rec_id, finding_id]);
                        if !is_usable || basis_changed {
                            let mut entry = serde_json::Map::new();
                            entry.insert("task".into(), json!(src_task));
                            entry.insert("used".into(), json!(finding_id));
                            entry.insert(
                                "usable_now".into(),
                                json!(if is_usable { Some(finding_id) } else { None }),
                            );
                            entry.insert("kind".into(), json!("adoption"));
                            if handoff.is_none() {
                                push_causal(&mut causal_ids, finding_id);
                            }
                            if basis_changed {
                                entry.insert("evidence_changed".into(), Value::Bool(true));
                                if let Some(ch) = self.evidence.changes.get(finding_id) {
                                    entry.insert("changed_by".into(), json!(ch.id));
                                    if handoff.is_none() {
                                        push_causal(&mut causal_ids, &ch.id);
                                    }
                                }
                            }
                            for (rid, e) in &self.reviews {
                                if e.data.get("artifact").and_then(Value::as_str)
                                    == Some(finding_id)
                                {
                                    if let Some(wd_id) = self.removed.get(rid) {
                                        entry.insert("withdrawn_review".into(), json!(rid));
                                        entry.insert("withdrawn_by".into(), json!(wd_id));
                                        if handoff.is_none() {
                                            push_causal(&mut causal_ids, rid);
                                            push_causal(&mut causal_ids, wd_id);
                                        }
                                        break;
                                    }
                                }
                            }
                            diff_items.push(Value::Object(entry));
                        }
                    }
                }
            }
        }
        if !diff_items.is_empty() {
            out.insert("changes".into(), Value::Array(diff_items));
        }

        // Compact policy assurance view for submitted policy-governed artifacts.
        if let (Some(policy), Some(art_id)) = (self.evidence.policies.get(task), v) {
            if self.records.get(art_id).is_some_and(|r| r.op == "submit") {
                let mut a_obj = serde_json::Map::new();
                a_obj.insert("kind".into(), json!(policy.kind));

                let active_reviews: Vec<String> = self
                    .reviews
                    .iter()
                    .filter(|(rid, e)| {
                        e.data.get("artifact").and_then(Value::as_str) == Some(art_id)
                            && !self.removed.contains_key(*rid)
                            && !self.evidence.obsolete_vote(e)
                    })
                    .map(|(rid, _)| rid.clone())
                    .collect();
                if !active_reviews.is_empty() {
                    a_obj.insert("active_reviews".into(), json!(active_reviews));
                    if handoff.is_none() {
                        for rid in &active_reviews {
                            push_causal(&mut causal_ids, rid);
                        }
                    }
                }

                match policy.kind {
                    PolicyKind::Release => {
                        let missing_slots: Vec<Value> = m
                            .values("missingTest", art_id)
                            .into_iter()
                            .map(|slot| {
                                let providers = policy
                                    .slots
                                    .get(&slot)
                                    .map(|s| {
                                        s.actors
                                            .iter()
                                            .filter(|id| self.independent_reviewer(task, id))
                                            .cloned()
                                            .collect::<Vec<_>>()
                                    })
                                    .unwrap_or_default();
                                if handoff.is_none() {
                                    push_causal(&mut causal_ids, &slot);
                                    for p in &providers {
                                        push_causal(&mut causal_ids, p);
                                    }
                                }
                                json!({
                                    "slot": slot,
                                    "providers": providers,
                                })
                            })
                            .collect();
                        if !missing_slots.is_empty() {
                            a_obj.insert("missing_slots".into(), Value::Array(missing_slots));
                        }
                        let failed_slots: Vec<Value> = self
                            .evidence
                            .active(art_id)
                            .into_iter()
                            .filter(|e| {
                                e.data.get("result").and_then(Value::as_str) == Some("fail")
                            })
                            .map(|e| {
                                let slot = e.data.get("slot").and_then(Value::as_str).unwrap_or("");
                                if handoff.is_none() {
                                    push_causal(&mut causal_ids, &e.id);
                                    push_causal(&mut causal_ids, slot);
                                }
                                json!({
                                    "slot": slot,
                                    "event": e.id,
                                    "by": e.actor,
                                })
                            })
                            .collect();
                        if !failed_slots.is_empty() {
                            a_obj.insert("failed_slots".into(), Value::Array(failed_slots));
                        }
                    }
                    PolicyKind::Research => {
                        if self.delegations.is_some() {
                            a_obj.insert(
                                "support_principals".into(),
                                json!(m.values("supporter", art_id)),
                            );
                        }
                        let distinct_support_roots = m.values("backs", art_id);
                        if !distinct_support_roots.is_empty() {
                            a_obj.insert(
                                "distinct_support_roots".into(),
                                json!(distinct_support_roots),
                            );
                        }
                        let active_ev = self.evidence.active(art_id);
                        let active_support: Vec<Value> = active_ev
                            .iter()
                            .filter(|e| {
                                e.data.get("result").and_then(Value::as_str) == Some("support")
                            })
                            .map(|e| {
                                let slot = e.data.get("slot").and_then(Value::as_str).unwrap_or("");
                                let root = policy
                                    .slots
                                    .get(slot)
                                    .and_then(|s| s.root.as_deref())
                                    .unwrap_or("");
                                json!({
                                    "event": e.id,
                                    "slot": slot,
                                    "root": root,
                                })
                            })
                            .collect();
                        if !active_support.is_empty() {
                            a_obj.insert(
                                "active_support".into(),
                                Value::Array(active_support.clone()),
                            );
                        }
                        let active_refute: Vec<Value> = active_ev
                            .iter()
                            .filter(|e| {
                                e.data.get("result").and_then(Value::as_str) == Some("refute")
                            })
                            .map(|e| {
                                let slot = e.data.get("slot").and_then(Value::as_str).unwrap_or("");
                                let root = policy
                                    .slots
                                    .get(slot)
                                    .and_then(|s| s.root.as_deref())
                                    .unwrap_or("");
                                if handoff.is_none() {
                                    push_causal(&mut causal_ids, &e.id);
                                    push_causal(&mut causal_ids, slot);
                                    push_causal(&mut causal_ids, root);
                                }
                                json!({
                                    "event": e.id,
                                    "slot": slot,
                                    "root": root,
                                })
                            })
                            .collect();
                        if !active_refute.is_empty() {
                            a_obj.insert(
                                "active_refute".into(),
                                Value::Array(active_refute.clone()),
                            );
                        }
                        let retired_roots: BTreeMap<String, String> = self
                            .evidence
                            .retired
                            .iter()
                            .filter(|((t, _), _)| t == task)
                            .map(|((_, r), e)| (r.clone(), e.id.clone()))
                            .collect();
                        if !retired_roots.is_empty() {
                            a_obj.insert("retired_roots".into(), json!(retired_roots));
                            if handoff.is_none() {
                                for (root, retire_ev_id) in &retired_roots {
                                    push_causal(&mut causal_ids, retire_ev_id);
                                    push_causal(&mut causal_ids, root);
                                }
                            }
                        }
                        let citation_copies_count = self
                            .evidence
                            .copies
                            .keys()
                            .filter(|cid| {
                                let orig = self.evidence.original(cid);
                                self.evidence
                                    .primary
                                    .get(&orig)
                                    .and_then(|p| p.data.get("artifact"))
                                    .and_then(Value::as_str)
                                    == Some(art_id)
                            })
                            .count();
                        if citation_copies_count > 0 {
                            a_obj.insert(
                                "citation_copies_count".into(),
                                json!(citation_copies_count),
                            );
                        }

                        if handoff.is_none()
                            && state == "EVIDENCE"
                            && active_refute.is_empty()
                            && retired_roots.is_empty()
                        {
                            for root in &distinct_support_roots {
                                push_causal(&mut causal_ids, root);
                            }
                            let mut root_counts: BTreeMap<&str, usize> = BTreeMap::new();
                            for sup in &active_support {
                                if let Some(r) = sup.get("root").and_then(Value::as_str) {
                                    *root_counts.entry(r).or_insert(0) += 1;
                                }
                            }
                            for sup in &active_support {
                                if let Some(ev_id) = sup.get("event").and_then(Value::as_str) {
                                    push_causal(&mut causal_ids, ev_id);
                                }
                                let r = sup.get("root").and_then(Value::as_str).unwrap_or("");
                                if root_counts.get(r).copied().unwrap_or(0) > 1 {
                                    if let Some(slot) = sup.get("slot").and_then(Value::as_str) {
                                        push_causal(&mut causal_ids, slot);
                                    }
                                }
                            }
                        }
                    }
                }
                if self.evidence.fact_schema.contains_key(task) {
                    a_obj.insert(
                        "disputed_fields".into(),
                        json!(m.values("disagreement", art_id)),
                    );
                    a_obj.insert(
                        "missing_readings".into(),
                        json!(m.values("missingReading", art_id)),
                    );
                }
                out.insert("assurance".into(), Value::Object(a_obj));
            }
        }

        if causal_ids.is_empty() {
            push_causal(&mut causal_ids, task);
            if let Some(a_ev) = assignment {
                push_causal(&mut causal_ids, a_ev);
            }
            for up_rec in req_inputs.values() {
                push_causal(&mut causal_ids, up_rec);
            }
        }
        out.insert("causal_ids".into(), json!(causal_ids));

        Ok(Value::Object(out))
    }
}

struct TaskDecision<'a> {
    plan: &'a TaskSpec,
    v: Option<&'a str>,
    owner: Option<&'a str>,
    assignment: Option<&'a str>,
    state: &'static str,
    handoff: Option<&'a Event>,
    blocks: Vec<String>,
    parents: Vec<String>,
    reviewers: Vec<String>,
    action: &'static str,
    req_inputs: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct PartialTaskSpec {
    id: String,
    goal: String,
    criteria: String,
    requires: Vec<String>,
}
