use std::collections::{BTreeMap, BTreeSet};

use axiomem_core::demo::{release_scenario, research_scenario};
use axiomem_core::{Event, Role, World};
use axiomem_ontology::{sha256_hex_bytes, work_ontology, Atom};
use serde_json::json;

/// Exhaustive check across all 64 forward 4-node DAGs × 256 vote states =
/// 16,384 snapshots and 65,536 task usability judgments against an independent
/// topological oracle.
#[test]
fn exhaustive_65536_dag_task_judgments() {
    let pairs: [(usize, usize); 6] = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)];
    let mut graphs = 0usize;
    let mut snapshots = 0usize;
    let mut task_checks = 0usize;
    let mut usable = 0usize;
    let mut local_only_errors = 0usize;
    let mut ontology_errors = 0usize;

    let rules = work_ontology();

    for edge_mask in 0u8..64 {
        graphs += 1;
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
                // Independent topological oracle (no Datalog rules).
                truth[t] = s == 1 && parents[t].iter().all(|&p| truth[p]);
            }

            let model = rules.run(atoms).unwrap();
            snapshots += 1;
            for t in 0..4 {
                task_checks += 1;
                if truth[t] {
                    usable += 1;
                }
                if model.has(&["done", &t.to_string()]) != truth[t] {
                    ontology_errors += 1;
                }
                if (votes[t] == 1) != truth[t] {
                    local_only_errors += 1;
                }
            }
        }
    }

    assert_eq!(graphs, 64);
    assert_eq!(snapshots, 16_384);
    assert_eq!(task_checks, 65_536);
    assert_eq!(usable, 9_001);
    assert_eq!(local_only_errors, 7_383);
    assert_eq!(ontology_errors, 0);
}

fn check_domain_product(is_release: bool) -> (usize, usize) {
    let mut case = if is_release {
        release_scenario()
    } else {
        research_scenario()
    };
    let task_id = if is_release { "build" } else { "claim" }.to_string();
    case.roster.insert("editor2".into(), Role::Reviewer);
    let policies = case.policies.as_mut().unwrap();
    policies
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
    let mut snapshots = 0usize;
    let mut expected_usable = 0usize;
    let mut false_accepts = 0usize;
    let mut false_blocks = 0usize;
    let mut wrong_conflicts = 0usize;

    for &v0 in &vals {
        for &v1 in &vals {
            for &v2 in &vals {
                for &v3 in &vals {
                    let slot_values = [v0, v1, v2, v3];
                    for votes in 0u8..4 {
                        for mode in 0u8..3 {
                            if !is_release && mode == 1 && slot_values.iter().all(|&x| x == 0) {
                                continue; // no legal citation target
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
                                json!({"task": task_id, "to": "author", "reason": "test"}),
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
                                        json!({
                                            "task": task_id, "artifact": "old", "slot": suite,
                                            "sha256": old_sha, "result": old_res,
                                            "evidence": "synthetic", "replaces": null
                                        }),
                                    );
                                }
                                push(
                                    "oldApproval",
                                    "editor",
                                    "review",
                                    json!({"task": task_id, "artifact": "old", "verdict": "approve", "reason": "test"}),
                                );
                                push(
                                    "reopen",
                                    "lead",
                                    "reopen",
                                    json!({"task": task_id, "reason": "new version"}),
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
                                        json!({
                                            "task": task_id, "artifact": "new", "slot": slot,
                                            "sha256": new_sha, "result": res,
                                            "evidence": "synthetic", "replaces": null
                                        }),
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
                                        json!({"task": task_id, "source": format!("e{src}"), "note": "synthetic"}),
                                    );
                                    push(
                                        "again",
                                        "next",
                                        "cite",
                                        json!({"task": task_id, "source": "copy", "note": "synthetic"}),
                                    );
                                } else if mode == 2 {
                                    push(
                                        "retire",
                                        "lead",
                                        "retire",
                                        json!({"task": task_id, "root": "sampleA", "reason": "synthetic"}),
                                    );
                                }
                            }
                            if votes & 1 != 0 {
                                push(
                                    "yes",
                                    "editor",
                                    "review",
                                    json!({"task": task_id, "artifact": "new", "verdict": "approve", "reason": "test"}),
                                );
                            }
                            if votes & 2 != 0 {
                                push(
                                    "no",
                                    "editor2",
                                    "review",
                                    json!({"task": task_id, "artifact": "new", "verdict": "reject", "reason": "test"}),
                                );
                            }

                            let world = World::build(
                                task_id.clone(),
                                case.roster.clone(),
                                &events,
                                &[],
                                case.policies.as_ref(),
                            )
                            .unwrap();

                            // Independent boolean set oracle
                            let approved = votes == 1;
                            let (expected, mixed) = if is_release {
                                let unit = &slot_values[0..2];
                                let integ = &slot_values[2..4];
                                let tests = unit.contains(&1) && integ.contains(&1);
                                let neg = slot_values.contains(&-1);
                                let mix = (unit.contains(&1) && unit.contains(&-1))
                                    || (integ.contains(&1) && integ.contains(&-1));
                                (approved && tests && !neg, mix)
                            } else {
                                let visible = if mode == 2 {
                                    [0, 0, slot_values[2], slot_values[3]]
                                } else {
                                    slot_values
                                };
                                let pro: BTreeSet<char> = visible
                                    .iter()
                                    .zip(roots.iter())
                                    .filter(|&(&x, _)| x == 1)
                                    .map(|(_, &r)| r)
                                    .collect();
                                let con: BTreeSet<char> = visible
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

                            let actual = world.model.has(&["done", &task_id]);
                            snapshots += 1;
                            if expected {
                                expected_usable += 1;
                            }
                            if actual && !expected {
                                false_accepts += 1;
                            }
                            if !actual && expected {
                                false_blocks += 1;
                            }
                            if world.model.has(&["conflict", "new"]) != (mixed || votes == 3) {
                                wrong_conflicts += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    assert_eq!(false_accepts, 0);
    assert_eq!(false_blocks, 0);
    assert_eq!(wrong_conflicts, 0);
    let _ = BTreeMap::<String, String>::new();
    (snapshots, expected_usable)
}

#[test]
fn exhaustive_1940_domain_assurance_snapshots() {
    let (rel_n, rel_ok) = check_domain_product(true);
    let (res_n, res_ok) = check_domain_product(false);
    assert_eq!((rel_n, rel_ok), (972, 27));
    assert_eq!((res_n, res_ok), (968, 29));
}
