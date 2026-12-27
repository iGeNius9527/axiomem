//! Finite, typed, and stratified Datalog reasoner with deterministic Proof DAGs.
//!
//! Every derived fact keeps the first deterministic proof trace explaining which
//! base facts (and snapshot-local negative checks) produced it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

const OBSERVATIONS_SPEC_JSON: &str = include_str!("../../../ontologies/observations.ontology.json");
const TEAM_SPEC_JSON: &str = include_str!("../../../ontologies/team.ontology.json");
const WORK_SPEC_JSON: &str = include_str!("../../../ontologies/work.ontology.json");
const EVIDENCE_SPEC_JSON: &str = include_str!("../../../ontologies/evidence.ontology.json");

/// A grounded logical atom where element `0` is the predicate name and the
/// remaining elements are typed arguments.
pub type Atom = Vec<String>;

/// Errors produced during ontology compilation, canonicalization, or execution.
#[derive(Debug, Error)]
pub enum OntologyError {
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("base and derived predicate overlap: {0}")]
    PredicateOverlap(String),
    #[error("unknown type '{0}' referenced by predicate '{1}'")]
    UnknownType(String, String),
    #[error("invalid rule declaration: {0}")]
    InvalidRule(String),
    #[error("undefined derived predicate: {0}")]
    UndefinedPredicate(String),
    #[error("malformed atom '{atom}' in rule '{rule}'")]
    BadAtom { rule: String, atom: String },
    #[error(
        "ill-typed variable '{var}' in rule '{rule}' (expected '{expected}', found '{found}')"
    )]
    IllTypedVariable {
        rule: String,
        var: String,
        expected: String,
        found: String,
    },
    #[error("unstratified dependency in rule '{rule}' on predicate '{predicate}'")]
    UnstratifiedDependency { rule: String, predicate: String },
    #[error("unsafe variable '{var}' in rule '{rule}' (must appear in a positive body atom)")]
    UnsafeVariable { rule: String, var: String },
    #[error("invalid input fact predicate or arity: {0:?}")]
    BadInputFact(Atom),
}

/// Raw JSON specification of a typed, stratified ontology.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OntologySpec {
    pub id: String,
    pub types: Vec<String>,
    pub base: BTreeMap<String, Vec<String>>,
    pub derived: BTreeMap<String, Vec<String>>,
    pub rules: Vec<serde_json::Value>,
}

impl OntologySpec {
    /// Parses the embedded base work ontology (`axiomem-work/1`).
    pub fn work_spec() -> Self {
        serde_json::from_str(WORK_SPEC_JSON).expect("embedded work.ontology.json must be valid")
    }

    /// Parses the embedded evidence assurance ontology (`axiomem-evidence/1`).
    pub fn evidence_spec() -> Self {
        serde_json::from_str(EVIDENCE_SPEC_JSON)
            .expect("embedded evidence.ontology.json must be valid")
    }

    /// Adds human principals, delegated actors and pinned evidence to the
    /// evidence ontology. Older project fingerprints remain unchanged.
    pub fn team_spec() -> Self {
        Self::extended_spec().extend(TEAM_SPEC_JSON)
    }

    fn extend(mut self, module: &str) -> Self {
        let other: Self = serde_json::from_str(module).expect("invalid embedded ontology module");
        self.id = format!("{}+{}", self.id, other.id);
        self.types.extend(other.types);
        self.base.extend(other.base);
        self.derived.extend(other.derived);
        self.rules.extend(other.rules);
        self
    }

    /// Composes `axiomem-work/1` and `axiomem-evidence/1`.
    ///
    /// Appends `!againstEvidence v` to the `review` rule so a build failing
    /// tests without any review vote enters `REWORK` instead of waiting on review.
    pub fn extended_spec() -> Self {
        let mut base = Self::work_spec();
        let evidence = Self::evidence_spec();

        let mut rules = Vec::with_capacity(base.rules.len() + evidence.rules.len());
        for rule in base.rules.drain(..) {
            let mut arr = rule
                .as_array()
                .expect("work ontology rule must be JSON array")
                .clone();
            if arr.get(1).and_then(|v| v.as_str()) == Some("review") {
                arr.push(serde_json::Value::String("!againstEvidence v".to_string()));
            }
            rules.push(serde_json::Value::Array(arr));
        }
        rules.extend(evidence.rules);

        let mut types = base.types;
        types.extend(evidence.types);
        let mut base_preds = base.base;
        base_preds.extend(evidence.base);
        let mut derived_preds = base.derived;
        derived_preds.extend(evidence.derived);

        Self {
            id: format!("{}+{}", base.id, evidence.id),
            types,
            base: base_preds,
            derived: derived_preds,
            rules,
        }
    }
}

/// Returns the canonical JSON representation with lexicographically sorted keys
/// and compact separators (`serde_json` without `preserve_order` uses `BTreeMap`).
pub fn canonical_json<T: Serialize>(value: &T) -> Result<String, OntologyError> {
    let val = serde_json::to_value(value)?;
    Ok(serde_json::to_string(&val)?)
}

/// Computes the lowercase hex SHA-256 digest of raw bytes.
pub fn sha256_hex_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Computes the SHA-256 hex digest of a value's canonical JSON encoding.
pub fn canonical_digest<T: Serialize>(value: &T) -> Result<String, OntologyError> {
    let json = canonical_json(value)?;
    Ok(sha256_hex_bytes(json.as_bytes()))
}

/// Source provenance for a single grounded fact in a [`Model`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum ProofSource {
    Base {
        event: String,
    },
    Derived {
        rule: String,
        from: Vec<Atom>,
        absent: Vec<Atom>,
    },
}

/// One node in a deterministic Proof DAG returned by [`Model::explain`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProofEntry {
    pub fact: Atom,
    #[serde(flatten)]
    pub source: ProofSource,
}

#[derive(Debug, Clone)]
struct CompiledAtom {
    predicate: String,
    var_slots: Vec<usize>,
}

#[derive(Debug, Clone)]
struct CompiledRule {
    name: String,
    num_vars: usize,
    head: CompiledAtom,
    positive: Vec<CompiledAtom>,
    negative: Vec<CompiledAtom>,
}

/// A compiled, validated, stratified ontology ruleset.
#[derive(Debug, Clone)]
pub struct Rules {
    spec: OntologySpec,
    fingerprint: String,
    base: BTreeMap<String, Vec<String>>,
    layers: BTreeMap<u32, Vec<CompiledRule>>,
}

impl Rules {
    /// Compiles and strictly validates an [`OntologySpec`] (fail-closed).
    pub fn compile(spec: OntologySpec) -> Result<Self, OntologyError> {
        let fingerprint = canonical_digest(&spec)?;

        for pred in spec.base.keys() {
            if spec.derived.contains_key(pred) {
                return Err(OntologyError::PredicateOverlap(pred.clone()));
            }
        }

        let declared_types: HashSet<&str> = spec.types.iter().map(String::as_str).collect();
        let mut all_types: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (pred, arg_types) in spec.base.iter().chain(spec.derived.iter()) {
            for t in arg_types {
                if !declared_types.contains(t.as_str()) {
                    return Err(OntologyError::UnknownType(t.clone(), pred.clone()));
                }
            }
            all_types.insert(pred.clone(), arg_types.clone());
        }

        // First pass: validate rule headers and assign a unique stratum level per derived predicate.
        let mut levels: BTreeMap<String, u32> =
            spec.base.keys().map(|pred| (pred.clone(), 0u32)).collect();
        let mut rule_names: HashSet<String> = HashSet::new();
        let mut parsed_rules: Vec<(u32, String, String, Vec<String>)> =
            Vec::with_capacity(spec.rules.len());

        for raw in &spec.rules {
            let arr = raw
                .as_array()
                .ok_or_else(|| OntologyError::InvalidRule(raw.to_string()))?;
            if arr.len() < 4 {
                return Err(OntologyError::InvalidRule(format!(
                    "expected [level, name, head, body...], got {raw}"
                )));
            }
            let level = arr[0]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .filter(|&v| v >= 1)
                .ok_or_else(|| OntologyError::InvalidRule(format!("invalid level in {raw}")))?;
            let name = arr[1]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| OntologyError::InvalidRule(format!("invalid name in {raw}")))?
                .to_string();
            if !rule_names.insert(name.clone()) {
                return Err(OntologyError::InvalidRule(format!(
                    "duplicate rule name '{name}'"
                )));
            }
            let head = arr[2]
                .as_str()
                .ok_or_else(|| OntologyError::InvalidRule(format!("invalid head in '{name}'")))?
                .to_string();
            let head_pred = head
                .split_whitespace()
                .next()
                .ok_or_else(|| OntologyError::InvalidRule(format!("empty head in '{name}'")))?;
            if head_pred.starts_with('!') || !spec.derived.contains_key(head_pred) {
                return Err(OntologyError::InvalidRule(format!(
                    "head predicate '{head_pred}' in rule '{name}' must be a derived predicate"
                )));
            }
            let assigned = *levels.entry(head_pred.to_string()).or_insert(level);
            if assigned != level {
                return Err(OntologyError::InvalidRule(format!(
                    "predicate '{head_pred}' declared at multiple levels ({assigned} and {level})"
                )));
            }

            let mut body = Vec::with_capacity(arr.len() - 3);
            for term in &arr[3..] {
                let s = term.as_str().ok_or_else(|| {
                    OntologyError::InvalidRule(format!("non-string body term in '{name}'"))
                })?;
                body.push(s.to_string());
            }
            parsed_rules.push((level, name, head, body));
        }

        for pred in spec.derived.keys() {
            if !levels.contains_key(pred) {
                return Err(OntologyError::UndefinedPredicate(pred.clone()));
            }
        }

        // Second pass: type check, stratification check, and variable safety check.
        let mut layers: BTreeMap<u32, Vec<CompiledRule>> = BTreeMap::new();
        for (level, name, head_str, body_strs) in parsed_rules {
            let mut var_ids: HashMap<String, usize> = HashMap::new();
            let mut var_types: Vec<String> = Vec::new();
            let mut bound: HashSet<usize> = HashSet::new();

            let mut parse_atom =
                |text: &str, is_head: bool| -> Result<(bool, CompiledAtom), OntologyError> {
                    let parts: Vec<&str> = text.split_whitespace().collect();
                    if parts.is_empty() {
                        return Err(OntologyError::BadAtom {
                            rule: name.clone(),
                            atom: text.to_string(),
                        });
                    }
                    let symbol = parts[0];
                    let negated = symbol.starts_with('!');
                    if is_head && negated {
                        return Err(OntologyError::InvalidRule(format!(
                            "negated head in rule '{name}'"
                        )));
                    }
                    let pred = symbol.strip_prefix('!').unwrap_or(symbol);
                    let arg_types = all_types.get(pred).ok_or_else(|| OntologyError::BadAtom {
                        rule: name.clone(),
                        atom: text.to_string(),
                    })?;
                    let args = &parts[1..];
                    if args.len() != arg_types.len() {
                        return Err(OntologyError::BadAtom {
                            rule: name.clone(),
                            atom: text.to_string(),
                        });
                    }

                    let mut slots = Vec::with_capacity(args.len());
                    for (var, expected_ty) in args.iter().zip(arg_types.iter()) {
                        let slot = if let Some(&existing) = var_ids.get(*var) {
                            if var_types[existing] != *expected_ty {
                                return Err(OntologyError::IllTypedVariable {
                                    rule: name.clone(),
                                    var: (*var).to_string(),
                                    expected: var_types[existing].clone(),
                                    found: expected_ty.clone(),
                                });
                            }
                            existing
                        } else {
                            let id = var_types.len();
                            var_types.push(expected_ty.clone());
                            var_ids.insert((*var).to_string(), id);
                            id
                        };
                        slots.push(slot);
                    }

                    if !is_head {
                        let pred_level = levels[pred];
                        if pred_level > level || (negated && pred_level == level) {
                            return Err(OntologyError::UnstratifiedDependency {
                                rule: name.clone(),
                                predicate: pred.to_string(),
                            });
                        }
                        if !negated {
                            bound.extend(slots.iter().copied());
                        }
                    }

                    Ok((
                        negated,
                        CompiledAtom {
                            predicate: pred.to_string(),
                            var_slots: slots,
                        },
                    ))
                };

            let (_, head) = parse_atom(&head_str, true)?;
            let mut positive = Vec::new();
            let mut negative = Vec::new();
            for term in &body_strs {
                let (negated, atom) = parse_atom(term, false)?;
                if negated {
                    negative.push(atom);
                } else {
                    positive.push(atom);
                }
            }

            // Ensure deterministic error reporting by checking sorted variable names.
            let mut names_sorted: Vec<(&String, &usize)> = var_ids.iter().collect();
            names_sorted.sort_by_key(|(v, _)| *v);
            for (var, slot) in names_sorted {
                if !bound.contains(slot) {
                    return Err(OntologyError::UnsafeVariable {
                        rule: name.clone(),
                        var: var.clone(),
                    });
                }
            }

            layers.entry(level).or_default().push(CompiledRule {
                name,
                num_vars: var_types.len(),
                head,
                positive,
                negative,
            });
        }

        let base = spec.base.clone();
        Ok(Self {
            spec,
            fingerprint,
            base,
            layers,
        })
    }

    /// Returns the original ontology specification.
    pub fn spec(&self) -> &OntologySpec {
        &self.spec
    }

    /// Returns the ontology ID string (e.g. `"axiomem-work/1"`).
    pub fn id(&self) -> &str {
        &self.spec.id
    }

    /// Returns the SHA-256 canonical JSON fingerprint of the ontology specification.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Evaluates the stratified rules over base facts until fixpoint.
    pub fn run<I>(&self, facts: I) -> Result<Model, OntologyError>
    where
        I: IntoIterator<Item = (Atom, String)>,
    {
        let mut model = Model::default();
        for (atom, source) in facts {
            let valid = atom
                .first()
                .and_then(|pred| self.base.get(pred))
                .is_some_and(|sig| atom.len() - 1 == sig.len());
            if !valid {
                return Err(OntologyError::BadInputFact(atom));
            }
            model.add(atom, ProofSource::Base { event: source });
        }

        for rules in self.layers.values() {
            let mut changed = true;
            while changed {
                changed = false;
                for rule in rules {
                    let mut env: Vec<Option<String>> = vec![None; rule.num_vars];
                    let mut parents: Vec<Atom> = Vec::with_capacity(rule.positive.len());
                    let mut additions: Vec<(Atom, ProofSource)> = Vec::new();
                    model.join(
                        &rule.positive,
                        &mut env,
                        &mut parents,
                        &mut |bound_env, used_parents| {
                            let missing: Vec<Atom> = rule
                                .negative
                                .iter()
                                .map(|neg| ground_atom(neg, bound_env))
                                .collect();
                            if missing.iter().any(|m| model.proofs.contains_key(m)) {
                                return;
                            }
                            let head_atom = ground_atom(&rule.head, bound_env);
                            if !model.proofs.contains_key(&head_atom) {
                                additions.push((
                                    head_atom,
                                    ProofSource::Derived {
                                        rule: rule.name.clone(),
                                        from: used_parents.to_vec(),
                                        absent: missing,
                                    },
                                ));
                            }
                        },
                    );
                    for (atom, proof) in additions {
                        if model.add(atom, proof) {
                            changed = true;
                        }
                    }
                }
            }
        }

        Ok(model)
    }
}

fn ground_atom(term: &CompiledAtom, env: &[Option<String>]) -> Atom {
    let mut atom = Vec::with_capacity(1 + term.var_slots.len());
    atom.push(term.predicate.clone());
    for &slot in &term.var_slots {
        atom.push(
            env[slot]
                .as_ref()
                .expect("compiled safe rule must bind all variables")
                .clone(),
        );
    }
    atom
}

/// Materialized relational model and proof store produced by [`Rules::run`].
#[derive(Debug, Default, Clone)]
pub struct Model {
    proofs: HashMap<Atom, ProofSource>,
    idx: HashMap<String, Vec<Atom>>,
    key: HashMap<(String, usize, String), Vec<Atom>>,
}

impl Model {
    fn add(&mut self, atom: Atom, proof: ProofSource) -> bool {
        if self.proofs.contains_key(&atom) {
            return false;
        }
        let pred = atom[0].clone();
        self.idx.entry(pred.clone()).or_default().push(atom.clone());
        for (i, arg) in atom[1..].iter().enumerate() {
            self.key
                .entry((pred.clone(), i, arg.clone()))
                .or_default()
                .push(atom.clone());
        }
        self.proofs.insert(atom, proof);
        true
    }

    fn join<F>(
        &self,
        terms: &[CompiledAtom],
        env: &mut [Option<String>],
        parents: &mut Vec<Atom>,
        cb: &mut F,
    ) where
        F: FnMut(&[Option<String>], &[Atom]),
    {
        let Some((first, rest)) = terms.split_first() else {
            cb(env, parents);
            return;
        };

        let mut candidates: Option<&[Atom]> = None;
        for (pos, &slot) in first.var_slots.iter().enumerate() {
            if let Some(ref val) = env[slot] {
                candidates = Some(
                    self.key
                        .get(&(first.predicate.clone(), pos, val.clone()))
                        .map(Vec::as_slice)
                        .unwrap_or(&[]),
                );
                break;
            }
        }
        let list = candidates.unwrap_or_else(|| {
            self.idx
                .get(&first.predicate)
                .map(Vec::as_slice)
                .unwrap_or(&[])
        });

        for atom in list {
            let mut newly_bound: Vec<usize> = Vec::new();
            let mut matched = true;
            for (&slot, val) in first.var_slots.iter().zip(atom[1..].iter()) {
                match &env[slot] {
                    Some(existing) if existing != val => {
                        matched = false;
                        break;
                    }
                    Some(_) => {}
                    None => {
                        env[slot] = Some(val.clone());
                        newly_bound.push(slot);
                    }
                }
            }
            if matched {
                parents.push(atom.clone());
                self.join(rest, env, parents, cb);
                parents.pop();
            }
            for slot in newly_bound {
                env[slot] = None;
            }
        }
    }

    /// Checks whether a grounded atom holds in this model snapshot.
    pub fn has(&self, atom: &[&str]) -> bool {
        let key: Atom = atom.iter().map(|s| (*s).to_string()).collect();
        self.proofs.contains_key(&key)
    }

    /// Checks whether a grounded `Atom` holds in this model snapshot.
    pub fn has_atom(&self, atom: &Atom) -> bool {
        self.proofs.contains_key(atom)
    }

    /// Returns all grounded atoms for a predicate in insertion order.
    pub fn facts_of(&self, predicate: &str) -> &[Atom] {
        self.idx.get(predicate).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Returns sorted distinct second arguments for binary predicate atoms matching `(predicate, first_arg, ?)`.
    pub fn values(&self, predicate: &str, first_arg: &str) -> Vec<String> {
        let mut out = BTreeSet::new();
        if let Some(list) = self
            .key
            .get(&(predicate.to_string(), 0, first_arg.to_string()))
        {
            for atom in list {
                if let Some(second) = atom.get(2) {
                    out.insert(second.clone());
                }
            }
        }
        out.into_iter().collect()
    }

    /// Builds a deterministic Proof DAG covering all requested goal atoms that hold.
    ///
    /// Negative premises (`absent`) are valid checks for this snapshot only.
    pub fn explain(&self, goals: &[Atom]) -> Vec<ProofEntry> {
        let mut proof = Vec::new();
        let mut todo: Vec<Atom> = goals.to_vec();
        let mut visited: HashSet<Atom> = HashSet::new();

        while let Some(atom) = todo.pop() {
            if visited.contains(&atom) {
                continue;
            }
            let Some(link) = self.proofs.get(&atom) else {
                continue;
            };
            visited.insert(atom.clone());
            proof.push(ProofEntry {
                fact: atom,
                source: link.clone(),
            });
            if let ProofSource::Derived { from, .. } = link {
                todo.extend(from.iter().cloned());
            }
        }

        proof
    }
}

/// Returns the lazily compiled base work ontology (`axiomem-work/1`).
pub fn work_ontology() -> &'static Rules {
    static WORK: OnceLock<Rules> = OnceLock::new();
    WORK.get_or_init(|| {
        Rules::compile(OntologySpec::work_spec()).expect("embedded work ontology must compile")
    })
}

/// Returns the lazily compiled extended ontology (`axiomem-work/1+axiomem-evidence/1`).
pub fn extended_ontology() -> &'static Rules {
    static EXTENDED: OnceLock<Rules> = OnceLock::new();
    EXTENDED.get_or_init(|| {
        Rules::compile(OntologySpec::extended_spec())
            .expect("embedded extended ontology must compile")
    })
}

/// Returns the ontology for explicit human/agent teams (store format 3).
pub fn team_ontology() -> &'static Rules {
    static TEAM: OnceLock<Rules> = OnceLock::new();
    TEAM.get_or_init(|| {
        Rules::compile(OntologySpec::team_spec()).expect("embedded team ontology must compile")
    })
}

/// Optional typed observation and grounded downstream claim rules.
pub fn observations_ontology() -> &'static Rules {
    static OBSERVATIONS: OnceLock<Rules> = OnceLock::new();
    OBSERVATIONS.get_or_init(|| {
        Rules::compile(OntologySpec::team_spec().extend(OBSERVATIONS_SPEC_JSON))
            .expect("embedded observation ontology must compile")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn embedded_ontologies_compile_cleanly() {
        let work = work_ontology();
        let ext = extended_ontology();
        assert_eq!(work.id(), "axiomem-work/1");
        assert_eq!(ext.id(), "axiomem-work/1+axiomem-evidence/1");
        assert_eq!(work.fingerprint().len(), 64);
        assert_eq!(ext.fingerprint().len(), 64);
        assert_ne!(work.fingerprint(), ext.fingerprint());
    }

    #[test]
    fn canonical_json_sorts_keys_deterministically() {
        let a = json!({"z": 1, "a": {"d": 2, "b": 3}});
        let b = json!({"a": {"b": 3, "d": 2}, "z": 1});
        assert_eq!(canonical_json(&a).unwrap(), canonical_json(&b).unwrap());
        assert_eq!(canonical_digest(&a).unwrap(), canonical_digest(&b).unwrap());
    }

    #[test]
    fn malformed_rules_fail_closed() {
        // 1. Unsafe variable in head
        let mut spec = OntologySpec::work_spec();
        spec.rules
            .push(json!([5, "unsafe", "canWork t a", "task t"]));
        assert!(matches!(
            Rules::compile(spec),
            Err(OntologyError::UnsafeVariable { .. })
        ));

        // 2. Type mismatch across predicates
        let mut spec = OntologySpec::work_spec();
        spec.rules
            .push(json!([1, "badtype", "support v", "task v"]));
        assert!(matches!(
            Rules::compile(spec),
            Err(OntologyError::IllTypedVariable { .. })
        ));

        // 3. Unstratified negation in same stratum
        let mut spec = OntologySpec::work_spec();
        spec.rules.push(json!([
            1,
            "unstrat",
            "support v",
            "artifact v",
            "!objection v"
        ]));
        assert!(matches!(
            Rules::compile(spec),
            Err(OntologyError::UnstratifiedDependency { .. })
        ));

        // 4. Predicate overlap
        let mut spec = OntologySpec::work_spec();
        spec.derived
            .insert("task".to_string(), vec!["Task".to_string()]);
        assert!(matches!(
            Rules::compile(spec),
            Err(OntologyError::PredicateOverlap(_))
        ));
    }

    #[test]
    fn transitive_closure_and_proof_dag() {
        let facts = vec![
            (vec!["task".into(), "a".into()], "p1".into()),
            (vec!["task".into(), "b".into()], "p1".into()),
            (vec!["task".into(), "c".into()], "p1".into()),
            (vec!["requires".into(), "b".into(), "a".into()], "p1".into()),
            (vec!["requires".into(), "c".into(), "b".into()], "p1".into()),
        ];
        let model = work_ontology().run(facts).unwrap();
        assert!(model.has(&["upstream", "c", "a"]));
        assert!(model.has(&["blockedBy", "c", "a"]));
        assert_eq!(model.values("blockedBy", "c"), vec!["a", "b"]);

        let proof = model.explain(&[vec!["upstream".into(), "c".into(), "a".into()]]);
        assert!(proof.iter().any(|p| matches!(
            &p.source,
            ProofSource::Derived { rule, .. } if rule == "transitive"
        )));
    }
}
