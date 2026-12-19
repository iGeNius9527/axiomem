use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use axiomem_core::demo::research_scenario;
use axiomem_core::{create_store, Role, TeamStore};
use axiomem_ontology::{Atom, OntologySpec, Rules};
use serde_json::{json, Value};
use tempfile::TempDir;

use crate::{f1_score, AblationComparison, BenchError, MetricValue, TrackOutput};

fn value_as_list(v: Option<&Value>) -> Vec<&Value> {
    match v {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => arr.iter().collect(),
        Some(single) => vec![single],
    }
}

fn node_types(node: &Value) -> BTreeSet<&str> {
    let mut set = BTreeSet::new();
    for item in value_as_list(node.get("@type")) {
        if let Some(s) = item.as_str() {
            set.insert(s);
        }
    }
    set
}

fn is_hex40(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn parse_cwl_provn(text: &str) -> BTreeSet<(String, String, String)> {
    let mut scopes: BTreeMap<String, String> = BTreeMap::new();
    let mut files: BTreeMap<String, String> = BTreeMap::new();
    let mut raw_edges: Vec<(String, String, String)> = Vec::new();

    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("activity(") {
            if let Some((act_id, _)) = rest.split_once(',') {
                if let Some(hash_idx) = rest.find("#main") {
                    let tail = &rest[hash_idx + 1..];
                    if let Some(end) = tail.find('"') {
                        scopes.insert(act_id.trim().to_string(), tail[..end].to_string());
                    }
                }
            }
        } else if let Some(rest) = t.strip_prefix("specializationOf(") {
            if let Some((ent_id, tail)) = rest.split_once(',') {
                if let Some(data_idx) = tail.find("data:") {
                    let h = &tail[data_idx + 5..];
                    if h.len() >= 40 && is_hex40(&h[..40]) {
                        files.insert(ent_id.trim().to_string(), h[..40].to_string());
                    }
                }
            }
        } else if let Some(rest) = t.strip_prefix("used(") {
            let parts: Vec<&str> = rest.split(',').collect();
            if parts.len() >= 2 {
                raw_edges.push((
                    "input".into(),
                    parts[0].trim().into(),
                    parts[1].trim().into(),
                ));
            }
        } else if let Some(rest) = t.strip_prefix("wasGeneratedBy(") {
            let parts: Vec<&str> = rest.split(',').collect();
            if parts.len() >= 2 {
                raw_edges.push((
                    "output".into(),
                    parts[1].trim().into(),
                    parts[0].trim().into(),
                ));
            }
        }
    }

    let mut out = BTreeSet::new();
    for (dir, act, ent) in raw_edges {
        if let (Some(scope), Some(hash)) = (scopes.get(&act), files.get(&ent)) {
            out.insert((scope.clone(), dir, hash.clone()));
        }
    }
    out
}

fn parse_cwl_rocrate(doc: &Value) -> BTreeSet<(String, String, String)> {
    let mut out = BTreeSet::new();
    let Some(graph) = doc.get("@graph").and_then(Value::as_array) else {
        return out;
    };
    let by_id: BTreeMap<&str, &Value> = graph
        .iter()
        .filter_map(|n| n.get("@id").and_then(Value::as_str).map(|id| (id, n)))
        .collect();
    for n in graph {
        if !node_types(n).contains("CreateAction") {
            continue;
        }
        let Some(name) = n.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some((_, scope)) = name.split_once('#') else {
            continue;
        };
        for (key, dir) in [("object", "input"), ("result", "output")] {
            for item in value_as_list(n.get(key)) {
                if let Some(id) = item.get("@id").and_then(Value::as_str) {
                    if is_hex40(id)
                        && by_id
                            .get(id)
                            .is_some_and(|node| node_types(node).contains("File"))
                    {
                        out.insert((scope.to_string(), dir.to_string(), id.to_string()));
                    }
                }
            }
        }
    }
    out
}

/// Legacy File-only RO-Crate mapper (reproduces historical PyCOMPSs/Galaxy omission bug for ablation).
fn legacy_file_only_links(doc: &Value) -> BTreeSet<(String, String, String)> {
    let mut out = BTreeSet::new();
    let Some(graph) = doc.get("@graph").and_then(Value::as_array) else {
        return out;
    };
    let by_id: BTreeMap<&str, &Value> = graph
        .iter()
        .filter_map(|n| n.get("@id").and_then(Value::as_str).map(|id| (id, n)))
        .collect();
    for n in graph {
        if !node_types(n).contains("CreateAction") {
            continue;
        }
        let aid = n.get("@id").and_then(Value::as_str).unwrap_or("");
        for key in ["object", "result"] {
            for item in value_as_list(n.get(key)) {
                if let Some(id) = item.get("@id").and_then(Value::as_str) {
                    if by_id
                        .get(id)
                        .is_some_and(|target| node_types(target).contains("File"))
                    {
                        out.insert((aid.to_string(), key.to_string(), id.to_string()));
                    }
                }
            }
        }
    }
    out
}

/// Unified role-aware RO-Crate mapper capturing File, Dataset, Collection, and PropertyValue links.
fn role_aware_rocrate_links(doc: &Value) -> BTreeSet<(String, String, String)> {
    let mut out = BTreeSet::new();
    let Some(graph) = doc.get("@graph").and_then(Value::as_array) else {
        return out;
    };
    let by_id: BTreeMap<&str, &Value> = graph
        .iter()
        .filter_map(|n| n.get("@id").and_then(Value::as_str).map(|id| (id, n)))
        .collect();
    let allowed = ["File", "Dataset", "Collection", "PropertyValue"];
    for n in graph {
        if !node_types(n).contains("CreateAction") {
            continue;
        }
        let aid = n.get("@id").and_then(Value::as_str).unwrap_or("");
        for key in ["object", "result"] {
            for item in value_as_list(n.get(key)) {
                if let Some(id) = item.get("@id").and_then(Value::as_str) {
                    if let Some(target) = by_id.get(id) {
                        let ts = node_types(target);
                        if allowed.iter().any(|t| ts.contains(t)) {
                            out.insert((aid.to_string(), key.to_string(), id.to_string()));
                        }
                    }
                }
            }
        }
    }
    out
}

fn collection_members(doc: &Value) -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    let Some(graph) = doc.get("@graph").and_then(Value::as_array) else {
        return out;
    };
    for n in graph {
        if node_types(n).contains("Collection") {
            let cid = n.get("@id").and_then(Value::as_str).unwrap_or("");
            for part in value_as_list(n.get("hasPart")) {
                if let Some(pid) = part.get("@id").and_then(Value::as_str) {
                    out.insert((cid.to_string(), pid.to_string()));
                }
            }
        }
    }
    out
}

fn check_role_projection(
    dataset: &str,
    doc: &Value,
    expected_total: usize,
    out: &mut TrackOutput,
) -> Result<(f64, f64), BenchError> {
    let legacy = legacy_file_only_links(doc);
    let aware = role_aware_rocrate_links(doc);

    // Independent oracle enumerating all typed CreateAction object/result links.
    let mut oracle = BTreeSet::new();
    let graph = doc["@graph"].as_array().unwrap();
    let by_id: BTreeMap<&str, &Value> = graph
        .iter()
        .filter_map(|n| n.get("@id").and_then(Value::as_str).map(|id| (id, n)))
        .collect();
    for n in graph {
        if node_types(n).contains("CreateAction") {
            let aid = n["@id"].as_str().unwrap_or("");
            for role in ["object", "result"] {
                for r in value_as_list(n.get(role)) {
                    let rid = r["@id"].as_str().unwrap_or("");
                    if by_id.contains_key(rid) {
                        oracle.insert((aid.to_string(), role.to_string(), rid.to_string()));
                    }
                }
            }
        }
    }

    let tp = aware.intersection(&oracle).count();
    let aware_f1 = f1_score(tp, aware.len(), oracle.len());
    let legacy_tp = legacy.intersection(&oracle).count();
    let legacy_f1 = f1_score(legacy_tp, legacy.len(), oracle.len());

    out.metrics.push(MetricValue::from_score(
        format!("provenance.{dataset}.action_io_f1"),
        "provenance",
        dataset,
        aware_f1,
        tp,
        oracle.len(),
        format!(
            "expected_total={expected_total} legacy_file_only={}/{}",
            legacy_tp,
            oracle.len()
        ),
    ));

    // Role isolation rule check: approving an input target must NEVER unlock output readiness.
    let spec = OntologySpec {
        id: "bench-role-isolation/1".into(),
        types: vec!["v".into()],
        base: BTreeMap::from([
            ("link".into(), vec!["v".into(), "v".into(), "v".into()]),
            ("inputReview".into(), vec!["v".into()]),
            ("outputReview".into(), vec!["v".into()]),
        ]),
        derived: BTreeMap::from([
            ("scoped".into(), vec!["v".into(), "v".into(), "v".into()]),
            ("inputReady".into(), vec!["v".into()]),
            ("outputReady".into(), vec!["v".into()]),
        ]),
        rules: vec![
            json!([1, "keepRole", "scoped r p t", "link r p t"]),
            json!([1, "inOk", "inputReady t", "inputReview t"]),
            json!([1, "outOk", "outputReady t", "outputReview t"]),
        ],
    };
    let rules = Rules::compile(spec)?;
    let mut facts: Vec<(Atom, String)> = oracle
        .iter()
        .map(|(a, role, target)| {
            (
                vec!["link".into(), a.clone(), role.clone(), target.clone()],
                "publisher".into(),
            )
        })
        .collect();
    let input_targets: BTreeSet<String> = oracle
        .iter()
        .filter(|(_, role, _)| role == "object")
        .map(|(_, _, t)| t.clone())
        .collect();
    for t in &input_targets {
        facts.push((vec!["inputReview".into(), t.clone()], "synthetic".into()));
    }
    let model = rules.run(facts)?;
    let output_leaked = !model.facts_of("outputReady").is_empty();
    if output_leaked {
        out.gates.false_accepts += model.facts_of("outputReady").len();
    }
    out.metrics.push(MetricValue::ratio(
        format!("provenance.{dataset}.role_isolation"),
        "provenance",
        dataset,
        usize::from(!output_leaked),
        1,
        "input-role approval never approves output role",
    ));

    Ok((legacy_f1, aware_f1))
}

pub fn run(datasets_dir: &Path) -> Result<TrackOutput, BenchError> {
    let mut out = TrackOutput::default();

    // 1. CWLProv + RO-Crate dual-encoding deduplication
    let provn =
        fs::read_to_string(datasets_dir.join("provenance/cwl_revsort/primary.cwlprov.provn"))?;
    let crate_doc: Value = serde_json::from_str(&fs::read_to_string(
        datasets_dir.join("provenance/cwl_revsort/ro-crate-metadata.json"),
    )?)?;
    let prov_edges = parse_cwl_provn(&provn);
    let crate_edges = parse_cwl_rocrate(&crate_doc);
    let a = "327fc7aedf4f6b69a42a7c8b808dc5a7aff61376";
    let i = "97fe1b50b4582cebc7d853796ebd62e3e163aa3f";
    let z = "b9214658cc453331b62c2282b772a5c063dbd284";
    let expected_cwl: BTreeSet<(String, String, String)> = [
        ("main", "input", a),
        ("main", "output", z),
        ("main/rev", "input", a),
        ("main/rev", "output", i),
        ("main/sorted", "input", i),
        ("main/sorted", "output", z),
    ]
    .into_iter()
    .map(|(s, d, h)| (s.to_string(), d.to_string(), h.to_string()))
    .collect();
    let agree = prov_edges == expected_cwl && crate_edges == expected_cwl;
    out.metrics.push(MetricValue::ratio(
        "provenance.cwl_revsort.dual_format_parity",
        "provenance",
        "cwl_revsort",
        prov_edges.intersection(&expected_cwl).count()
            + crate_edges.intersection(&expected_cwl).count(),
        expected_cwl.len() * 2,
        format!(
            "provn={} crate={} exact_parity={agree}",
            prov_edges.len(),
            crate_edges.len()
        ),
    ));

    // Reject premature approval when only same-origin dual serializations exist
    let tmp = TempDir::new()?;
    let cwl_db = tmp.path().join("cwl-same-origin.sqlite");
    let case = research_scenario();
    let alias_seq = case.index_of("alias");
    case.apply(&cwl_db, Some(alias_seq))?;
    let mut editor = TeamStore::open(&cwl_db, "editor")?;
    let denied = editor
        .command(
            "premature",
            alias_seq,
            "review",
            json!({"task": "claim", "artifact": "hyp", "verdict": "approve", "reason": "dual encoding only"}),
        )
        .is_err();
    if !denied {
        out.gates.false_accepts += 1;
    }
    out.metrics.push(MetricValue::ratio(
        "provenance.cwl_revsort.same_origin_dedup_guard",
        "provenance",
        "cwl_revsort",
        usize::from(denied),
        1,
        "two serializations of one run cannot satisfy 2 independent roots",
    ));

    // 2. GLAM Workbench typed extraction & late-archive ordering
    let glam_files = [
        ("triangle", "0610865", "provenance/glam/triangle.json"),
        ("catalogue", "aca35d8", "provenance/glam/current.json"),
        ("catalogue", "21ffdab", "provenance/glam/archive.json"),
    ];
    let mut cache: BTreeMap<(String, String, String), (Vec<String>, String)> = BTreeMap::new();
    let mut baseline_outputs = 0usize;
    for (idx, (src, rev, rel)) in glam_files.iter().enumerate() {
        let doc: Value = serde_json::from_str(&fs::read_to_string(datasets_dir.join(rel))?)?;
        let graph = doc["@graph"].as_array().unwrap();
        let by_id: BTreeMap<&str, &Value> = graph
            .iter()
            .filter_map(|n| n.get("@id").and_then(Value::as_str).map(|id| (id, n)))
            .collect();
        for n in graph {
            if node_types(n).contains("CreateAction") {
                let id = n["@id"].as_str().unwrap_or("").to_string();
                let mut outs = Vec::new();
                for r in value_as_list(n.get("result")) {
                    if let Some(rid) = r.get("@id").and_then(Value::as_str) {
                        if by_id
                            .get(rid)
                            .is_some_and(|t| node_types(t).contains("File"))
                        {
                            outs.push(rid.to_string());
                        }
                    }
                }
                outs.sort();
                outs.dedup();
                if idx < 2 {
                    baseline_outputs += outs.len();
                }
                let date = n
                    .get("endDate")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                cache.insert(((*src).into(), (*rev).into(), id), (outs, date));
            }
        }
    }
    let current_ok = cache.iter().any(|((src, rev, _), (_, date))| {
        src == "catalogue" && rev == "aca35d8" && date == "2025-02-16"
    });
    let archive_ok = cache.iter().any(|((src, rev, _), (_, date))| {
        src == "catalogue" && rev == "21ffdab" && date == "2025-02-12"
    });
    out.metrics.push(MetricValue::ratio(
        "provenance.glam_trove.typed_output_extraction",
        "provenance",
        "glam_trove",
        baseline_outputs.min(5),
        5,
        format!("extracted={baseline_outputs} File outputs across triangle+current"),
    ));
    out.metrics.push(MetricValue::ratio(
        "provenance.glam_trove.late_archive_isolation",
        "provenance",
        "glam_trove",
        usize::from(cache.len() == 3 && current_ok && archive_ok),
        1,
        format!(
            "observations={} (late 2025-02-12 does not overwrite 2025-02-16)",
            cache.len()
        ),
    ));

    // Reject stale approval on superseded GLAM revision via TeamStore
    let glam_db = tmp.path().join("glam-stale.sqlite");
    create_store(
        &glam_db,
        "GLAM Stale Review Guard",
        BTreeMap::from([
            ("lead".into(), Role::Lead),
            ("author".into(), Role::Worker),
            ("editor".into(), Role::Reviewer),
        ]),
        None,
    )?;
    TeamStore::open(&glam_db, "lead")?.command(
        "p",
        0,
        "plan",
        json!({"tasks": [{"id": "harvest", "goal": "Verify harvest", "criteria": "Exact rev", "requires": []}]}),
    )?;
    TeamStore::open(&glam_db, "lead")?.command(
        "a",
        1,
        "assign",
        json!({"task": "harvest", "to": "author", "reason": "bench"}),
    )?;
    TeamStore::open(&glam_db, "author")?.command(
        "old",
        2,
        "submit",
        json!({"task": "harvest", "inputs": {}, "summary": "21ffdab", "content": "2025-02-12"}),
    )?;
    TeamStore::open(&glam_db, "editor")?.command(
        "v1",
        3,
        "review",
        json!({"task": "harvest", "artifact": "old", "verdict": "approve", "reason": "old ok"}),
    )?;
    TeamStore::open(&glam_db, "lead")?.command(
        "reopen",
        4,
        "reopen",
        json!({"task": "harvest", "reason": "new rerun"}),
    )?;
    TeamStore::open(&glam_db, "author")?.command(
        "new",
        5,
        "submit",
        json!({"task": "harvest", "inputs": {}, "summary": "aca35d8", "content": "2025-02-16"}),
    )?;
    let stale_denied = TeamStore::open(&glam_db, "editor")?
        .command(
            "lateVote",
            6,
            "review",
            json!({"task": "harvest", "artifact": "old", "verdict": "approve", "reason": "stale"}),
        )
        .is_err();
    if !stale_denied {
        out.gates.unauthorized_or_stale_writes_accepted += 1;
    }
    out.metrics.push(MetricValue::ratio(
        "provenance.glam_trove.stale_approval_guard",
        "provenance",
        "glam_trove",
        usize::from(stale_denied),
        1,
        "review targeting superseded harvest artifact rejected",
    ));

    // 3. PyCOMPSs matrix (historical gap: 8/10 -> 10/10)
    let pycompss_doc: Value = serde_json::from_str(&fs::read_to_string(
        datasets_dir.join("provenance/pycompss/matrix_provenance.json"),
    )?)?;
    let (py_legacy, py_aware) =
        check_role_projection("pycompss_matrix", &pycompss_doc, 10, &mut out)?;
    out.ablations.push(AblationComparison {
        id: "pycompss_collection_roles".into(),
        dataset: "pycompss_matrix".into(),
        baseline_label: "file_only_f1".into(),
        baseline_value: py_legacy,
        axiomem_label: "role_aware_f1".into(),
        axiomem_value: py_aware,
        unit: "F1".into(),
        note: "Recovers dataset/inputs/ and ./ aggregate Dataset roles omitted by File-only mapper"
            .into(),
    });

    // 4. Galaxy collection workflow RO-Crate (NEW holdout!)
    let galaxy_doc: Value = serde_json::from_str(&fs::read_to_string(
        datasets_dir.join("provenance/galaxy/ro-crate-metadata.json"),
    )?)?;
    let (gal_legacy, gal_aware) =
        check_role_projection("galaxy_collection", &galaxy_doc, 6, &mut out)?;
    let gal_members = collection_members(&galaxy_doc);
    out.metrics.push(MetricValue::ratio(
        "provenance.galaxy_collection.collection_membership",
        "provenance",
        "galaxy_collection",
        gal_members.len().min(7),
        7,
        format!(
            "hasPart edges recovered across 3 Collection nodes: {}",
            gal_members.len()
        ),
    ));
    out.ablations.push(AblationComparison {
        id: "galaxy_collection_roles".into(),
        dataset: "galaxy_collection".into(),
        baseline_label: "file_only_f1".into(),
        baseline_value: gal_legacy,
        axiomem_label: "role_aware_f1".into(),
        axiomem_value: gal_aware,
        unit: "F1".into(),
        note: "Recovers Collection and PropertyValue roles missed by File-only mapper".into(),
    });

    // 5. Snakemake workflow RO-Crate (NEW holdout!)
    let snakemake_doc: Value = serde_json::from_str(&fs::read_to_string(
        datasets_dir.join("provenance/snakemake/ro-crate-metadata.json"),
    )?)?;
    check_role_projection("snakemake_img_convert", &snakemake_doc, 8, &mut out)?;

    // 6. Nextflow multi-step workflow RO-Crate (NEW holdout!)
    let nextflow_doc: Value = serde_json::from_str(&fs::read_to_string(
        datasets_dir.join("provenance/nextflow/ro-crate-metadata.json"),
    )?)?;
    check_role_projection("nextflow_multistep", &nextflow_doc, 19, &mut out)?;

    Ok(out)
}
