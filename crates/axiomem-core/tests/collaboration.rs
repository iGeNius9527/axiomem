use std::sync::Arc;

use axiomem_core::{
    demo::{release_scenario, research_scenario, workflow_scenario, Scenario},
    AuditOptions, TeamStore, VerifyOptions,
};
use rusqlite::Connection;
use serde_json::{json, Value};
use tempfile::TempDir;

fn append(store: &mut TeamStore, demo: &Scenario, seq: usize) {
    let e = &demo.events[seq - 1];
    assert_eq!(store.actor(), e.actor);
    let receipt = store
        .command(&e.id, seq - 1, &e.op, e.data.clone())
        .unwrap();
    assert_eq!(receipt.seq, seq);
    assert!(!receipt.duplicate);
}

#[test]
fn snapshots_reuse_only_unchanged_versions_and_the_same_horizons() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("research.sqlite");
    let demo = research_scenario();
    demo.apply(&db, Some(15)).unwrap();
    let mut reader = TeamStore::open(&db, "third").unwrap();
    let (head, _, _, at15) = reader.shared_world(None, None).unwrap();
    assert_eq!(head, 15);
    assert!(Arc::ptr_eq(
        &at15,
        &reader.shared_world(Some(15), Some(15)).unwrap().3
    ));
    assert_eq!(at15.state("report"), "DONE");

    let mut writer = TeamStore::open(&db, "third").unwrap();
    append(&mut writer, &demo, 16);
    let (head, _, _, at16) = reader.shared_world(None, None).unwrap();
    assert_eq!(head, 16);
    assert_ne!(at16.state("report"), "DONE");
    assert_eq!(at15.state("report"), "DONE");
    append(&mut reader, &demo, 17);
    let (head, _, _, at17) = reader.shared_world(None, None).unwrap();
    assert_eq!(head, 17);
    assert!(at17.evidence.voided.contains_key("contrary"));
    let (_, _, _, revised) = reader.shared_world(Some(16), Some(17)).unwrap();
    assert!(revised.evidence.voided.contains_key("contrary"));
    assert!(!revised.evidence.primary.contains_key("fix"));
    let (_, _, _, then) = reader.shared_world(Some(16), Some(16)).unwrap();
    assert!(!then.evidence.voided.contains_key("contrary"));
}

#[test]
fn warm_read_rechecks_external_changes_even_with_unchanged_head_and_trigger_count() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("workflow.sqlite");
    let demo = workflow_scenario();
    demo.apply(&db, Some(5)).unwrap();
    let store = TeamStore::open(&db, "lin").unwrap();
    store.shared_world(None, None).unwrap();
    let raw = Connection::open(&db).unwrap();
    let definition: String = raw
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name='immutable_events_UPDATE'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    raw.execute_batch(
        "DROP TRIGGER immutable_events_UPDATE;
        CREATE TRIGGER immutable_events_UPDATE BEFORE UPDATE ON events BEGIN SELECT 1; END;",
    )
    .unwrap();
    assert!(store.shared_world(None, None).is_err());
    assert!(TeamStore::verify_integrity(&db).is_err());
    raw.execute_batch(&format!(
        "DROP TRIGGER immutable_events_UPDATE; {definition}"
    ))
    .unwrap();
    assert!(store.shared_world(None, None).is_ok());
    raw.execute_batch(&format!(
        "BEGIN IMMEDIATE; DROP TRIGGER immutable_events_UPDATE;
        UPDATE events SET hash='damaged' WHERE seq=3; {definition}; COMMIT;"
    ))
    .unwrap();
    for _ in 0..2 {
        let err = store.read("board", None, None, None, 0, 30).unwrap_err();
        assert!(err.to_string().contains("hash chain"), "{err}");
    }
}

fn entry(store: &TeamStore, target: &str, at: usize, known: usize) -> Value {
    let page = store
        .audit(
            Some(target),
            AuditOptions {
                at: Some(at),
                known: Some(known),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(page["data"]["events"].as_array().unwrap().len(), 1);
    page["data"]["events"][0].clone()
}

#[test]
fn archive_links_corrections_and_distinguishes_then_from_revised_and_now() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("research.sqlite");
    research_scenario().apply(&db, None).unwrap();
    let store = TeamStore::open(&db, "next").unwrap();
    let then = entry(&store, "id:copy2", 15, 15);
    assert_eq!(then["status"], "active");
    assert_eq!(then["original"], "first");
    assert_eq!(then["root"], "sampleA");
    assert_eq!(then["record"]["usable"], true);
    assert_eq!(then["usable_as_support"], false, "a copy never counts");
    let primary = entry(&store, "id:first", 15, 15);
    assert_eq!(primary["usable_as_support"], true);
    let retired = entry(&store, "id:first", 24, 24);
    assert_eq!(retired["record"]["usable"], true);
    assert_eq!(retired["usable_as_support"], false);
    let revised = entry(&store, "[#7]", 15, 21);
    assert_eq!(revised["status"], "orphaned");
    assert_eq!(revised["voided_by"], "removeA");
    assert_eq!(revised["event_hash"], then["event_hash"]);
    assert_eq!(revised["record"]["usable"], false);
    assert_eq!(revised["links"], then["links"]);
    assert_eq!(
        entry(&store, "id:publish", 15, 21)["obsolete_by"],
        "removeA"
    );
    assert_eq!(entry(&store, "id:contrary", 16, 17)["voided_by"], "fix");
    let past = store
        .audit(
            Some("related:hyp"),
            AuditOptions {
                at: Some(15),
                known: Some(24),
                ..Default::default()
            },
        )
        .unwrap();
    for e in past["data"]["events"].as_array().unwrap() {
        assert!(e["seq"].as_u64().unwrap() <= 15);
    }
    let past_str = past.to_string();
    for word in [
        "corrected swapped",
        "withdrawn from study",
        "finalPaper",
        "republish",
    ] {
        assert!(!past_str.contains(word), "future leak {word}");
    }
    let related = store
        .audit(Some("related:first"), AuditOptions::default())
        .unwrap();
    let ids: Vec<_> = related["data"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["hyp", "copy1", "removeA"]);
    assert_eq!(
        related["data"]["events"][2]["links"][0]["relation"],
        "retires"
    );
    let current = entry(&store, "id:copy2", 24, 24);
    assert_eq!(current["status"], "orphaned");
    assert_eq!(
        current["record"]["usable"], true,
        "independent surviving evidence supports the artifact, never the orphaned copy"
    );
    assert_eq!(entry(&store, "id:paper", 18, 18)["status"], "stale");
}

#[test]
fn filtered_archive_respects_sequences_and_bounds_unicode_excerpts() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("workflow.sqlite");
    let mut demo = workflow_scenario();
    demo.events[9].data["content"] = json!(format!(
        "{}İ🔍夜班验证结果{}",
        "山".repeat(1000),
        "界".repeat(300)
    ));
    demo.apply(&db, None).unwrap();
    let store = TeamStore::open(&db, "yu").unwrap();
    let mut opts = AuditOptions {
        task: Some("metric"),
        limit: 2,
        ..Default::default()
    };
    let page = store.audit(None, opts).unwrap();
    assert_eq!(page["data"]["events"][0]["id"], "plan1");
    assert_eq!(page["data"]["next_after"], 3);
    opts.after = 3;
    opts.author = Some("yan");
    opts.operation = Some("checkpoint");
    let found = store.audit(Some("夜班验证"), opts).unwrap();
    assert_eq!(found["data"]["next_after"], Value::Null);
    let hit = &found["data"]["events"][0];
    assert_eq!(hit["id"], "save1");
    assert_eq!(hit["status"], "superseded");
    assert_eq!(hit["role"], "worker");
    let snippet = hit["excerpt"]["text"].as_str().unwrap();
    assert!(snippet.contains("夜班验证结果"));
    assert_eq!(snippet.chars().count(), 192);
    assert_eq!(hit["excerpt"]["truncated"], true);
    assert_eq!(
        entry(&store, "id:check1", 16, 18)["withdrawn_by"],
        "withdraw1"
    );
    assert_eq!(entry(&store, "id:handoff1", 12, 12)["status"], "closed");
    opts.author = Some("yu");
    assert_eq!(
        store.audit(Some("id:save1"), opts).unwrap()["data"]["events"],
        json!([])
    );
    for target in [
        None,
        Some("id:"),
        Some("related:"),
        Some("[#-1]"),
        Some("[#001]"),
        Some("[#0]"),
        Some("  "),
    ] {
        assert!(store.audit(target, AuditOptions::default()).is_err());
    }
    assert!(store
        .audit(
            None,
            AuditOptions {
                operation: Some("invented"),
                ..Default::default()
            }
        )
        .is_err());
    assert!(store
        .audit(
            Some("id:save1"),
            AuditOptions {
                limit: 101,
                ..Default::default()
            }
        )
        .is_err());
}

#[test]
fn sync_replays_contiguous_pages_and_surfaces_indirect_changes_for_each_actor() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("workflow.sqlite");
    let demo = workflow_scenario();
    demo.apply(&db, Some(16)).unwrap();
    let reader = TeamStore::open(&db, "yu").unwrap();
    let snapshot = reader.sync(None, 1).unwrap();
    assert_eq!(snapshot["data"]["changes"].as_array().unwrap().len(), 4);
    let cursor = snapshot["data"]["cursor"].as_str().unwrap();
    assert_eq!(
        reader.sync(Some(cursor), 1).unwrap()["data"]["changes"],
        json!([])
    );
    for n in 17..=20 {
        append(
            &mut TeamStore::open(&db, &demo.events[n - 1].actor).unwrap(),
            &demo,
            n,
        );
    }
    let first = reader.sync(Some(cursor), 1).unwrap();
    assert_eq!(first["at"], 17);
    assert_eq!(first["known"], 17);
    assert_eq!(first["head"], 20);
    assert_eq!(first["data"]["events"][0]["id"], "challenge");
    assert!(first["data"]["write_expected"].is_null());
    assert_eq!(first["data"]["has_more"], true);
    for task in ["metric", "brief"] {
        let changed = first["data"]["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["task"] == task)
            .unwrap();
        assert_eq!(changed["impact"], "derived");
        assert_eq!(changed["before"]["state"], "DONE");
        assert_eq!(changed["now"]["state"], "BLOCKED");
    }
    assert!(!first.to_string().contains("log2"));
    let next = reader.sync(first["data"]["cursor"].as_str(), 3).unwrap();
    assert_eq!(next["at"], 20);
    assert_eq!(next["data"]["events"].as_array().unwrap().len(), 3);
    assert_eq!(next["data"]["write_expected"], 20);
    assert_eq!(next["data"]["has_more"], false);
    assert_eq!(next["data"]["attention"], json!(["metric"]));
    let other = TeamStore::open(&db, "fei")
        .unwrap()
        .sync(Some(cursor), 100)
        .unwrap();
    assert_eq!(other["data"]["attention"], json!([]));
    assert_eq!(other["data"]["cursor"], next["data"]["cursor"]);
    assert_eq!(
        first,
        reader.sync(Some(cursor), 1).unwrap(),
        "a read never acknowledges another reader's updates"
    );
    assert_eq!(
        reader.sync(next["data"]["cursor"].as_str(), 1).unwrap()["data"]["events"],
        json!([])
    );
    for token in [
        "",
        "01:not-a-hash",
        "99999999999999999999:abc",
        &format!("{cursor}0"),
    ] {
        assert!(reader.sync(Some(token), 30).is_err());
    }
    let db2 = dir.path().join("other.sqlite");
    release_scenario().apply(&db2, None).unwrap();
    assert!(TeamStore::open(db2, "next")
        .unwrap()
        .sync(Some(cursor), 10)
        .is_err());
    assert!(reader.read("sync", None, Some(1), None, 0, 30).is_err());
    assert!(reader.sync(None, 0).is_err());
}

#[test]
fn sync_compares_evidence_versions_even_when_artifact_and_final_state_are_identical() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("research.sqlite");
    let demo = research_scenario();
    demo.apply(&db, Some(15)).unwrap();
    let reader = TeamStore::open(&db, "next").unwrap();
    let bookmark = reader.sync(None, 30).unwrap()["data"]["cursor"].clone();
    for n in 16..=18 {
        append(
            &mut TeamStore::open(&db, &demo.events[n - 1].actor).unwrap(),
            &demo,
            n,
        );
    }
    let delta = reader.sync(bookmark.as_str(), 30).unwrap();
    let rows = delta["data"]["changes"].as_array().unwrap();
    let claim = &rows[0];
    assert_eq!(claim["task"], "claim");
    assert_eq!(claim["before"]["state"], "DONE");
    assert_eq!(claim["now"]["state"], "DONE");
    assert_eq!(claim["now"]["record"], claim["before"]["record"]);
    let report = &rows[1];
    assert_eq!(report["impact"], "derived");
    assert_eq!(report["now"]["state"], "RECHECK");
    assert_eq!(report["now"]["next_action"], "revalidate");
    assert_eq!(report["now"]["basis_changes"]["hyp"], "fix");
}

#[test]
fn anchored_replay_checks_permissions_as_well_as_log_integrity() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("audit.sqlite");
    let scenario = workflow_scenario();
    scenario.apply(&db, Some(5)).unwrap();
    let reader = TeamStore::open(&db, "lin").unwrap();
    let cursor = reader.sync(None, 1).unwrap()["data"]["cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    append(
        &mut TeamStore::open(&db, &scenario.events[5].actor).unwrap(),
        &scenario,
        6,
    );
    let record = &scenario.events[5];
    let options = VerifyOptions {
        replay: true,
        anchor: Some(&cursor),
        record: Some((
            &record.id,
            record.data["content"].as_str().unwrap().as_bytes(),
        )),
    };
    let report = TeamStore::verify_with(&db, options).unwrap();
    assert_eq!(report.anchored_at, Some(5));
    assert_eq!(report.replayed_events, Some(6));
    assert_eq!(report.record.unwrap()["matches"], true);
    for bad in [
        VerifyOptions {
            anchor: Some("0:bad"),
            ..options
        },
        VerifyOptions {
            record: Some(("nonesuch", b"")),
            ..options
        },
        VerifyOptions {
            record: Some((&record.id, b"different")),
            ..options
        },
    ] {
        assert!(TeamStore::verify_with(&db, bad).is_err());
    }

    // Simulate a broken importer that can append structurally valid events
    // but did not check permissions. No existing event or trigger is modified.
    let raw = Connection::open(&db).unwrap();
    let invalid = json!({
        "seq":7,"id":"broken","actor":"absent","op":"assign",
        "data":{"task":"source","to":"yan","reason":"bad import"},
        "time":"2026-01-01T12:00:00Z"
    });
    let digest =
        axiomem_ontology::canonical_digest(&json!([report.integrity.head_hash, invalid])).unwrap();
    let payload = axiomem_ontology::canonical_json(&invalid).unwrap();
    raw.execute(
        "INSERT INTO events VALUES (7, 'broken', ?1, ?2)",
        [payload, digest],
    )
    .unwrap();
    assert_eq!(TeamStore::verify_integrity(&db).unwrap().event_count, 7);
    let error = TeamStore::verify_with(&db, options)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("#7 (broken)") && error.contains("unauthorized"),
        "{error}"
    );
}
