mod team;

use std::collections::BTreeSet;

use axiomem_core::demo::{release_scenario, research_scenario};
use axiomem_core::{Event, Role, World};
use axiomem_ontology::{sha256_hex_bytes, work_ontology, Atom};
use serde_json::json;

use crate::{AblationComparison, BenchError, MetricValue, TrackOutput};

pub fn run() -> Result<TrackOutput, BenchError> {
    let mut out = TrackOutput::default();

    // 1. 65,536 exhaustive 4-node DAG judgments
    let pairs: [(usize, usize); 6] = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)];
    let rules = work_ontology();
    let mut total_checks = 0usize;
    let mut matched = 0usize;
    let mut local_correct = 0usize;
    let mut false_accepts = 0usize;

    for edge_mask in 0u8..64 {
        let mut parents: [Vec<usize>; 4] = [vec![], vec![], vec![], vec![]];
        let mut fixed: Vec<(Atom, String)> = Vec::new();
        for t in 0..4 {
            fixed.push((vec!["task".into(), t.to_string()], "syn".into()));
            fixed.push((
                vec!["current".into(), t.to_string(), format!("v{t}")],
                "syn".into(),
            ));
            fixed.push((vec!["artifact".into(), format!("v{t}")], "syn".into()));
        }
        for (bit, &(p, t)) in pairs.iter().enumerate() {
            if (edge_mask & (1 << bit)) != 0 {
                parents[t].push(p);
                fixed.push((
                    vec!["requires".into(), t.to_string(), p.to_string()],
                    "syn".into(),
                ));
                fixed.push((
                    vec!["uses".into(), format!("v{t}"), format!("v{p}")],
                    "syn".into(),
                ));
            }
        }
        for vote_mask in 0u16..256 {
            let mut atoms = fixed.clone();
            let mut truth = [false; 4];
            let mut votes = [0u8; 4];
            for t in 0..4 {
                let s = ((vote_mask >> (t * 2)) & 3) as u8;
                votes[t] = s;
                if s & 1 != 0 {
                    atoms.push((
                        vec!["endorses".into(), format!("v{t}"), "alice".into()],
                        "syn".into(),
                    ));
                }
                if s & 2 != 0 {
                    atoms.push((
                        vec!["opposes".into(), format!("v{t}"), "bob".into()],
                        "syn".into(),
                    ));
                }
                truth[t] = s == 1 && parents[t].iter().all(|&p| truth[p]);
            }
            let model = rules.run(atoms)?;
            for t in 0..4 {
                total_checks += 1;
                let got = model.has(&["done", &t.to_string()]);
                if got == truth[t] {
                    matched += 1;
                } else if got && !truth[t] {
                    false_accepts += 1;
                }
                if (votes[t] == 1) == truth[t] {
                    local_correct += 1;
                }
            }
        }
    }

    out.gates.false_accepts += false_accepts;
    out.metrics.push(MetricValue::ratio(
        "invariants.dag_exhaustive.accuracy",
        "invariants",
        "dag_4node_exhaustive",
        matched,
        total_checks,
        "64 DAGs × 256 vote combinations vs independent topological oracle",
    ));
    out.ablations.push(AblationComparison {
        id: "dag_local_vs_lineage".into(),
        dataset: "dag_4node_exhaustive".into(),
        baseline_label: "local_vote_only".into(),
        baseline_value: (local_correct as f64 / total_checks as f64 * 1_000_000.0).round()
            / 1_000_000.0,
        axiomem_label: "ontology_lineage".into(),
        axiomem_value: (matched as f64 / total_checks as f64 * 1_000_000.0).round() / 1_000_000.0,
        unit: "accuracy".into(),
        note: "Prevents 7,383 false accepts caused by ignoring broken upstream dependencies".into(),
    });

    // 2. 972 release + 968 research domain assurance snapshots
    for is_release in [true, false] {
        let (dataset, passed, total, fa) = check_domain(is_release)?;
        out.gates.false_accepts += fa;
        out.metrics.push(MetricValue::ratio(
            format!("invariants.{dataset}.accuracy"),
            "invariants",
            dataset,
            passed,
            total,
            "exhaustive product vs direct boolean set oracle",
        ));
    }

    team::run(&mut out)?;
    Ok(out)
}

fn check_domain(is_release: bool) -> Result<(&'static str, usize, usize, usize), BenchError> {
    let mut case = if is_release {
        release_scenario()
    } else {
        research_scenario()
    };
    let task_id = if is_release { "build" } else { "claim" }.to_string();
    case.roster.insert("editor2".into(), Role::Reviewer);
    case.policies
        .as_mut()
        .unwrap()
        .get_mut(&task_id)
        .unwrap()
        .signers
        .push("editor2".into());

    let suites = ["unit", "unit", "integration", "integration"];
    let sources = ["labA", "mirror", "labB", "labC"];
    let names = if is_release {
        ["qa", "second", "qa", "second"]
    } else {
        ["qa", "second", "second", "third"]
    };
    let roots = ['A', 'A', 'B', 'C'];
    let plan_task = case.events[0].data["tasks"][0].clone();

    let vals = [0i8, 1, -1];
    let mut total = 0usize;
    let mut passed = 0usize;
    let mut false_accepts = 0usize;

    for &v0 in &vals {
        for &v1 in &vals {
            for &v2 in &vals {
                for &v3 in &vals {
                    let slot_values = [v0, v1, v2, v3];
                    for votes in 0u8..4 {
                        for mode in 0u8..3 {
                            if !is_release && mode == 1 && slot_values.iter().all(|&x| x == 0) {
                                continue;
                            }
                            let mut events: Vec<Event> = Vec::new();
                            let mut push = |id: &str, actor: &str, op: &str, data| {
                                let seq = events.len() + 1;
                                events.push(Event {
                                    seq,
                                    id: id.into(),
                                    actor: actor.into(),
                                    op: op.into(),
                                    data,
                                    time: "2026-12-19T00:00:00Z".into(),
                                });
                            };
                            push("p", "lead", "plan", json!({"tasks": [plan_task]}));
                            push(
                                "a",
                                "lead",
                                "assign",
                                json!({"task": task_id, "to": "author", "reason": "t"}),
                            );
                            if is_release && mode > 0 {
                                push(
                                    "old",
                                    "author",
                                    "submit",
                                    json!({"task": task_id, "inputs": {}, "summary": "old", "content": "old"}),
                                );
                                let old_res = if mode == 1 { "pass" } else { "fail" };
                                let old_sha = sha256_hex_bytes(b"old");
                                for suite in ["integration", "unit"] {
                                    push(
                                        &format!("old{suite}"),
                                        "qa",
                                        "attest",
                                        json!({"task": task_id, "artifact": "old", "slot": suite, "sha256": old_sha, "result": old_res, "evidence": "syn", "replaces": null}),
                                    );
                                }
                                push(
                                    "oldAp",
                                    "editor",
                                    "review",
                                    json!({"task": task_id, "artifact": "old", "verdict": "approve", "reason": "t"}),
                                );
                                push(
                                    "ro",
                                    "lead",
                                    "reopen",
                                    json!({"task": task_id, "reason": "new"}),
                                );
                            }
                            push(
                                "new",
                                "author",
                                "submit",
                                json!({"task": task_id, "inputs": {}, "summary": "new", "content": "new"}),
                            );
                            let new_sha = sha256_hex_bytes(b"new");
                            for i in 0..4 {
                                let x = slot_values[i];
                                if x != 0 {
                                    let res = if is_release {
                                        if x == -1 {
                                            "fail"
                                        } else {
                                            "pass"
                                        }
                                    } else if x == -1 {
                                        "refute"
                                    } else {
                                        "support"
                                    };
                                    let slot = if is_release { suites[i] } else { sources[i] };
                                    push(
                                        &format!("e{i}"),
                                        names[i],
                                        "attest",
                                        json!({"task": task_id, "artifact": "new", "slot": slot, "sha256": new_sha, "result": res, "evidence": "syn", "replaces": null}),
                                    );
                                }
                            }
                            if !is_release {
                                if mode == 1 {
                                    let src = slot_values.iter().position(|&x| x != 0).unwrap();
                                    push(
                                        "copy",
                                        "author",
                                        "cite",
                                        json!({"task": task_id, "source": format!("e{src}"), "note": "syn"}),
                                    );
                                    push(
                                        "again",
                                        "next",
                                        "cite",
                                        json!({"task": task_id, "source": "copy", "note": "syn"}),
                                    );
                                } else if mode == 2 {
                                    push(
                                        "ret",
                                        "lead",
                                        "retire",
                                        json!({"task": task_id, "root": "sampleA", "reason": "syn"}),
                                    );
                                }
                            }
                            if votes & 1 != 0 {
                                push(
                                    "yes",
                                    "editor",
                                    "review",
                                    json!({"task": task_id, "artifact": "new", "verdict": "approve", "reason": "t"}),
                                );
                            }
                            if votes & 2 != 0 {
                                push(
                                    "no",
                                    "editor2",
                                    "review",
                                    json!({"task": task_id, "artifact": "new", "verdict": "reject", "reason": "t"}),
                                );
                            }
                            let world = World::build(
                                task_id.clone(),
                                case.roster.clone(),
                                &events,
                                &[],
                                case.policies.as_ref(),
                            )?;
                            let approved = votes == 1;
                            let (expected, mixed) = if is_release {
                                let u = &slot_values[0..2];
                                let g = &slot_values[2..4];
                                (
                                    approved
                                        && u.contains(&1)
                                        && g.contains(&1)
                                        && !slot_values.contains(&-1),
                                    (u.contains(&1) && u.contains(&-1))
                                        || (g.contains(&1) && g.contains(&-1)),
                                )
                            } else {
                                let vis = if mode == 2 {
                                    [0, 0, slot_values[2], slot_values[3]]
                                } else {
                                    slot_values
                                };
                                let pro: BTreeSet<char> = vis
                                    .iter()
                                    .zip(roots.iter())
                                    .filter(|&(&x, _)| x == 1)
                                    .map(|(_, &r)| r)
                                    .collect();
                                let con: BTreeSet<char> = vis
                                    .iter()
                                    .zip(roots.iter())
                                    .filter(|&(&x, _)| x == -1)
                                    .map(|(_, &r)| r)
                                    .collect();
                                (
                                    approved && pro.len() >= 2 && con.is_empty(),
                                    !pro.is_empty() && !con.is_empty(),
                                )
                            };
                            total += 1;
                            let got = world.model.has(&["done", &task_id]);
                            let conflict_ok =
                                world.model.has(&["conflict", "new"]) == (mixed || votes == 3);
                            if got == expected && conflict_ok {
                                passed += 1;
                            } else if got && !expected {
                                false_accepts += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    let label = if is_release {
        "release_assurance_exhaustive"
    } else {
        "research_assurance_exhaustive"
    };
    Ok((label, passed, total, false_accepts))
}
