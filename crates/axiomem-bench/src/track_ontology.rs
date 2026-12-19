use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use axiomem_core::demo::research_scenario;
use axiomem_core::TeamStore;
use axiomem_ontology::{Atom, OntologySpec, Rules};
use oxrdf::{NamedOrBlankNode, Term};
use oxttl::TurtleParser;
use serde_json::json;
use tempfile::TempDir;

use crate::{f1_score, AblationComparison, BenchError, MetricValue, TrackOutput};

const RDFS_SUB_CLASS_OF: &str = "http://www.w3.org/2000/01/rdf-schema#subClassOf";
const RDFS_SUB_PROPERTY_OF: &str = "http://www.w3.org/2000/01/rdf-schema#subPropertyOf";
const OWL_INVERSE_OF: &str = "http://www.w3.org/2002/07/owl#inverseOf";

type Edge = (String, String);

struct ParsedOntology {
    total_triples: usize,
    subclass: BTreeSet<Edge>,
    subprop: BTreeSet<Edge>,
    inverse: BTreeSet<Edge>,
}

fn parse_named_edges(ttl: &str) -> Result<ParsedOntology, BenchError> {
    let parser = TurtleParser::new()
        .with_base_iri("http://example.org/base/")
        .map_err(|e| BenchError::Dataset(format!("invalid base IRI: {e}")))?;

    let mut total_triples = 0usize;
    let mut subclass = BTreeSet::new();
    let mut subprop = BTreeSet::new();
    let mut inverse = BTreeSet::new();

    for res in parser.for_slice(ttl.as_bytes()) {
        let t = res.map_err(|e| BenchError::Dataset(format!("turtle parse error: {e}")))?;
        total_triples += 1;
        if let (NamedOrBlankNode::NamedNode(s), Term::NamedNode(o)) = (&t.subject, &t.object) {
            let p = t.predicate.as_str();
            let pair = (s.as_str().to_string(), o.as_str().to_string());
            if p == RDFS_SUB_CLASS_OF {
                subclass.insert(pair);
            } else if p == RDFS_SUB_PROPERTY_OF {
                subprop.insert(pair);
            } else if p == OWL_INVERSE_OF {
                inverse.insert(pair);
            }
        }
    }

    Ok(ParsedOntology {
        total_triples,
        subclass,
        subprop,
        inverse,
    })
}

fn bfs_closure(edges: &BTreeSet<Edge>) -> BTreeSet<Edge> {
    let mut adj: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (a, b) in edges {
        adj.entry(a.as_str()).or_default().push(b.as_str());
    }
    let mut result = BTreeSet::new();
    for &start in adj.keys() {
        let mut seen = BTreeSet::new();
        let mut stack = adj[start].clone();
        while let Some(node) = stack.pop() {
            if !seen.insert(node) {
                continue;
            }
            if let Some(nexts) = adj.get(node) {
                stack.extend(nexts.iter().copied());
            }
        }
        for target in seen {
            result.insert((start.to_string(), target.to_string()));
        }
    }
    result
}

fn compile_closure_rules() -> Result<Rules, BenchError> {
    let spec = OntologySpec {
        id: "bench-taxonomy-closure/1".into(),
        types: vec!["iri".into()],
        base: BTreeMap::from([("edge".into(), vec!["iri".into(), "iri".into()])]),
        derived: BTreeMap::from([("reach".into(), vec!["iri".into(), "iri".into()])]),
        rules: vec![
            json!([1, "direct", "reach a b", "edge a b"]),
            json!([1, "chain", "reach a c", "reach a b", "edge b c"]),
        ],
    };
    Ok(Rules::compile(spec)?)
}

fn compile_inverse_rules() -> Result<Rules, BenchError> {
    let spec = OntologySpec {
        id: "bench-inverse-closure/1".into(),
        types: vec!["iri".into()],
        base: BTreeMap::from([("owl_inv".into(), vec!["iri".into(), "iri".into()])]),
        derived: BTreeMap::from([("inv".into(), vec!["iri".into(), "iri".into()])]),
        rules: vec![
            json!([1, "fwd", "inv a b", "owl_inv a b"]),
            json!([1, "sym", "inv b a", "owl_inv a b"]),
        ],
    };
    Ok(Rules::compile(spec)?)
}

fn eval_closure(rules: &Rules, edges: &BTreeSet<Edge>) -> Result<BTreeSet<Edge>, BenchError> {
    let facts: Vec<(Atom, String)> = edges
        .iter()
        .map(|(a, b)| {
            (
                vec!["edge".into(), a.clone(), b.clone()],
                format!("{a}->{b}"),
            )
        })
        .collect();
    let model = rules.run(facts)?;
    let out = model
        .facts_of("reach")
        .iter()
        .map(|atom| (atom[1].clone(), atom[2].clone()))
        .collect();
    Ok(out)
}

fn evaluate_taxonomy(
    rules: &Rules,
    dataset: &str,
    rel_name: &str,
    edges: &BTreeSet<Edge>,
    out: &mut TrackOutput,
) -> Result<(usize, usize, usize), BenchError> {
    let expected = bfs_closure(edges);
    let actual = eval_closure(rules, edges)?;
    let tp = actual.intersection(&expected).count();
    let f1 = f1_score(tp, actual.len(), expected.len());
    let direct_tp = edges.intersection(&expected).count();
    let direct_f1 = f1_score(direct_tp, edges.len(), expected.len());

    out.metrics.push(MetricValue::from_score(
        format!("ontology.{dataset}.{rel_name}_closure_f1"),
        "ontology",
        dataset,
        f1,
        tp,
        expected.len(),
        format!(
            "direct={} closure={} direct_only_misses={}",
            edges.len(),
            expected.len(),
            expected.len().saturating_sub(edges.len())
        ),
    ));

    // Exhaustive single-edge retraction test
    let mut exact_runs = 0usize;
    let mut retained_via_alt = 0usize;
    for edge in edges {
        let mut remaining = edges.clone();
        remaining.remove(edge);
        let exp_rem = bfs_closure(&remaining);
        let act_rem = eval_closure(rules, &remaining)?;
        let ghosts = act_rem.difference(&exp_rem).count();
        out.gates.ghost_edges_after_retraction += ghosts;
        if act_rem == exp_rem {
            exact_runs += 1;
        }
        if act_rem.contains(edge) {
            retained_via_alt += 1;
        }
    }

    out.metrics.push(MetricValue::ratio(
        format!("ontology.{dataset}.{rel_name}_retraction_accuracy"),
        "ontology",
        dataset,
        exact_runs,
        edges.len(),
        format!(
            "retained_via_alternate_path={retained_via_alt}/{}",
            edges.len()
        ),
    ));

    if dataset == "dcmi_terms" && rel_name == "subproperty" {
        out.ablations.push(AblationComparison {
            id: "dcmi_subproperty_closure".into(),
            dataset: dataset.into(),
            baseline_label: "direct_only_f1".into(),
            baseline_value: direct_f1,
            axiomem_label: "datalog_closure_f1".into(),
            axiomem_value: f1,
            unit: "F1".into(),
            note: "Transitive subPropertyOf recovers indirect pairs missed by direct edges".into(),
        });
    }

    Ok((edges.len(), expected.len(), retained_via_alt))
}

pub fn run(datasets_dir: &Path) -> Result<TrackOutput, BenchError> {
    let mut out = TrackOutput::default();
    let closure_rules = compile_closure_rules()?;
    let inverse_rules = compile_inverse_rules()?;

    // 1. DCMI Metadata Terms (official dublincore.org Turtle)
    let dcmi_ttl = fs::read_to_string(datasets_dir.join("ontology/dcmi/dublin_core_terms.ttl"))?;
    let dcmi = parse_named_edges(&dcmi_ttl)?;
    if dcmi.total_triples < 600 || dcmi.subclass.is_empty() || dcmi.subprop.is_empty() {
        return Err(BenchError::Dataset(
            "unexpected DCMI triple/edge counts".into(),
        ));
    }
    evaluate_taxonomy(
        &closure_rules,
        "dcmi_terms",
        "subclass",
        &dcmi.subclass,
        &mut out,
    )?;
    evaluate_taxonomy(
        &closure_rules,
        "dcmi_terms",
        "subproperty",
        &dcmi.subprop,
        &mut out,
    )?;

    // DCMI governance replay via real SQLite TeamStore
    let tmp = TempDir::new()?;
    let db = tmp.path().join("dcmi-gov.sqlite");
    let case = research_scenario();
    case.apply(&db, None)?;
    let expected_gov = [
        ("pass2", "DONE", "DONE"),
        ("removeA", "REVIEW", "BLOCKED"),
        ("again", "DONE", "RECHECK"),
        ("finalVote", "DONE", "DONE"),
    ];
    let mut gov_ok = 0usize;
    let lead = TeamStore::open(&db, "lead")?;
    for (ev, want_c, want_r) in expected_gov {
        let n = case.index_of(ev);
        let board = lead.read("board", None, Some(n), Some(n), 0, 30)?;
        let tasks = board["data"]["tasks"].as_array().unwrap();
        let st = |id: &str| {
            tasks
                .iter()
                .find(|t| t["id"] == id)
                .and_then(|t| t["state"].as_str())
                .unwrap_or("")
        };
        if st("claim") == want_c && st("report") == want_r {
            gov_ok += 1;
        } else {
            out.gates.false_accepts += 1;
        }
    }
    out.metrics.push(MetricValue::ratio(
        "ontology.dcmi_terms.governance_replay",
        "ontology",
        "dcmi_terms",
        gov_ok,
        expected_gov.len(),
        "TeamStore lifecycle replay across pass2/removeA/again/finalVote",
    ));

    // 2. W3C PROV-O official ontology (multi-hop taxonomy + owl:inverseOf symmetry)
    let provo_ttl = fs::read_to_string(datasets_dir.join("ontology/w3c_prov_o/prov-o.ttl"))?;
    let provo = parse_named_edges(&provo_ttl)?;
    if provo.total_triples < 500 || provo.subclass.is_empty() || provo.subprop.is_empty() {
        return Err(BenchError::Dataset(
            "unexpected W3C PROV-O triple/edge counts".into(),
        ));
    }
    evaluate_taxonomy(
        &closure_rules,
        "w3c_prov_o",
        "subclass",
        &provo.subclass,
        &mut out,
    )?;
    evaluate_taxonomy(
        &closure_rules,
        "w3c_prov_o",
        "subproperty",
        &provo.subprop,
        &mut out,
    )?;

    // Inverse property symmetry closure
    let mut expected_inv = BTreeSet::new();
    for (a, b) in &provo.inverse {
        expected_inv.insert((a.clone(), b.clone()));
        expected_inv.insert((b.clone(), a.clone()));
    }
    let inv_facts: Vec<(Atom, String)> = provo
        .inverse
        .iter()
        .map(|(a, b)| {
            (
                vec!["owl_inv".into(), a.clone(), b.clone()],
                "prov-o".into(),
            )
        })
        .collect();
    let inv_model = inverse_rules.run(inv_facts)?;
    let actual_inv: BTreeSet<Edge> = inv_model
        .facts_of("inv")
        .iter()
        .map(|atom| (atom[1].clone(), atom[2].clone()))
        .collect();
    let inv_tp = actual_inv.intersection(&expected_inv).count();
    out.metrics.push(MetricValue::from_score(
        "ontology.w3c_prov_o.inverse_symmetry_f1",
        "ontology",
        "w3c_prov_o",
        f1_score(inv_tp, actual_inv.len(), expected_inv.len()),
        inv_tp,
        expected_inv.len(),
        format!(
            "owl:inverseOf pairs={} symmetric={}",
            provo.inverse.len(),
            expected_inv.len()
        ),
    ));

    Ok(out)
}
