use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use axiomem_ontology::{Atom, OntologySpec, Rules};
use oxrdf::{NamedNode, NamedOrBlankNode, Term, Triple};
use oxttl::TurtleParser;
use serde_json::json;

use crate::{AblationComparison, BenchError, MetricValue, TrackOutput};

const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
const RDF_STATEMENT: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#Statement";
const RDF_SUBJECT: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#subject";
const RDF_PREDICATE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#predicate";
const RDF_OBJECT: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#object";

fn parse_strict(ttl: &str) -> Result<Vec<Triple>, String> {
    let parser = TurtleParser::new()
        .with_base_iri("http://example.org/base/")
        .map_err(|e| e.to_string())?;
    let mut triples = Vec::new();
    for res in parser.for_slice(ttl.as_bytes()) {
        triples.push(res.map_err(|e| e.to_string())?);
    }
    Ok(triples)
}

fn parse_prefixes(ttl: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in ttl.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("@prefix ") {
            if let Some((prefix, tail)) = rest.split_once(':') {
                let prefix = prefix.trim();
                if let (Some(lt), Some(gt)) = (tail.find('<'), tail.find('>')) {
                    if !prefix.is_empty() && lt < gt {
                        map.insert(prefix.to_string(), tail[lt + 1..gt].to_string());
                    }
                }
            }
        }
    }
    map
}

fn expand_curie(token: &str, prefixes: &BTreeMap<String, String>) -> Option<String> {
    let (p, local) = token.split_once(':')?;
    prefixes.get(p).map(|base| format!("{base}{local}"))
}

fn extract_rich_curie_tuples(rich: &str) -> Vec<(String, String, String)> {
    let mut cur_s = None;
    let mut cur_p = None;
    let mut out = Vec::new();
    for line in rich.lines() {
        let t = line.trim().trim_end_matches([';', '.']).trim();
        if let Some(v) = t.strip_prefix("rdf:subject ") {
            cur_s = Some(v.trim().to_string());
        } else if let Some(v) = t.strip_prefix("rdf:predicate ") {
            cur_p = Some(v.trim().to_string());
        } else if let Some(v) = t.strip_prefix("rdf:object ") {
            let cur_o = v.trim().to_string();
            if let (Some(s), Some(p)) = (cur_s.take(), cur_p.take()) {
                out.push((s, p, cur_o));
            }
        }
    }
    out
}

pub fn run(datasets_dir: &Path) -> Result<TrackOutput, BenchError> {
    let mut out = TrackOutput::default();
    let base = datasets_dir.join("dirty_rdf/csiro");
    let header = fs::read_to_string(base.join("header.ttl"))?;
    let flat = fs::read_to_string(base.join("example-data-unreified.ttl"))?;
    let rich = fs::read_to_string(base.join("example-data.ttl"))?;
    let data = fs::read_to_string(base.join("data.ttl"))?;

    // 1. Strict fail-closed rejection of unbound prefixes
    let bad_inputs = [
        ("example-data.ttl", rich.clone()),
        ("header+example-data.ttl", format!("{header}\n{rich}")),
        ("data.ttl", data.clone()),
    ];
    let mut rejected = 0usize;
    for (_, content) in &bad_inputs {
        if parse_strict(content).is_err() {
            rejected += 1;
        }
    }
    out.metrics.push(MetricValue::ratio(
        "dirty_rdf.csiro_agiftcrsth.unbound_prefix_rejection",
        "dirty_rdf",
        "csiro_agiftcrsth",
        rejected,
        bad_inputs.len(),
        "oxttl strictly rejects files missing required @prefix declarations",
    ));

    // 2. Exact IRI disambiguation (short tokens look identical: 5/5, exact IRIs differ: 0/5)
    let flat_triples = parse_strict(&flat).map_err(BenchError::Dataset)?;
    let flat_set: BTreeSet<(String, String, String)> = flat_triples
        .iter()
        .filter_map(|t| match (&t.subject, &t.object) {
            (NamedOrBlankNode::NamedNode(s), Term::NamedNode(o)) => Some((
                s.as_str().into(),
                t.predicate.as_str().into(),
                o.as_str().into(),
            )),
            _ => None,
        })
        .collect();
    let header_prefixes = parse_prefixes(&header);
    let expanded_rich: BTreeSet<(String, String, String)> = extract_rich_curie_tuples(&rich)
        .into_iter()
        .filter_map(|(s, p, o)| {
            Some((
                expand_curie(&s, &header_prefixes)?,
                expand_curie(&p, &header_prefixes)?,
                expand_curie(&o, &header_prefixes)?,
            ))
        })
        .collect();
    let false_exact_matches = expanded_rich.intersection(&flat_set).count();
    out.metrics.push(MetricValue::ratio(
        "dirty_rdf.csiro_agiftcrsth.exact_iri_disambiguation",
        "dirty_rdf",
        "csiro_agiftcrsth",
        usize::from(flat_set.len() == 5 && expanded_rich.len() == 5 && false_exact_matches == 0),
        1,
        format!("crsth/ vs crs-th/ yields {false_exact_matches} false exact matches"),
    ));

    // 3. Reified statement quarantine (admit strictly 1-subject, 1-predicate, 1-object)
    let joined_ttl = format!("{header}\n{data}");
    let joined = parse_strict(&joined_ttl).map_err(BenchError::Dataset)?;
    let mut stmt_ids: BTreeSet<String> = BTreeSet::new();
    let mut subj_map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut pred_map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut obj_map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let rdf_type = NamedNode::new_unchecked(RDF_TYPE);
    let rdf_stmt = Term::NamedNode(NamedNode::new_unchecked(RDF_STATEMENT));

    for t in &joined {
        let NamedOrBlankNode::NamedNode(s) = &t.subject else {
            continue;
        };
        let sid = s.as_str();
        if t.predicate == rdf_type && t.object == rdf_stmt {
            stmt_ids.insert(sid.to_string());
        } else if t.predicate.as_str() == RDF_SUBJECT {
            if let Term::NamedNode(v) = &t.object {
                subj_map
                    .entry(sid.to_string())
                    .or_default()
                    .insert(v.as_str().into());
            }
        } else if t.predicate.as_str() == RDF_PREDICATE {
            if let Term::NamedNode(v) = &t.object {
                pred_map
                    .entry(sid.to_string())
                    .or_default()
                    .insert(v.as_str().into());
            }
        } else if t.predicate.as_str() == RDF_OBJECT {
            if let Term::NamedNode(v) = &t.object {
                obj_map
                    .entry(sid.to_string())
                    .or_default()
                    .insert(v.as_str().into());
            }
        }
    }

    let mut clean: Vec<(String, String, String, String)> = Vec::new();
    let mut quarantined: Vec<(String, [usize; 3])> = Vec::new();
    let mut naive_cross_edges = 0usize;
    for sid in &stmt_ids {
        let ss = subj_map.get(sid);
        let ps = pred_map.get(sid);
        let os = obj_map.get(sid);
        let lens = [
            ss.map_or(0, BTreeSet::len),
            ps.map_or(0, BTreeSet::len),
            os.map_or(0, BTreeSet::len),
        ];
        if lens == [1, 1, 1] {
            clean.push((
                sid.clone(),
                ss.unwrap().iter().next().unwrap().clone(),
                ps.unwrap().iter().next().unwrap().clone(),
                os.unwrap().iter().next().unwrap().clone(),
            ));
        } else {
            quarantined.push((sid.clone(), lens));
            naive_cross_edges += lens[0] * lens[1] * lens[2];
        }
    }

    let caught_174 = quarantined
        .iter()
        .any(|(id, lens)| id.ends_with("/174") && *lens == [2, 1, 2]);
    let quarantine_ok = clean.len() == 408 && quarantined.len() == 1 && caught_174;
    if !quarantine_ok {
        out.gates.ambiguous_statements_admitted += 1;
    }
    out.metrics.push(MetricValue::ratio(
        "dirty_rdf.csiro_agiftcrsth.ambiguous_statement_quarantine",
        "dirty_rdf",
        "csiro_agiftcrsth",
        usize::from(quarantine_ok),
        1,
        format!(
            "triples={} clean={} quarantined={}",
            joined.len(),
            clean.len(),
            quarantined.len()
        ),
    ));
    out.ablations.push(AblationComparison {
        id: "csiro_174_phantom_edges".into(),
        dataset: "csiro_agiftcrsth".into(),
        baseline_label: "naive_cross_product".into(),
        baseline_value: naive_cross_edges as f64,
        axiomem_label: "strict_quarantine".into(),
        axiomem_value: 0.0,
        unit: "phantom_edges".into(),
        note: "Statement/174 has cardinality [2,1,2]; strict quarantine emits 0 fabricated edges"
            .into(),
    });

    // 4. Support-level retraction: retracting the sole valid supporting statement removes the active link
    let spec = OntologySpec {
        id: "bench-support-retraction/1".into(),
        types: vec!["id".into(), "iri".into()],
        base: BTreeMap::from([
            (
                "stated".into(),
                vec!["id".into(), "iri".into(), "iri".into(), "iri".into()],
            ),
            ("retracted".into(), vec!["id".into()]),
        ]),
        derived: BTreeMap::from([(
            "active_link".into(),
            vec!["iri".into(), "iri".into(), "iri".into()],
        )]),
        rules: vec![json!([
            1,
            "supported",
            "active_link s p o",
            "stated id s p o",
            "!retracted id"
        ])],
    };
    let rules = Rules::compile(spec)?;
    let target = &clean[0];
    let mut facts: Vec<(Atom, String)> = vec![(
        vec![
            "stated".into(),
            target.0.clone(),
            target.1.clone(),
            target.2.clone(),
            target.3.clone(),
        ],
        target.0.clone(),
    )];
    let before = rules.run(facts.clone())?;
    let active_before = before.has(&["active_link", &target.1, &target.2, &target.3]);
    facts.push((vec!["retracted".into(), target.0.clone()], "revoke".into()));
    let after = rules.run(facts)?;
    let active_after = after.has(&["active_link", &target.1, &target.2, &target.3]);
    if active_after {
        out.gates.ghost_edges_after_retraction += 1;
    }
    out.metrics.push(MetricValue::ratio(
        "dirty_rdf.csiro_agiftcrsth.support_level_retraction",
        "dirty_rdf",
        "csiro_agiftcrsth",
        usize::from(active_before && !active_after),
        1,
        "retracting sole admitted statement removes active_link with 0 ghost edges",
    ));

    Ok(out)
}
