//! Identity and evidence commitments for opt-in format 3 projects.
//! Delegation comes only from the host's immutable project configuration.

use axiomem_ontology::Atom;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

use crate::{require, AxiomemError, PolicyKind, ProjectConfig, Role, World};

pub(crate) fn validate_delegations(
    delegations: &BTreeMap<String, String>,
    config: &ProjectConfig,
) -> Result<(), AxiomemError> {
    for (agent, person) in delegations {
        require(
            config.roster.contains_key(agent) && config.roster.contains_key(person),
            "both ends of each delegation must be roster members",
        )?;
        require(
            !delegations.contains_key(person),
            "an agent must be delegated by a human, never by another agent or itself",
        )?;
    }
    for (task, policy) in config.policies.iter().flatten() {
        let signers: BTreeSet<_> = policy
            .signers
            .iter()
            .map(|id| delegations.get(id).unwrap_or(id))
            .collect();
        let providers: BTreeSet<_> = policy
            .slots
            .values()
            .flat_map(|s| &s.actors)
            .map(|id| delegations.get(id).unwrap_or(id))
            .collect();
        require(
            signers.is_disjoint(&providers),
            format!("separation of duties: signer and evidence provider share a principal on task '{task}'"),
        )?;
        require(
            policy.kind != PolicyKind::Research || providers.len() >= 2,
            format!("research task '{task}' needs at least two distinct evidence providers after delegation"),
        )?;
    }
    Ok(())
}

impl World {
    /// For legacy stores the principal is unknown, never guessed from a name.
    pub fn principal<'a>(&'a self, actor: &'a str) -> Option<&'a str> {
        if !self.roster.contains_key(actor) {
            return None;
        }
        Some(
            self.delegations
                .as_ref()?
                .get(actor)
                .map_or(actor, String::as_str),
        )
    }

    pub(crate) fn identity(&self, actor: &str) -> Option<Value> {
        let principal = self.principal(actor)?;
        Some(json!({"kind": if principal==actor {"human"} else {"agent"},"principal":principal}))
    }

    pub(crate) fn team_facts(&self, out: &mut Vec<(Atom, String)>) {
        let Some(delegations) = &self.delegations else {
            return;
        };
        for actor in self.roster.keys() {
            let (predicate, person) = match delegations.get(actor) {
                Some(person) => ("delegatedBy", person),
                None => ("humanAccount", actor),
            };
            out.push((
                vec![predicate.into(), actor.clone(), person.clone()],
                format!("@roster:{actor}"),
            ));
        }
        // Source independence and provider independence are separate tests.
        // Only active positive observations can contribute witnesses. An alias
        // still has one principal, even if assigned to different lab slots.
        let mut people = BTreeSet::new();
        for (id, event) in &self.evidence.primary {
            if self.evidence.voided.contains_key(id) {
                continue;
            }
            if let (Some(record), Some(person)) =
                (self.record_of(event), self.principal(&event.actor))
            {
                out.push((
                    vec!["primaryFor".into(), record.into(), id.clone()],
                    id.clone(),
                ));
                if event.data["result"] != "support" {
                    continue;
                }
                people.insert(person);
                out.push((
                    vec!["reportsSupport".into(), record.into(), event.actor.clone()],
                    id.clone(),
                ));
            }
        }
        let people: Vec<_> = people.into_iter().collect();
        for (i, &first) in people.iter().enumerate() {
            for &second in &people[i + 1..] {
                out.push((
                    vec!["distinctPeople".into(), first.into(), second.into()],
                    "@roster".into(),
                ));
            }
        }

        for record in self.records.values() {
            if let Some(basis) = record.data.get("basis").and_then(Value::as_object) {
                for witnesses in basis.values() {
                    for id in witnesses
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        out.push((
                            vec!["reliesOn".into(), record.id.clone(), id.to_string()],
                            record.id.clone(),
                        ));
                    }
                }
            }
        }
        for (id, by) in &self.evidence.voided {
            out.push((vec!["voidEvidence".into(), id.clone()], by.clone()));
        }
    }

    /// Reject ownership changes that would make independent validation
    /// impossible under this task's immutable roster and policy.
    pub(crate) fn check_independence(&self, task: &str, worker: &str) -> Result<(), AxiomemError> {
        let Some(author) = self.principal(worker) else {
            return Ok(());
        };
        let independent = |id: &String| self.principal(id) != Some(author);
        if let Some(policy) = self.evidence.policies.get(task) {
            require(
                policy.signers.iter().any(independent),
                "no independent signer for this worker",
            )?;
            let covered = |slot: &crate::SlotConfig| slot.actors.iter().any(independent);
            let feasible = match policy.kind {
                PolicyKind::Release => policy.slots.values().all(covered),
                PolicyKind::Research => {
                    let roots: BTreeSet<_> = policy
                        .slots
                        .values()
                        .filter(|s| covered(s))
                        .filter_map(|s| s.root.as_deref())
                        .collect();
                    let providers: BTreeSet<_> = policy
                        .slots
                        .values()
                        .flat_map(|s| &s.actors)
                        .filter_map(|actor| self.principal(actor))
                        .filter(|p| *p != author)
                        .collect();
                    let mandatory_covered =
                        self.evidence.fact_schema.get(task).is_none_or(|schema| {
                            schema.keys().all(|id| covered(&policy.slots[id]))
                        });
                    roots.len() >= 2 && providers.len() >= 2 && mandatory_covered
                }
            };
            require(
                feasible,
                "not enough independent evidence providers for this worker",
            )?;
        } else {
            require(
                self.roster
                    .iter()
                    .any(|(id, role)| *role == Role::Reviewer && independent(id)),
                "no independent reviewer for this worker",
            )?;
        }
        Ok(())
    }

    pub(crate) fn independent_reviewer(&self, task: &str, actor: &str) -> bool {
        self.focus.get(task).is_none_or(|v| {
            !self.model.has(&["ownWork", v, actor]) && !self.model.has(&["alreadyVoted", v, actor])
        })
    }

    /// Preserve every primary through approved intermediate records and
    /// consumed adoptions. Branches that share a witness only pin it once.
    pub fn required_basis<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> BTreeMap<String, Vec<String>> {
        let mut basis = BTreeMap::<String, BTreeSet<String>>::new();
        if self.delegations.is_some() {
            let inputs: BTreeSet<_> = ids
                .into_iter()
                .filter(|id| self.is_usable_record(id))
                .collect();
            for atom in self.model.facts_of("evidenceOrigin") {
                if inputs.contains(atom[1].as_str()) {
                    basis
                        .entry(atom[2].clone())
                        .or_default()
                        .insert(atom[3].clone());
                }
            }
        }
        basis
            .into_iter()
            .map(|(id, witnesses)| (id, witnesses.into_iter().collect()))
            .collect()
    }

    pub(crate) fn check_basis<'a>(
        &self,
        claimed: Option<&Value>,
        inputs: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), AxiomemError> {
        if self.delegations.is_none() {
            return require(
                claimed.is_none(),
                "explicit basis requires a format 3 team store",
            );
        }
        let expected = self.required_basis(inputs);
        let mut supplied: BTreeMap<String, Vec<String>> = match claimed {
            Some(value) => serde_json::from_value(value.clone()).map_err(|_| {
                AxiomemError::Rejected(
                    "basis must map record IDs to arrays of active primary evidence IDs".into(),
                )
            })?,
            None => BTreeMap::new(),
        };
        for ids in supplied.values_mut() {
            ids.sort();
        }
        require(
            supplied == expected,
            "evidence basis mismatch; inspect the corrected sources, then use resume.required_basis and basis for each consumed adoption",
        )
    }
}
