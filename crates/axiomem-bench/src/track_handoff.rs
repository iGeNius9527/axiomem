use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Barrier};
use std::thread;

use axiomem_core::demo::{release_scenario, research_scenario, workflow_scenario};
use axiomem_core::{create_store, Role, TaskPolicy, TeamStore};
use axiomem_ontology::sha256_hex_bytes;
use serde_json::{json, Value};
use tempfile::TempDir;

use crate::{round6, AblationComparison, BenchError, MetricValue, TrackOutput};

const BRIEF_MAX_BYTES: usize = 960;

struct BriefStats {
    parity_passed: usize,
    size_passed: usize,
    total: usize,
    full_pretty_bytes: usize,
    brief_compact_bytes: usize,
}

impl BriefStats {
    fn new() -> Self {
        Self {
            parity_passed: 0,
            size_passed: 0,
            total: 0,
            full_pretty_bytes: 0,
            brief_compact_bytes: 0,
        }
    }

    fn check(
        &mut self,
        path: &Path,
        actor: &str,
        task: &str,
        at: Option<usize>,
        known: Option<usize>,
        out: &mut TrackOutput,
    ) -> Result<(), BenchError> {
        let s = TeamStore::open(path, actor)?;
        let full = s.read("resume", Some(task), at, known, 0, 30)?;
        let brief = s.read("resume_brief", Some(task), at, known, 0, 30)?;
        let fd = &full["data"];
        let bd = &brief["data"];
        let causal_ok = bd["causal_ids"].as_array().is_some_and(|a| !a.is_empty());
        let same_decision = fd["state"] == bd["state"]
            && fd["owner"] == bd["owner"]
            && fd["next_action"] == bd["next_action"]
            && fd["required_inputs"]
                == bd
                    .get("required_inputs")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
        if !same_decision {
            out.gates.false_accepts += 1;
        }
        let full_len = serde_json::to_string_pretty(&full)?.len();
        let brief_len = serde_json::to_string(&brief)?.len();
        self.total += 1;
        if same_decision && causal_ok {
            self.parity_passed += 1;
        }
        if brief_len <= BRIEF_MAX_BYTES {
            self.size_passed += 1;
        }
        self.full_pretty_bytes += full_len;
        self.brief_compact_bytes += brief_len;
        Ok(())
    }
}

fn task_state(
    path: &Path,
    actor: &str,
    task: &str,
    at: Option<usize>,
    known: Option<usize>,
) -> Result<String, BenchError> {
    let s = TeamStore::open(path, actor)?;
    let v = s.read("resume", Some(task), at, known, 0, 30)?;
    Ok(v["data"]["state"].as_str().unwrap_or("").to_string())
}

pub fn run(datasets_dir: &Path) -> Result<TrackOutput, BenchError> {
    let mut out = TrackOutput::default();
    let mut brief_stats = BriefStats::new();
    let tmp = TempDir::new()?;

    // 1. Real CPython #132888 / #144248 / #161633 3-slice timeline
    let cpy_doc: Value = serde_json::from_str(&fs::read_to_string(
        datasets_dir.join("handoff/cpython_132888_timeline.json"),
    )?)?;
    let roster: BTreeMap<String, Role> = serde_json::from_value(cpy_doc["roster"].clone())?;
    let policies: BTreeMap<String, TaskPolicy> =
        serde_json::from_value(cpy_doc["policies"].clone())?;
    let db = tmp.path().join("cpython-132888.sqlite");
    create_store(
        &db,
        "CPython gh-132888 Backport Tracking",
        roster,
        Some(policies),
    )?;

    let mut head = 0usize;
    let send = |head: &mut usize,
                actor: &str,
                id: &str,
                op: &str,
                data: Value|
     -> Result<(), BenchError> {
        let mut s = TeamStore::open(&db, actor)?;
        let r = s.command(id, *head, op, data)?;
        *head = r.head;
        Ok(())
    };

    send(
        &mut head,
        "triager",
        "plan",
        "plan",
        json!({"tasks": cpy_doc["tasks"]}),
    )?;
    send(
        &mut head,
        "triager",
        "a-main",
        "assign",
        json!({"task": "fix_main", "to": "dev_a", "reason": "main PR"}),
    )?;
    send(
        &mut head,
        "triager",
        "a-314",
        "assign",
        json!({"task": "backport_314", "to": "dev_a", "reason": "backport PR"}),
    )?;
    send(
        &mut head,
        "triager",
        "a-rel",
        "assign",
        json!({"task": "release_advisory_314", "to": "dev_b", "reason": "release note"}),
    )?;
    send(
        &mut head,
        "dev_a",
        "pr144248",
        "submit",
        json!({"task": "fix_main", "inputs": {}, "summary": "PR #144248 merged", "content": "main fix"}),
    )?;
    send(
        &mut head,
        "maintainer",
        "ok-main",
        "review",
        json!({"task": "fix_main", "artifact": "pr144248", "verdict": "approve", "reason": "merged to main"}),
    )?;

    // Slice 1: main merged, 3.14 not started, advisory blocked & premature submission rejected
    brief_stats.check(&db, "dev_b", "release_advisory_314", None, None, &mut out)?;
    let s1_ok = task_state(&db, "dev_a", "fix_main", None, None)? == "DONE"
        && task_state(&db, "dev_a", "backport_314", None, None)? == "READY"
        && task_state(&db, "dev_b", "release_advisory_314", None, None)? == "BLOCKED";
    let premature_adv = TeamStore::open(&db, "dev_b")?
        .command(
            "early-adv",
            head,
            "submit",
            json!({"task": "release_advisory_314", "inputs": {}, "summary": "premature", "content": "shipped"}),
        )
        .is_err();
    if !premature_adv {
        out.gates.false_accepts += 1;
    }

    // Slice 2: issue reopened, #161633 reviewed by maintainer, CI pending
    let bp_body = "backport PR #161633";
    let bp_sha = sha256_hex_bytes(bp_body.as_bytes());
    send(
        &mut head,
        "dev_a",
        "pr161633",
        "submit",
        json!({"task": "backport_314", "inputs": {"fix_main": "pr144248"}, "summary": "PR #161633 opened", "content": bp_body}),
    )?;
    send(
        &mut head,
        "maintainer",
        "rev-314",
        "review",
        json!({"task": "backport_314", "artifact": "pr161633", "verdict": "approve", "reason": "code approved; CI pending"}),
    )?;
    brief_stats.check(&db, "dev_a", "backport_314", None, None, &mut out)?;
    let s2_ok = task_state(&db, "dev_a", "fix_main", None, None)? == "DONE"
        && task_state(&db, "dev_a", "backport_314", None, None)? == "EVIDENCE"
        && task_state(&db, "dev_b", "release_advisory_314", None, None)? == "BLOCKED";

    // Slice 3: CI passes & backport merges; advisory submitted WITHOUT release_tag stays EVIDENCE (merge != release!)
    send(
        &mut head,
        "ci_bot",
        "ci-314",
        "attest",
        json!({"task": "backport_314", "artifact": "pr161633", "sha256": bp_sha, "slot": "windows_ci", "result": "pass", "evidence": "windows-ci green", "replaces": null}),
    )?;
    send(
        &mut head,
        "dev_b",
        "adv1",
        "submit",
        json!({"task": "release_advisory_314", "inputs": {"backport_314": "pr161633"}, "summary": "merged, awaiting 3.14 release tag", "content": "advisory draft"}),
    )?;
    send(
        &mut head,
        "maintainer",
        "rev-adv",
        "review",
        json!({"task": "release_advisory_314", "artifact": "adv1", "verdict": "approve", "reason": "wording approved; awaiting release_tag"}),
    )?;
    brief_stats.check(&db, "dev_b", "release_advisory_314", None, None, &mut out)?;
    let s3_ok = task_state(&db, "dev_a", "fix_main", None, None)? == "DONE"
        && task_state(&db, "dev_b", "backport_314", None, None)? == "DONE"
        && task_state(&db, "dev_b", "release_advisory_314", None, None)? == "EVIDENCE";
    if !s3_ok {
        out.gates.false_accepts += 1;
    }

    let cpy_passed = usize::from(s1_ok && premature_adv) + usize::from(s2_ok) + usize::from(s3_ok);
    out.metrics.push(MetricValue::ratio(
        "handoff.cpython_132888.three_slice_accuracy",
        "handoff",
        "cpython_132888",
        cpy_passed,
        3,
        "slice1(main merged) + slice2(CI pending) + slice3(merge != release)",
    ));

    // 2. 12 Multi-Agent Memory Operations Scenarios
    let ops_doc: Value = serde_json::from_str(&fs::read_to_string(
        datasets_dir.join("handoff/multi_agent_memory_ops.json"),
    )?)?;
    let total_scenarios = ops_doc["scenarios"].as_array().map_or(0, Vec::len);
    let mut passed_scenarios = 0usize;

    // Helper scenario checks backed by real SQLite TeamStore instances
    // (1) handoff_freezes_outgoing_agent
    let p1 = tmp.path().join("s1.sqlite");
    let wf = workflow_scenario();
    wf.apply(&p1, Some(11))?;
    let frozen_denied = TeamStore::open(&p1, "yan")?
        .command("fcp", 11, "checkpoint", wf.events[9].data.clone())
        .is_err();
    if !frozen_denied {
        out.gates.unauthorized_or_stale_writes_accepted += 1;
    }
    let acc_pkt = TeamStore::open(&p1, "yu")?.read("resume", Some("metric"), None, None, 0, 30)?;
    brief_stats.check(&p1, "yu", "metric", None, None, &mut out)?;
    brief_stats.check(&p1, "yan", "metric", None, None, &mut out)?;
    if frozen_denied && acc_pkt["data"]["next_action"] == "accept" {
        passed_scenarios += 1;
    }

    // (2) crash_takeover_recovers_checkpoint
    let p2 = tmp.path().join("s2.sqlite");
    wf.apply(&p2, Some(10))?;
    TeamStore::open(&p2, "lin")?.command(
        "tk",
        10,
        "takeover",
        json!({"task": "metric", "to": "yu", "reason": "offline"}),
    )?;
    let tk_pkt = TeamStore::open(&p2, "yu")?.read("resume", Some("metric"), None, None, 0, 30)?;
    brief_stats.check(&p2, "yu", "metric", None, None, &mut out)?;
    if tk_pkt["data"]["owner"] == "yu" && tk_pkt["data"]["last_record"]["by"] == "yan" {
        passed_scenarios += 1;
    }

    // (3) upstream_version_update_no_silent_rebind
    let p3 = tmp.path().join("s3.sqlite");
    wf.apply(&p3, Some(20))?;
    let rep_pkt = TeamStore::open(&p3, "yu")?.read("resume", Some("metric"), None, None, 0, 30)?;
    brief_stats.check(&p3, "yu", "metric", None, None, &mut out)?;
    if rep_pkt["data"]["state"] == "RECHECK"
        && rep_pkt["data"]["changes"]
            == json!([{"task": "source", "used": "log1", "usable_now": "log2"}])
    {
        passed_scenarios += 1;
    }

    // (4) same_hash_basis_changed_triggers_recheck
    let p4 = tmp.path().join("s4.sqlite");
    let res_case = research_scenario();
    res_case.apply(&p4, None)?;
    let r18 =
        TeamStore::open(&p4, "next")?.read("resume", Some("report"), Some(18), Some(18), 0, 30)?;
    brief_stats.check(&p4, "next", "report", Some(18), Some(18), &mut out)?;
    let rem_at = res_case.index_of("removeA");
    brief_stats.check(&p4, "next", "report", Some(rem_at), Some(rem_at), &mut out)?;
    brief_stats.check(&p4, "editor", "claim", Some(rem_at), Some(rem_at), &mut out)?;
    if r18["data"]["state"] == "RECHECK" && r18["data"]["changes"][0]["evidence_changed"] == true {
        passed_scenarios += 1;
    }

    // (5) citation_chain_anti_inflation
    let alias_at = res_case.index_of("alias");
    brief_stats.check(
        &p4,
        "editor",
        "claim",
        Some(alias_at),
        Some(alias_at),
        &mut out,
    )?;
    if task_state(&p4, "editor", "claim", Some(alias_at), Some(alias_at))? == "EVIDENCE" {
        passed_scenarios += 1;
    } else {
        out.gates.false_accepts += 1;
    }

    // (6) single_counterexample_vetoes_majority
    let con_at = res_case.index_of("contrary");
    brief_stats.check(&p4, "next", "claim", Some(con_at), Some(con_at), &mut out)?;
    if task_state(&p4, "next", "claim", Some(con_at), Some(con_at))? == "CONFLICT" {
        passed_scenarios += 1;
    } else {
        out.gates.false_accepts += 1;
    }

    // (7) bi_horizon_no_future_leakage
    let c16_24 = task_state(&p4, "next", "claim", Some(16), Some(24))?;
    brief_stats.check(&p4, "next", "claim", Some(16), Some(24), &mut out)?;
    let bad_horizon_err = TeamStore::open(&p4, "next")?
        .read("resume", Some("claim"), Some(18), Some(16), 0, 30)
        .is_err();
    if c16_24 == "EVIDENCE" && bad_horizon_err {
        passed_scenarios += 1;
    } else {
        out.gates.future_horizon_leaks += 1;
    }

    // (8) scoped_adoption_invalidation
    let p8 = tmp.path().join("s8.sqlite");
    create_store(
        &p8,
        "Adoption Check",
        BTreeMap::from([
            ("lead".into(), Role::Lead),
            ("w1".into(), Role::Worker),
            ("w2".into(), Role::Worker),
            ("rev".into(), Role::Reviewer),
        ]),
        None,
    )?;
    TeamStore::open(&p8, "lead")?.command(
        "p",
        0,
        "plan",
        json!({"tasks": [
            {"id": "a", "goal": "A", "criteria": "ok", "requires": []},
            {"id": "b", "goal": "B", "criteria": "ok", "requires": []}
        ]}),
    )?;
    TeamStore::open(&p8, "lead")?.command(
        "a1",
        1,
        "assign",
        json!({"task": "a", "to": "w1", "reason": "r"}),
    )?;
    TeamStore::open(&p8, "lead")?.command(
        "a2",
        2,
        "assign",
        json!({"task": "b", "to": "w2", "reason": "r"}),
    )?;
    TeamStore::open(&p8, "w1")?.command(
        "fa",
        3,
        "submit",
        json!({"task": "a", "inputs": {}, "summary": "fa", "content": "fa"}),
    )?;
    TeamStore::open(&p8, "rev")?.command(
        "oka",
        4,
        "review",
        json!({"task": "a", "artifact": "fa", "verdict": "approve", "reason": "ok"}),
    )?;
    TeamStore::open(&p8, "w2")?.command(
        "ad",
        5,
        "adopt",
        json!({"task": "b", "source_task": "a", "finding": "fa", "purpose": "memo"}),
    )?;
    TeamStore::open(&p8, "w2")?.command(
        "mb",
        6,
        "submit",
        json!({"task": "b", "inputs": {}, "adoptions": ["fa"], "summary": "mb", "content": "mb"}),
    )?;
    TeamStore::open(&p8, "rev")?.command(
        "okb",
        7,
        "review",
        json!({"task": "b", "artifact": "mb", "verdict": "approve", "reason": "ok"}),
    )?;
    TeamStore::open(&p8, "rev")?.command(
        "wda",
        8,
        "withdraw",
        json!({"task": "a", "review": "oka", "reason": "re-check"}),
    )?;
    let ad_view = TeamStore::open(&p8, "w2")?.read("resume", Some("b"), None, None, 0, 30)?;
    brief_stats.check(&p8, "w2", "b", None, None, &mut out)?;
    if ad_view["data"]["state"] == "RECHECK"
        && ad_view["data"]["adoptions"][0]["status"] == "needs_review"
    {
        passed_scenarios += 1;
    }

    // (9) concurrent_idempotent_retry_dedup
    let p9 = tmp.path().join("s9.sqlite");
    wf.apply(&p9, Some(5))?;
    let barrier9 = Arc::new(Barrier::new(16));
    let payload9 =
        json!({"task": "source", "inputs": {}, "summary": "dedup", "content": "payload"});
    let handles9: Vec<_> = (0..16)
        .map(|_| {
            let db_c = p9.clone();
            let b = Arc::clone(&barrier9);
            let pl = payload9.clone();
            thread::spawn(move || {
                let mut s = TeamStore::open(&db_c, "yan").unwrap();
                b.wait();
                s.command("idem1", 5, "submit", pl).unwrap()
            })
        })
        .collect();
    let rs9: Vec<_> = handles9.into_iter().map(|h| h.join().unwrap()).collect();
    let collide_denied = TeamStore::open(&p9, "yan")?
        .command(
            "idem1",
            6,
            "submit",
            json!({"task": "source", "inputs": {}, "summary": "changed", "content": "payload"}),
        )
        .is_err();
    if rs9.iter().filter(|r| !r.duplicate).count() == 1 && collide_denied {
        passed_scenarios += 1;
    } else {
        out.gates.unauthorized_or_stale_writes_accepted += 1;
    }

    // (10) stale_head_optimistic_lock_rejects_race
    let p10 = tmp.path().join("s10.sqlite");
    wf.apply(&p10, Some(11))?;
    let barrier10 = Arc::new(Barrier::new(2));
    let p10a = p10.clone();
    let b10a = Arc::clone(&barrier10);
    let t1 = thread::spawn(move || {
        let mut s = TeamStore::open(&p10a, "yu").unwrap();
        b10a.wait();
        s.command(
            "win1",
            11,
            "accept",
            json!({"task": "metric", "offer": "handoff1"}),
        )
        .is_ok()
    });
    let p10b = p10.clone();
    let b10b = Arc::clone(&barrier10);
    let t2 = thread::spawn(move || {
        let mut s = TeamStore::open(&p10b, "yan").unwrap();
        b10b.wait();
        s.command(
            "win2",
            11,
            "cancel",
            json!({"task": "metric", "offer": "handoff1", "reason": "r"}),
        )
        .is_ok()
    });
    if [t1.join().unwrap(), t2.join().unwrap()]
        .into_iter()
        .filter(|&ok| ok)
        .count()
        == 1
    {
        passed_scenarios += 1;
    } else {
        out.gates.unauthorized_or_stale_writes_accepted += 1;
    }

    // (11) role_and_duty_separation_blocks_spoof
    let p11 = tmp.path().join("s11.sqlite");
    let rel_case = release_scenario();
    let ok2_at = rel_case.index_of("ok2");
    rel_case.apply(&p11, Some(ok2_at))?;
    let qa_cannot_sign = TeamStore::open(&p11, "qa")?
        .command(
            "qa-sign",
            ok2_at,
            "review",
            json!({"task": "build", "artifact": "v2", "verdict": "approve", "reason": "self"}),
        )
        .is_err();
    let spoof_denied = TeamStore::open(&p11, "editor")?
        .command("spoof", ok2_at, "review", json!({"task": "build", "artifact": "v2", "verdict": "approve", "reason": "s", "actor": "qa"}))
        .is_err();
    if qa_cannot_sign && spoof_denied {
        passed_scenarios += 1;
    } else {
        out.gates.unauthorized_or_stale_writes_accepted += 1;
    }

    // (12) missing_evidence_abstention
    brief_stats.check(&p11, "qa", "build", Some(ok2_at), Some(ok2_at), &mut out)?;
    if task_state(&p11, "qa", "build", Some(ok2_at), Some(ok2_at))? == "EVIDENCE" {
        passed_scenarios += 1;
    } else {
        out.gates.false_accepts += 1;
    }

    out.metrics.push(MetricValue::ratio(
        "handoff.multi_agent_memory_ops.scenario_pass_rate",
        "handoff",
        "multi_agent_memory_ops",
        passed_scenarios,
        total_scenarios,
        format!("{passed_scenarios}/{total_scenarios} memory, coordination, concurrency & authorization scenarios"),
    ));

    let denom = brief_stats.total.max(1) as f64;
    let avg_full_tok = round6((brief_stats.full_pretty_bytes as f64 / denom) / 4.0);
    let avg_brief_tok = round6((brief_stats.brief_compact_bytes as f64 / denom) / 4.0);
    out.metrics.push(MetricValue::ratio(
        "handoff.resume_brief.decision_parity",
        "handoff",
        "resume_brief_15_snapshots",
        brief_stats.parity_passed,
        brief_stats.total,
        "resume_brief matches resume on state, owner, next_action, required_inputs with non-empty causal_ids",
    ));
    out.metrics.push(MetricValue::ratio(
        "handoff.resume_brief.token_efficiency",
        "handoff",
        "resume_brief_15_snapshots",
        brief_stats.size_passed,
        brief_stats.total,
        format!("compact brief JSON <= {BRIEF_MAX_BYTES} bytes (<= 240 est. tokens) across all 15 snapshots"),
    ));
    out.ablations.push(AblationComparison {
        id: "resume_projection_tokens".into(),
        dataset: "handoff_15_snapshots".into(),
        baseline_label: "full_resume_est_tokens".into(),
        baseline_value: avg_full_tok,
        axiomem_label: "brief_resume_est_tokens".into(),
        axiomem_value: avg_brief_tok,
        unit: "tokens".into(),
        note: "Pretty full resume (with proof DAG & lineage) vs compact causal resume_brief".into(),
    });

    Ok(out)
}
