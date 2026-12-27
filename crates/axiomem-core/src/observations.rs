//! Structured claims are an opt-in, checkable part of an artifact. The free
//! text is still a human assertion. Never infer typed values from prose.

use axiomem_ontology::Atom;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

use crate::{check_id, check_text, require, AxiomemError, ProjectConfig, World};

/// Immutable types by task, slot and field. Within one artifact the same field
/// means the same quantity across sources. Use separate names for different units.
pub type FactSchema = BTreeMap<String, BTreeMap<String, BTreeMap<String, FactKind>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FactKind {
    Integer,
    Boolean,
    Text,
}

impl FactKind {
    fn accepts(self, value: &Value) -> bool {
        match self {
            Self::Integer => value.as_i64().is_some(),
            Self::Boolean => value.is_boolean(),
            Self::Text => value.as_str().is_some_and(|s| check_text(s, 256).is_ok()),
        }
    }
}

pub(crate) fn validate_schema(
    config: &ProjectConfig,
    schema: &FactSchema,
) -> Result<(), AxiomemError> {
    require(
        config.delegations.is_some() && !schema.is_empty(),
        "fact_schema requires a team store and at least one policy task",
    )?;
    for (task, slots) in schema {
        let policy = config
            .policies
            .as_ref()
            .and_then(|p| p.get(task))
            .ok_or_else(|| {
                AxiomemError::Rejected(format!("fact_schema needs an evidence policy for '{task}'"))
            })?;
        require(
            !slots.is_empty(),
            "fact_schema requires at least one slot per task",
        )?;
        let mut seen = BTreeMap::new();
        for (slot, fields) in slots {
            require(
                policy.slots.contains_key(slot) && !fields.is_empty(),
                format!("declare fields on a configured evidence slot for task '{task}'"),
            )?;
            for (key, kind) in fields {
                check_id(key)?;
                require(
                    seen.insert(key, kind).is_none_or(|prior| prior == kind),
                    format!("inconsistent type for field '{key}' on task '{task}'"),
                )?;
            }
        }
        require(seen.len() <= 32, "use at most 32 distinct fields per task")?;
    }
    Ok(())
}

impl World {
    pub(crate) fn check_observation(&self, task: &str, data: &Value) -> Result<(), AxiomemError> {
        let facts = data.get("facts");
        let schema = self
            .evidence
            .fact_schema
            .get(task)
            .and_then(|slots| slots.get(data["slot"].as_str()?));
        let Some(schema) = schema else {
            return require(facts.is_none(), "facts require a configured evidence slot");
        };
        // Negative evidence must be admissible even when measurement failed.
        if facts.is_none() && matches!(data["result"].as_str(), Some("fail" | "refute")) {
            return Ok(());
        }
        let supplied = facts.and_then(Value::as_object).ok_or_else(|| {
            AxiomemError::Rejected("supply the declared facts for this evidence slot".into())
        })?;
        for (name, kind) in schema {
            require(
                supplied.get(name).is_some_and(|v| kind.accepts(v)),
                format!("missing or incorrectly typed fact '{name}', expected {kind:?}"),
            )?;
        }
        require(
            supplied.len() == schema.len(),
            "unexpected field in evidence facts",
        )
    }

    pub(crate) fn observation_facts(&self, out: &mut Vec<(Atom, String)>) {
        if self.evidence.fact_schema.is_empty() {
            return;
        }
        for record in self.records.values() {
            let task = record.data["task"].as_str().unwrap_or_default();
            if let Some(slots) = self
                .evidence
                .fact_schema
                .get(task)
                .filter(|_| record.op == "submit")
            {
                for name in slots.keys() {
                    out.push((
                        vec!["requiresReading".into(), record.id.clone(), name.clone()],
                        format!("@schema:{task}"),
                    ));
                }
            }
            if let Some(claims) = record.data.get("claims").and_then(Value::as_object) {
                for (source, fields) in claims {
                    for (name, value) in fields.as_object().into_iter().flatten() {
                        out.push((
                            vec![
                                "reports".into(),
                                record.id.clone(),
                                source.clone(),
                                name.clone(),
                                value.to_string(),
                            ],
                            record.id.clone(),
                        ));
                    }
                }
            }
        }
        // One unequal pair is enough to justify a disagreement. Do not form
        // the quadratic cross product of all scalar values in a project.
        let mut first = BTreeMap::new();
        let mut disputed = BTreeSet::new();
        for (id, e) in &self.evidence.primary {
            if self.evidence.voided.contains_key(id)
                || !matches!(e.data["result"].as_str(), Some("support" | "pass"))
            {
                continue;
            }
            let (Some(record), Some(slot), Some(facts)) = (
                self.record_of(e),
                e.data["slot"].as_str(),
                e.data.get("facts").and_then(Value::as_object),
            ) else {
                continue;
            };
            for (name, value) in facts {
                let encoded = value.to_string();
                let key = (record, name);
                let prior = first.entry(key).or_insert_with(|| encoded.clone());
                if *prior != encoded && disputed.insert(key) {
                    out.push((
                        vec!["distinctScalars".into(), prior.clone(), encoded.clone()],
                        "@scalar".into(),
                    ));
                }
                out.push((
                    vec![
                        "observed".into(),
                        record.into(),
                        slot.into(),
                        id.clone(),
                        name.clone(),
                        encoded,
                    ],
                    id.clone(),
                ));
            }
        }
    }

    /// Structured claims against the exact usable source versions. This
    /// deliberately excludes unapproved, missing and disputed observations.
    pub fn required_claims<'a>(&self, inputs: impl IntoIterator<Item = &'a str>) -> Value {
        let mut claims = json!({});
        if self.evidence.fact_schema.is_empty() {
            return claims;
        }
        let sources: BTreeSet<_> = inputs
            .into_iter()
            .filter(|id| self.is_usable_record(id))
            .collect();
        for atom in self.model.facts_of("measured") {
            if sources.contains(atom[1].as_str()) {
                claims[&atom[1]][&atom[2]] =
                    serde_json::from_str(&atom[3]).expect("encoded JSON scalar");
            }
        }
        // Preserve the original source ID when an intermediate record
        // carries an observation. Retelling the same value creates no vote.
        for atom in self.model.facts_of("supportedClaim") {
            if sources.contains(atom[1].as_str()) {
                claims[&atom[2]][&atom[3]] =
                    serde_json::from_str(&atom[4]).expect("encoded JSON scalar");
            }
        }
        claims
    }

    pub(crate) fn check_claims<'a>(
        &self,
        claimed: Option<&Value>,
        inputs: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), AxiomemError> {
        if self.evidence.fact_schema.is_empty() {
            return require(claimed.is_none(), "claims require a fact_schema");
        }
        let expected = self.required_claims(inputs);
        require(claimed.unwrap_or(&json!({})) == &expected,
            "structured claim mismatch; verify the original observations and re-read required_claims for every consumed source")
    }
}
