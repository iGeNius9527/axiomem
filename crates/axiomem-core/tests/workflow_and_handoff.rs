use std::path::Path;
use std::sync::{Arc, Barrier};
use std::thread;

use axiomem_core::demo::workflow_scenario;
use axiomem_core::{create_store, AxiomemError, TeamStore};
use rusqlite::Connection;
use serde_json::{json, Value};
use tempfile::TempDir;

fn read_resume(
    path: &Path,
    actor: &str,
    task: &str,
    at: Option<usize>,
    known: Option<usize>,
) -> Value {
    let store = TeamStore::open(path, actor).unwrap();
    store.read("resume", Some(task), at, known, 0, 30).unwrap()["data"].clone()
}

fn write_cmd(
    path: &Path,
    actor: &str,
    id: &str,
    expected: Option<usize>,
    op: &str,
    data: Value,
) -> axiomem_core::CommandReceipt {
    let mut store = TeamStore::open(path, actor).unwrap();
    let exp = match expected {
        Some(n) => n,
        None => store.read("board", None, None, None, 0, 30).unwrap()["head"]
            .as_u64()
            .unwrap() as usize,
    };
    store.command(id, exp, op, data).unwrap()
}

#[test]
fn blocked_handoff_points_to_the_active_rejection_on_a_transitive_input() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("blocked.sqlite");
    let case = workflow_scenario();
    case.apply(&db, None).unwrap();
    let agent = TeamStore::open(db, "fei").unwrap();
    let at = Some(case.index_of("challenge"));
    let brief = agent
        .read("resume_brief", Some("brief"), at, at, 0, 30)
        .unwrap();
    let data = &brief["data"];
    let cause = data["blockers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["task"] == "source")
        .unwrap();
    assert_eq!(cause["objections"], json!(["challenge"]));
    assert!(data["causal_ids"]
        .as_array()
        .unwrap()
        .contains(&json!("challenge")));
}

#[test]
fn plan_dag_validation_and_incremental_extension() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("plan.sqlite");
    let case = workflow_scenario();
    case.apply(&db, Some(0)).unwrap();

    for bad_dep in ["nonexistent", "source", "metric"] {
        let mut tasks = case.events[0].data["tasks"].clone();
        tasks[0]["requires"] = json!([bad_dep]);
        let mut s = TeamStore::open(&db, "lin").unwrap();
        assert!(matches!(
            s.command("badplan", 0, "plan", json!({"tasks": tasks})),
            Err(AxiomemError::Rejected(_))
        ));
    }

    write_cmd(
        &db,
        "lin",
        "plan1",
        Some(0),
        "plan",
        case.events[0].data.clone(),
    );
    // Duplicate task ID rejected
    let mut s = TeamStore::open(&db, "lin").unwrap();
    assert!(matches!(
        s.command("dup", 1, "plan", case.events[0].data.clone()),
        Err(AxiomemError::Rejected(_))
    ));
    // Valid incremental plan task depending on brief
    s.command(
        "extra",
        1,
        "plan",
        json!({"tasks": [{"id": "publish", "goal": "Ship final notes", "criteria": "All verified", "requires": ["brief"]}]}),
    )
    .unwrap();
    assert_eq!(
        read_resume(&db, "yu", "publish", None, None)["state"],
        "BLOCKED"
    );
}

#[test]
fn role_and_identity_enforcement() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("auth.sqlite");
    let case = workflow_scenario();
    case.apply(&db, Some(6)).unwrap();

    // Unauthorized member
    assert!(TeamStore::open(&db, "stranger").is_err());

    // Worker cannot review
    let mut yan = TeamStore::open(&db, "yan").unwrap();
    assert!(yan
        .command("badrev", 6, "review", case.events[6].data.clone())
        .is_err());

    // Reviewer cannot spoof actor field inside payload
    let mut spoof = case.events[6].data.clone();
    spoof["actor"] = json!("he");
    let mut mo = TeamStore::open(&db, "mo").unwrap();
    assert!(mo.command("spoof", 6, "review", spoof).is_err());

    // Lead cannot assign task to reviewer
    let mut lin = TeamStore::open(&db, "lin").unwrap();
    assert!(lin
        .command(
            "badassign",
            6,
            "assign",
            json!({"task": "brief", "to": "mo", "reason": "wrong role"})
        )
        .is_err());
}

#[test]
fn two_phase_handoff_freeze_cancel_and_takeover() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("handoff.sqlite");
    let case = workflow_scenario();
    case.apply(&db, Some(11)).unwrap();

    let packet = read_resume(&db, "yu", "metric", None, None);
    assert_eq!(packet["next_action"], "accept");
    assert_eq!(packet["owner"], "yan");

    // Frozen owner cannot write checkpoint while handoff is pending
    assert!(TeamStore::open(&db, "yan")
        .unwrap()
        .command("frozen-cp", 11, "checkpoint", case.events[9].data.clone())
        .is_err());
    // Wrong recipient cannot accept
    assert!(TeamStore::open(&db, "fei")
        .unwrap()
        .command("wrong-acc", 11, "accept", case.events[11].data.clone())
        .is_err());

    // Intended recipient accepts
    write_cmd(
        &db,
        "yu",
        "accept1",
        Some(11),
        "accept",
        case.events[11].data.clone(),
    );
    let recovered = read_resume(&db, "yu", "metric", None, None);
    assert_eq!(recovered["owner"], "yu");
    assert_eq!(recovered["last_record"]["id"], "save1");
    assert_eq!(recovered["required_inputs"], json!({"source": "log1"}));
    assert_eq!(recovered["next_step"], case.events[9].data["next_step"]);

    // Former owner still rejected after accept
    assert!(TeamStore::open(&db, "yan")
        .unwrap()
        .command("after-cp", 12, "checkpoint", case.events[9].data.clone())
        .is_err());

    // Cancel preserves owner
    let db_cancel = dir.path().join("cancel.sqlite");
    case.apply(&db_cancel, Some(11)).unwrap();
    write_cmd(
        &db_cancel,
        "yu",
        "cancel1",
        Some(11),
        "cancel",
        json!({"task": "metric", "offer": "handoff1", "reason": "defer"}),
    );
    assert_eq!(
        read_resume(&db_cancel, "yan", "metric", None, None)["next_action"],
        "work"
    );
    assert!(TeamStore::open(&db_cancel, "yu")
        .unwrap()
        .command("too-late", 12, "accept", case.events[11].data.clone())
        .is_err());

    // Emergency takeover preserves checkpoint author and gives control to replacement worker
    let db_takeover = dir.path().join("takeover.sqlite");
    case.apply(&db_takeover, Some(10)).unwrap();
    write_cmd(
        &db_takeover,
        "lin",
        "take1",
        Some(10),
        "takeover",
        json!({"task": "metric", "to": "yu", "reason": "offline"}),
    );
    let view = read_resume(&db_takeover, "yu", "metric", None, None);
    assert_eq!(view["owner"], "yu");
    assert_eq!(view["last_record"]["by"], "yan");
    assert_eq!(view["next_action"], "work");
}

#[test]
fn conflict_withdrawal_bi_horizon_and_no_silent_rebind() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("horizons.sqlite");
    let case = workflow_scenario();
    case.apply(&db, None).unwrap();

    // Bi-horizon replay: at=16/known=16 vs at=16/known=18
    assert_eq!(
        read_resume(&db, "yu", "brief", Some(16), Some(16))["state"],
        "DONE"
    );
    assert_eq!(
        read_resume(&db, "yu", "brief", Some(16), Some(18))["state"],
        "BLOCKED"
    );
    assert_eq!(
        read_resume(&db, "yu", "source", Some(16), Some(18))["state"],
        "REVIEW"
    );
    let at18 = read_resume(&db, "yu", "brief", Some(18), Some(18));
    let blocker_ids: Vec<&str> = at18["blockers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["task"].as_str().unwrap())
        .collect();
    assert_eq!(blocker_ids, vec!["metric", "source"]);
    // Independent branch remains DONE
    assert_eq!(
        read_resume(&db, "yu", "notes", Some(18), Some(18))["state"],
        "DONE"
    );
    assert_eq!(read_resume(&db, "yu", "brief", None, None)["state"], "DONE");

    // Invalid horizon (at > known) rejected
    let s = TeamStore::open(&db, "yu").unwrap();
    assert!(s
        .read("resume", Some("brief"), Some(17), Some(16), 0, 30)
        .is_err());

    // Upstream version replacement triggers RECHECK without silent rebinding
    let db_rep = dir.path().join("replace.sqlite");
    case.apply(&db_rep, Some(20)).unwrap();
    let m = read_resume(&db_rep, "yu", "metric", None, None);
    assert_eq!(m["state"], "RECHECK");
    assert_eq!(
        m["changes"],
        json!([{"task": "source", "used": "log1", "usable_now": "log2"}])
    );
    // Submitting stale input binding rejected
    assert!(TeamStore::open(&db_rep, "yu")
        .unwrap()
        .command("stale-sub", 20, "submit", case.events[12].data.clone())
        .is_err());
    // Recompute and review
    write_cmd(
        &db_rep,
        "yu",
        "rate2",
        Some(20),
        "submit",
        case.events[20].data.clone(),
    );
    write_cmd(
        &db_rep,
        "mo",
        "verify3",
        Some(21),
        "review",
        case.events[21].data.clone(),
    );
    assert_eq!(
        read_resume(&db_rep, "yu", "brief", None, None)["state"],
        "RECHECK"
    );

    // Conflict resolution by withdrawal
    let db_conf = dir.path().join("conflict.sqlite");
    case.apply(&db_conf, Some(17)).unwrap();
    assert_eq!(
        read_resume(&db_conf, "yu", "source", None, None)["state"],
        "CONFLICT"
    );
    assert!(TeamStore::open(&db_conf, "mo")
        .unwrap()
        .command("w-bad", 17, "withdraw", case.events[17].data.clone())
        .is_ok());
    // Confirm wrong actor cannot withdraw another reviewer's vote
    let db_conf2 = dir.path().join("conflict2.sqlite");
    case.apply(&db_conf2, Some(17)).unwrap();
    assert!(TeamStore::open(&db_conf2, "he")
        .unwrap()
        .command("w-wrong", 17, "withdraw", case.events[17].data.clone())
        .is_err());
    write_cmd(
        &db_conf2,
        "he",
        "w-self",
        Some(17),
        "withdraw",
        json!({"task": "source", "review": "challenge", "reason": "retracted objection"}),
    );
    assert_eq!(
        read_resume(&db_conf2, "yu", "brief", None, None)["state"],
        "DONE"
    );
}

#[test]
fn reopen_blocks_pending_offer_until_upstream_restored() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("reopen_offer.sqlite");
    let case = workflow_scenario();
    case.apply(&db, Some(11)).unwrap();

    write_cmd(
        &db,
        "lin",
        "open1",
        Some(11),
        "reopen",
        json!({"task": "source", "reason": "re-check sample"}),
    );
    assert!(TeamStore::open(&db, "yu")
        .unwrap()
        .command("acc-blocked", 12, "accept", case.events[11].data.clone())
        .is_err());

    write_cmd(
        &db,
        "yan",
        "log2",
        Some(12),
        "submit",
        case.events[18].data.clone(),
    );
    write_cmd(
        &db,
        "he",
        "verify2",
        Some(13),
        "review",
        case.events[19].data.clone(),
    );
    write_cmd(
        &db,
        "yu",
        "accept1",
        Some(14),
        "accept",
        case.events[11].data.clone(),
    );
    assert_eq!(
        read_resume(&db, "yu", "metric", None, None)["next_action"],
        "revalidate"
    );
}

#[test]
fn idempotent_retry_racing_writers_and_immutable_sqlite_triggers() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("race.sqlite");
    let case = workflow_scenario();
    case.apply(&db, Some(11)).unwrap();

    // Exact retry returns duplicate=true with original seq
    let retry = write_cmd(
        &db,
        &case.events[10].actor,
        &case.events[10].id,
        Some(10),
        &case.events[10].op,
        case.events[10].data.clone(),
    );
    assert!(retry.duplicate);
    assert_eq!(retry.seq, 11);

    // Same event ID with changed payload is rejected
    let mut modified = case.events[10].data.clone();
    modified["reason"] = json!("tampered");
    assert!(TeamStore::open(&db, "yan")
        .unwrap()
        .command("handoff1", 11, "offer", modified)
        .is_err());

    // Two threads racing on the exact same head=11: strictly 1 succeeds, 1 rejected
    let barrier = Arc::new(Barrier::new(2));
    let db1 = db.clone();
    let b1 = Arc::clone(&barrier);
    let t1 = thread::spawn(move || {
        let mut s = TeamStore::open(&db1, "yu").unwrap();
        b1.wait();
        s.command(
            "race-accept",
            11,
            "accept",
            json!({"task": "metric", "offer": "handoff1"}),
        )
        .is_ok()
    });
    let db2 = db.clone();
    let b2 = Arc::clone(&barrier);
    let t2 = thread::spawn(move || {
        let mut s = TeamStore::open(&db2, "yan").unwrap();
        b2.wait();
        s.command(
            "race-cancel",
            11,
            "cancel",
            json!({"task": "metric", "offer": "handoff1", "reason": "pause"}),
        )
        .is_ok()
    });
    let results = [t1.join().unwrap(), t2.join().unwrap()];
    assert_eq!(results.iter().filter(|&&ok| ok).count(), 1);

    // SQLite append-only triggers forbid DELETE and UPDATE
    let raw = Connection::open(&db).unwrap();
    assert!(raw.execute("DELETE FROM events", []).is_err());
    assert!(raw
        .execute("UPDATE events SET id = 'tampered' WHERE seq = 1", [])
        .is_err());
    drop(raw);

    // Verify integrity succeeds on intact store
    let report = TeamStore::verify_integrity(&db).unwrap();
    assert!(report.valid);
    assert_eq!(report.event_count, 12);
    assert_eq!(report.triggers_present, 4);

    // Refuse creating store over non-empty database
    assert!(create_store(&db, "overwrite", case.roster, None).is_err());
}

#[test]
fn hash_chain_tamper_is_detected() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("tamper.sqlite");
    let case = workflow_scenario();
    case.apply(&db, Some(5)).unwrap();

    // Bypass trigger as an attacker with full file control
    let raw = Connection::open(&db).unwrap();
    raw.execute("DROP TRIGGER immutable_events_UPDATE", [])
        .unwrap();
    raw.execute(
        "UPDATE events SET hash = '0000000000000000000000000000000000000000000000000000000000000000' WHERE seq = 3",
        [],
    )
    .unwrap();
    drop(raw);

    assert!(TeamStore::verify_integrity(&db).is_err());
    assert!(TeamStore::open(&db, "lin")
        .unwrap()
        .read("board", None, None, None, 0, 30)
        .is_err());
}
