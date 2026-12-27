use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{require, AxiomemError};

pub const DEFAULT_TEXT_LIMIT: usize = 1500;
pub const TITLE_LIMIT: usize = 300;
pub const GOAL_LIMIT: usize = 400;
pub const EVIDENCE_LIMIT: usize = 4096;
pub const CONTENT_LIMIT: usize = 65536;
pub const MAX_TASKS: usize = 128;
pub const MIN_ROSTER: usize = 3;
pub const MAX_ROSTER: usize = 64;
pub const MAX_SLOTS: usize = 32;

/// Host-bound collaboration role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Lead,
    Worker,
    Reviewer,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Lead => "lead",
            Role::Worker => "worker",
            Role::Reviewer => "reviewer",
        }
    }

    pub fn allowed_ops(self) -> &'static [&'static str] {
        match self {
            Role::Lead => &[
                "plan", "assign", "takeover", "cancel", "reopen", "retire", "adopt",
            ],
            Role::Worker => &[
                "checkpoint",
                "offer",
                "accept",
                "cancel",
                "submit",
                "cite",
                "adopt",
            ],
            Role::Reviewer => &["review", "withdraw", "attest", "revoke", "cite"],
        }
    }

    pub fn allows(self, op: &str) -> bool {
        self.allowed_ops().contains(&op)
    }
}

/// High-level memory verb category used by SDKs, CLI, and causal trace views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum MemoryCategory {
    /// Adding new tasks, checkpoints, artifacts, citations, reviews, or initial evidence.
    Insert,
    /// Updating responsibility, handoff lifecycle, or scoped cross-task adoption links.
    Update,
    /// Amending prior evidence, withdrawing reviews, revoking evidence, retiring roots, or reopening tasks.
    Amend,
}

impl MemoryCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryCategory::Insert => "INSERT",
            MemoryCategory::Update => "UPDATE",
            MemoryCategory::Amend => "AMEND",
        }
    }
}

/// Classifies an operation and payload into [`MemoryCategory`].
pub fn classify_operation(op: &str, data: &Value) -> MemoryCategory {
    match op {
        "plan" | "checkpoint" | "submit" | "cite" | "review" => MemoryCategory::Insert,
        "attest" => {
            let replaces = data.get("replaces").unwrap_or(&Value::Null);
            if replaces.is_null() {
                MemoryCategory::Insert
            } else {
                MemoryCategory::Amend
            }
        }
        "assign" | "takeover" | "offer" | "accept" | "cancel" | "adopt" => MemoryCategory::Update,
        "withdraw" | "revoke" | "retire" | "reopen" => MemoryCategory::Amend,
        _ => MemoryCategory::Insert,
    }
}

/// Domain assurance policy kind bound to a task at project creation time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PolicyKind {
    Release,
    Research,
}

/// Evidence slot definition inside a [`TaskPolicy`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SlotConfig {
    pub actors: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
}

/// Immutable per-task domain assurance policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskPolicy {
    pub kind: PolicyKind,
    pub signers: Vec<String>,
    pub slots: BTreeMap<String, SlotConfig>,
}

/// Stored project configuration (`project.config` column in SQLite).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectConfig {
    pub title: String,
    pub roster: BTreeMap<String, Role>,
    pub ontology: String,
    pub format: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policies: Option<BTreeMap<String, TaskPolicy>>,
    /// Explicit agent -> responsible human. Absent for formats 1 and 2.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delegations: Option<BTreeMap<String, String>>,
    /// Optional task -> evidence slot -> named field types.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fact_schema: Option<crate::FactSchema>,
}

impl ProjectConfig {
    pub fn rules(&self) -> &'static axiomem_ontology::Rules {
        project_rules(
            self.policies.is_some(),
            self.delegations.is_some(),
            self.fact_schema.is_some(),
        )
    }
}

pub(crate) fn project_rules(
    policies: bool,
    team: bool,
    observations: bool,
) -> &'static axiomem_ontology::Rules {
    if observations {
        axiomem_ontology::observations_ontology()
    } else if team {
        axiomem_ontology::team_ontology()
    } else if policies {
        axiomem_ontology::extended_ontology()
    } else {
        axiomem_ontology::work_ontology()
    }
}

/// Immutable project event recorded in SQLite `events.payload`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub seq: usize,
    pub id: String,
    pub actor: String,
    pub op: String,
    pub data: Value,
    pub time: String,
}

/// Definition of a planned task inside a `plan` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSpec {
    pub id: String,
    pub goal: String,
    pub criteria: String,
    pub requires: Vec<String>,
    pub plan_id: String,
}

/// Receipt returned after submitting a write command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandReceipt {
    pub id: String,
    pub seq: usize,
    pub head: usize,
    pub duplicate: bool,
    pub category: MemoryCategory,
}

/// Returns true if `op` requires a domain assurance policy.
pub fn is_policy_op(op: &str) -> bool {
    matches!(op, "attest" | "cite" | "retire" | "revoke")
}

/// Returns the required field names for an operation.
pub fn required_fields(op: &str) -> Option<&'static [&'static str]> {
    match op {
        "plan" => Some(&["tasks"]),
        "assign" | "takeover" => Some(&["task", "to", "reason"]),
        "checkpoint" => Some(&["task", "inputs", "progress", "next_step", "content"]),
        "offer" => Some(&["task", "to", "checkpoint", "reason"]),
        "accept" => Some(&["task", "offer"]),
        "cancel" => Some(&["task", "offer", "reason"]),
        "submit" => Some(&["task", "inputs", "summary", "content"]),
        "review" => Some(&["task", "artifact", "verdict", "reason"]),
        "withdraw" => Some(&["task", "review", "reason"]),
        "reopen" => Some(&["task", "reason"]),
        "adopt" => Some(&["task", "source_task", "finding", "purpose"]),
        "attest" => Some(&[
            "task", "artifact", "sha256", "slot", "result", "evidence", "replaces",
        ]),
        "cite" => Some(&["task", "source", "note"]),
        "retire" => Some(&["task", "root", "reason"]),
        "revoke" => Some(&["task", "evidence", "reason"]),
        _ => None,
    }
}

/// Validates that an operation payload object has the expected keys.
///
/// `checkpoint` and `submit` additionally accept an optional `"adoptions"`
/// array of cross-task finding IDs. Team records can also pin evidence via `basis`.
pub fn check_payload_keys(op: &str, data: &Value) -> Result<(), AxiomemError> {
    let required = required_fields(op)
        .ok_or_else(|| AxiomemError::Rejected(format!("unknown operation '{op}'")))?;
    let obj = data
        .as_object()
        .ok_or_else(|| AxiomemError::Rejected("event payload must be a JSON object".into()))?;
    let actual: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
    let req_set: BTreeSet<&str> = required.iter().copied().collect();
    let allows_adoptions = matches!(op, "checkpoint" | "submit");

    for key in &req_set {
        require(
            actual.contains(key),
            format!("{op} requires fields: {}", required.join(", ")),
        )?;
    }
    for key in &actual {
        let extra = match *key {
            "adoptions" | "basis" | "claims" => allows_adoptions,
            "facts" => op == "attest",
            _ => false,
        };
        if !req_set.contains(key) && !extra {
            return Err(AxiomemError::Rejected(format!(
                "{op} does not accept field '{key}' (expected: {})",
                required.join(", ")
            )));
        }
    }
    Ok(())
}

/// Validates an identifier: `[a-zA-Z][a-zA-Z0-9_.-]{0,62}`.
pub fn check_id(value: &str) -> Result<&str, AxiomemError> {
    let bytes = value.as_bytes();
    let ok = !bytes.is_empty()
        && bytes.len() <= 63
        && bytes[0].is_ascii_alphabetic()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
    require(
        ok,
        format!("invalid ID '{value}': must start with an ASCII letter and use 1..=63 of [A-Za-z0-9_.-]"),
    )?;
    Ok(value)
}

/// Validates a non-empty UTF-8 string bounded by `limit` bytes.
pub fn check_text(value: &str, limit: usize) -> Result<&str, AxiomemError> {
    require(
        !value.trim().is_empty() && value.len() <= limit,
        format!("text field must be non-empty and at most {limit} bytes"),
    )?;
    Ok(value)
}

/// Validates a team roster (3..=64 members, containing at least one lead, worker, and reviewer).
pub fn validate_roster(roster: &BTreeMap<String, Role>) -> Result<(), AxiomemError> {
    require(
        (MIN_ROSTER..=MAX_ROSTER).contains(&roster.len()),
        format!("roster size must be between {MIN_ROSTER} and {MAX_ROSTER}"),
    )?;
    let mut has_lead = false;
    let mut has_worker = false;
    let mut has_reviewer = false;
    for (name, role) in roster {
        check_id(name)?;
        match role {
            Role::Lead => has_lead = true,
            Role::Worker => has_worker = true,
            Role::Reviewer => has_reviewer = true,
        }
    }
    require(
        has_lead && has_worker && has_reviewer,
        "roster must include at least one lead, one worker, and one reviewer",
    )?;
    Ok(())
}

/// Extracts a required string field from a JSON object.
pub fn get_str<'a>(
    obj: &'a serde_json::Map<String, Value>,
    key: &str,
) -> Result<&'a str, AxiomemError> {
    obj.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| AxiomemError::Rejected(format!("field '{key}' must be a string")))
}

/// Extracts an optional sorted-checked list of unique valid record IDs from `"adoptions"`.
pub fn parse_adoptions(obj: &serde_json::Map<String, Value>) -> Result<Vec<String>, AxiomemError> {
    let Some(val) = obj.get("adoptions") else {
        return Ok(Vec::new());
    };
    let arr = val.as_array().ok_or_else(|| {
        AxiomemError::Rejected("field 'adoptions' must be an array of IDs".into())
    })?;
    let mut out = Vec::with_capacity(arr.len());
    let mut seen = BTreeSet::new();
    for item in arr {
        let id = item.as_str().ok_or_else(|| {
            AxiomemError::Rejected("each adoption entry must be a string record ID".into())
        })?;
        check_id(id)?;
        require(
            seen.insert(id.to_string()),
            format!("duplicate adoption ID '{id}'"),
        )?;
        out.push(id.to_string());
    }
    Ok(out)
}

/// Extracts an `inputs` map (`task_id -> record_id`).
pub fn parse_inputs(
    obj: &serde_json::Map<String, Value>,
) -> Result<BTreeMap<String, String>, AxiomemError> {
    let map = obj
        .get("inputs")
        .and_then(Value::as_object)
        .ok_or_else(|| AxiomemError::Rejected("field 'inputs' must be a JSON object".into()))?;
    let mut out = BTreeMap::new();
    for (k, v) in map {
        check_id(k)?;
        let val = v.as_str().ok_or_else(|| {
            AxiomemError::Rejected(format!("input binding for task '{k}' must be a string"))
        })?;
        check_id(val)?;
        out.insert(k.clone(), val.to_string());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn id_and_text_validation() {
        assert!(check_id("task_1.alpha-beta").is_ok());
        assert!(check_id("1invalid").is_err());
        assert!(check_id("").is_err());
        assert!(check_id("a".repeat(64).as_str()).is_err());
        assert!(check_text("   ", 10).is_err());
        assert!(check_text("hello", 5).is_ok());
        assert!(check_text("hello!", 5).is_err());
    }

    #[test]
    fn memory_category_classification() {
        assert_eq!(
            classify_operation("submit", &json!({})),
            MemoryCategory::Insert
        );
        assert_eq!(
            classify_operation("attest", &json!({"replaces": null})),
            MemoryCategory::Insert
        );
        assert_eq!(
            classify_operation("attest", &json!({"replaces": "e1"})),
            MemoryCategory::Amend
        );
        assert_eq!(
            classify_operation("adopt", &json!({})),
            MemoryCategory::Update
        );
        assert_eq!(
            classify_operation("offer", &json!({})),
            MemoryCategory::Update
        );
        assert_eq!(
            classify_operation("revoke", &json!({})),
            MemoryCategory::Amend
        );
        assert_eq!(
            classify_operation("retire", &json!({})),
            MemoryCategory::Amend
        );
    }
}
