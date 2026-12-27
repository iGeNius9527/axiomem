use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Barrier};
use std::thread;

use axiomem_core::demo::{release_scenario, research_scenario};
use axiomem_core::{create_store, Role, TeamStore, TraceFormat};
use serde_json::{json, Value};
use tempfile::TempDir;

fn resume(path: &Path, actor: &str, task: &str, at: Option<usize>, known: Option<usize>) -> Value {
    TeamStore::open(path, actor)
        .unwrap()
        .read("resume", Some(task), at, known, 0, 30)
        .unwrap()["data"]
        .clone()
}

#[test]
fn release_scenario_blocks_early_approval_and_detects_test_conflict() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("release.sqlite");
    let case = release_scenario();
    case.apply(&db, None).unwrap();
    let session = TeamStore::open(&db, "next").unwrap();
    let brief = |id: &str| {
        let at = Some(case.index_of(id));
        session
            .read("resume_brief", Some("ship"), at, at, 0, 30)
            .unwrap()["data"]
            .clone()
    };

    // A passing test is not a reason for waiting on a withdrawn approval.
    let withdrawn = brief("unsign");
    let blocker = &withdrawn["blockers"][0];
    assert_eq!(blocker["withdrawn_reviews"][0]["by"], "unsign");
    assert!(blocker.get("cause").is_none());
    assert!(withdrawn["record"].get("next_step").is_none());
    assert_eq!(brief("confirm")["record"]["stale"], Value::Null);
    assert_eq!(
        brief("pull")["blockers"][0]["counterevidence"],
        json!(["edge2"])
    );
    assert!(brief("ok3")["changes"][0].get("approved_by").is_none());

    // Early approval on v2 without tests remains in EVIDENCE
    let ok2_at = case.index_of("ok2");
    assert_eq!(
        resume(&db, "qa", "build", Some(ok2_at), Some(ok2_at))["state"],
        "EVIDENCE"
    );
    assert_eq!(
        resume(&db, "qa", "ship", Some(ok2_at), Some(ok2_at))["state"],
        "BLOCKED"
    );

    // Conflicting integration test on v2 marks build CONFLICT and blocks ship
    let edge_at = case.index_of("edge2");
    let edge_view = resume(&db, "qa", "build", Some(edge_at), Some(edge_at));
    assert_eq!(edge_view["state"], "CONFLICT");
    assert_eq!(edge_view["last_record"]["assurance"]["state"], "CONFLICT");
    assert_eq!(
        resume(&db, "next", "ship", Some(edge_at), Some(edge_at))["state"],
        "BLOCKED"
    );

    // Revoking passing integration test leaves failure -> REWORK
    let pull_at = case.index_of("pull");
    assert_eq!(
        resume(&db, "author", "build", Some(pull_at), Some(pull_at))["state"],
        "REWORK"
    );

    // After v3 passes and gets signed, old checklist bound to v2 enters RECHECK
    let ok3_at = case.index_of("ok3");
    assert_eq!(
        resume(&db, "author", "build", Some(ok3_at), Some(ok3_at))["state"],
        "DONE"
    );
    assert_eq!(
        resume(&db, "next", "ship", Some(ok3_at), Some(ok3_at))["state"],
        "RECHECK"
    );

    // Final re-bound checklist completes cleanly
    assert_eq!(resume(&db, "next", "ship", None, None)["state"], "DONE");
}

#[test]
fn research_scenario_deduplicates_sources_and_tracks_basis_change_with_unchanged_hash() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("research.sqlite");
    let case = research_scenario();
    case.apply(&db, None).unwrap();

    // Two citations + mirror export still equal only 1 root (sampleA) -> EVIDENCE
    let alias_at = case.index_of("alias");
    let alias_view = resume(&db, "editor", "claim", Some(alias_at), Some(alias_at));
    assert_eq!(alias_view["state"], "EVIDENCE");
    assert_eq!(
        alias_view["last_record"]["assurance"]["support_roots"],
        json!(["sampleA"])
    );

    // Counterexample blocks even against two supporting roots
    let contrary_at = case.index_of("contrary");
    assert_eq!(
        resume(&db, "next", "claim", Some(contrary_at), Some(contrary_at))["state"],
        "CONFLICT"
    );
    assert_eq!(
        resume(&db, "next", "report", Some(contrary_at), Some(contrary_at))["state"],
        "BLOCKED"
    );

    // Four canonical bi-horizon views: 16/16, 16/24, 18/18, 24/24
    assert_eq!(
        resume(&db, "next", "claim", Some(16), Some(16))["state"],
        "CONFLICT"
    );
    assert_eq!(
        resume(&db, "next", "report", Some(16), Some(16))["state"],
        "BLOCKED"
    );

    assert_eq!(
        resume(&db, "next", "claim", Some(16), Some(24))["state"],
        "EVIDENCE"
    );
    assert_eq!(
        resume(&db, "next", "report", Some(16), Some(24))["state"],
        "BLOCKED"
    );

    // seq 18 (audit): claim正文SHA-256未变，但底层证据已更正 -> report 必须 RECHECK
    assert_eq!(
        resume(&db, "next", "claim", Some(18), Some(18))["state"],
        "DONE"
    );
    let rep18 = resume(&db, "next", "report", Some(18), Some(18));
    assert_eq!(rep18["state"], "RECHECK");
    assert_eq!(rep18["next_action"], "revalidate");
    assert_eq!(
        rep18["changes"],
        json!([{"task": "claim", "used": "hyp", "usable_now": "hyp", "evidence_changed": true}])
    );

    // Retiring sampleA (seq 21): B and C still satisfy evidence gate, yet old approval becomes outdated!
    let rem_at = case.index_of("removeA");
    let rem_claim = resume(&db, "editor", "claim", Some(rem_at), Some(rem_at));
    assert_eq!(rem_claim["state"], "REVIEW");
    assert_eq!(rem_claim["last_record"]["assurance"]["state"], "SATISFIED");
    assert_eq!(
        rem_claim["last_record"]["assurance"]["support_roots"],
        json!(["sampleB", "sampleC"])
    );
    assert_eq!(
        resume(&db, "next", "report", Some(rem_at), Some(rem_at))["state"],
        "BLOCKED"
    );

    // Re-signing claim (seq 22) leaves brief in RECHECK until revalidated & approved (seq 24)
    let again_at = case.index_of("again");
    assert_eq!(
        resume(&db, "next", "claim", Some(again_at), Some(again_at))["state"],
        "DONE"
    );
    assert_eq!(
        resume(&db, "next", "report", Some(again_at), Some(again_at))["state"],
        "RECHECK"
    );
    assert_eq!(
        resume(&db, "next", "claim", Some(24), Some(24))["state"],
        "DONE"
    );
    assert_eq!(
        resume(&db, "next", "report", Some(24), Some(24))["state"],
        "DONE"
    );

    // Verify human causal trace captures Maker's Mark, orphaned citations, and state transitions
    let trace = TeamStore::inspect_trace(&db, None, None, None, None).unwrap();
    assert!(trace.header.integrity_verified);
    let rendered = trace.render_pretty(TraceFormat::Full);
    assert!(rendered.contains("Axiomem (矩刻) Causal Trace"));
    assert!(rendered.contains("[ORPHANED]"));
    assert!(rendered.contains("DONE -> CONFLICT"));
    assert!(rendered.contains("sha256:"));
}

#[test]
fn reapproval_does_not_renew_an_adoption_after_an_evidence_change() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("basis.sqlite");
    let case = research_scenario();
    case.apply(&db, Some(case.index_of("publish"))).unwrap();
    let mut lead = TeamStore::open(&db, "lead").unwrap();
    let mut worker = TeamStore::open(&db, "next").unwrap();
    lead.command(
        "branch",
        10,
        "plan",
        json!({"tasks": [
            {"id":"memo","goal":"Explain results","criteria":"Cite claim","requires":[]}
        ]}),
    )
    .unwrap();
    lead.command(
        "own",
        11,
        "assign",
        json!({"task":"memo","to":"next","reason":"handoff"}),
    )
    .unwrap();
    let link = json!({"task":"memo","source_task":"claim","finding":"hyp","purpose":"analysis"});
    let draft = json!({"task":"memo","inputs":{},"adoptions":["hyp"],"progress":"draft","next_step":"summarize cohort A","content":"draft using A"});
    worker.command("adopt1", 12, "adopt", link.clone()).unwrap();
    worker
        .command("memo1", 13, "checkpoint", draft.clone())
        .unwrap();

    for (head, id) in [(14, "contrary"), (15, "fix"), (16, "audit")] {
        let e = &case.events[case.index_of(id) - 1];
        TeamStore::open(&db, &e.actor)
            .unwrap()
            .command(&e.id, head, &e.op, e.data.clone())
            .unwrap();
    }
    let retry = worker.command("adopt1", 12, "adopt", link.clone()).unwrap();
    assert!(retry.duplicate);
    assert_eq!(retry.head, 17);
    assert!(worker
        .command("memo2", 17, "checkpoint", draft.clone())
        .is_err());
    for kind in ["resume", "resume_brief"] {
        let view = &worker.read(kind, Some("memo"), None, None, 0, 30).unwrap()["data"];
        assert_eq!(view["state"], "RECHECK");
        assert_eq!(view["changes"][0]["usable_now"], Value::Null);
        assert_eq!(view["adoptions"][0]["status"], "stale_basis");
        assert_eq!(view["adoptions"][0]["event_id"], "adopt1");
        assert_eq!(view["adoptions"][0]["purpose"], "analysis");
        assert!(view["record"].get("next_step").is_none());
    }
    worker.command("adopt2", 17, "adopt", link).unwrap();
    let refreshed = resume(&db, "next", "memo", None, None);
    assert_eq!(refreshed["adoptions"][0]["status"], "active");
    assert_eq!(refreshed["changes"][0]["usable_now"], "hyp");
    assert_eq!(refreshed["state"], "RECHECK");
    worker.command("memo2", 18, "checkpoint", draft).unwrap();
    assert_eq!(resume(&db, "next", "memo", None, None)["state"], "RUNNING");
}

#[test]
fn scoped_adoption_lifecycle_and_concurrency() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("adopt.sqlite");
    let roster = BTreeMap::from([
        ("lead".into(), Role::Lead),
        ("w1".into(), Role::Worker),
        ("w2".into(), Role::Worker),
        ("rev".into(), Role::Reviewer),
    ]);
    create_store(&db, "Cross-Branch Adoption", roster, None).unwrap();

    let mut head = 0usize;
    let run = |head: &mut usize, actor: &str, id: &str, op: &str, data: Value| {
        let mut s = TeamStore::open(&db, actor).unwrap();
        let r = s.command(id, *head, op, data).unwrap();
        *head = r.head;
        r
    };

    // Two parallel branches with NO task dependency edge between them
    run(
        &mut head,
        "lead",
        "p1",
        "plan",
        json!({"tasks": [
            {"id": "branchA", "goal": "Explore hypothesis A", "criteria": "Verified finding", "requires": []},
            {"id": "branchB", "goal": "Write synthesis memo", "criteria": "Cite adopted finding", "requires": []}
        ]}),
    );
    run(
        &mut head,
        "lead",
        "a1",
        "assign",
        json!({"task": "branchA", "to": "w1", "reason": "own A"}),
    );
    run(
        &mut head,
        "lead",
        "a2",
        "assign",
        json!({"task": "branchB", "to": "w2", "reason": "own B"}),
    );
    run(
        &mut head,
        "w1",
        "findingA",
        "submit",
        json!({"task": "branchA", "inputs": {}, "summary": "Key finding", "content": "Verified result A"}),
    );

    // Cannot adopt unapproved finding
    assert!(TeamStore::open(&db, "w2")
        .unwrap()
        .command(
            "early-adopt",
            head,
            "adopt",
            json!({"task": "branchB", "source_task": "branchA", "finding": "findingA", "purpose": "memo"})
        )
        .is_err());

    // Reviewer approves findingA
    run(
        &mut head,
        "rev",
        "okA",
        "review",
        json!({"task": "branchA", "artifact": "findingA", "verdict": "approve", "reason": "verified"}),
    );

    // 16 concurrent idempotent adoption retries with the same event ID -> strictly 1 event written
    let adopt_payload = json!({"task": "branchB", "source_task": "branchA", "finding": "findingA", "purpose": "memo"});
    let barrier = Arc::new(Barrier::new(16));
    let handles: Vec<_> = (0..16)
        .map(|_| {
            let db_c = db.clone();
            let b = Arc::clone(&barrier);
            let p = adopt_payload.clone();
            let h = head;
            thread::spawn(move || {
                let mut s = TeamStore::open(&db_c, "w2").unwrap();
                b.wait();
                s.command("adopt1", h, "adopt", p).unwrap()
            })
        })
        .collect();
    let receipts: Vec<_> = handles.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(receipts.iter().filter(|r| !r.duplicate).count(), 1);
    assert!(receipts.iter().all(|r| r.seq == head + 1));
    head += 1;

    // Downstream worker submits memo explicitly binding adopted findingA
    run(
        &mut head,
        "w2",
        "memoB",
        "submit",
        json!({
            "task": "branchB",
            "inputs": {},
            "adoptions": ["findingA"],
            "summary": "Synthesis memo adopting findingA",
            "content": "Memo body built on findingA"
        }),
    );
    run(
        &mut head,
        "rev",
        "okB",
        "review",
        json!({"task": "branchB", "artifact": "memoB", "verdict": "approve", "reason": "ok"}),
    );
    assert_eq!(resume(&db, "w2", "branchB", None, None)["state"], "DONE");

    // Withdrawing upstream approval immediately flags adoption as needs_review and puts memoB in RECHECK!
    run(
        &mut head,
        "rev",
        "wdA",
        "withdraw",
        json!({"task": "branchA", "review": "okA", "reason": "re-auditing"}),
    );
    let b_view = resume(&db, "w2", "branchB", None, None);
    assert_eq!(b_view["state"], "RECHECK");
    assert_eq!(b_view["adoptions"][0]["status"], "needs_review");

    // Re-approving findingA restores adoption link (no evidence change in format=1, so branchB returns to DONE)
    run(
        &mut head,
        "rev",
        "okA2",
        "review",
        json!({"task": "branchA", "artifact": "findingA", "verdict": "approve", "reason": "re-approved"}),
    );
    assert_eq!(
        resume(&db, "w2", "branchB", None, None)["adoptions"][0]["status"],
        "active"
    );
    assert_eq!(resume(&db, "w2", "branchB", None, None)["state"], "DONE");

    // Verify trace displays adoption link cleanly
    let trace = TeamStore::inspect_trace(&db, Some("branchB"), None, None, None).unwrap();
    let rendered = trace.render_pretty(TraceFormat::Tree);
    assert!(rendered.contains("adopted: branchA.findingA"));
}
