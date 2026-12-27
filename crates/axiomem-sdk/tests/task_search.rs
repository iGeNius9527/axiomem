use std::collections::BTreeMap;
use std::sync::Barrier;
use std::thread;

use axiomem_core::Role;
use axiomem_sdk::{AxiomemClient, SearchOptions};
use serde_json::{json, Value};
use tempfile::tempdir;

#[test]
fn a_concurrent_checkpoint_cannot_split_the_decision_from_its_evidence() {
    let dir = tempdir().unwrap();
    let client = AxiomemClient::new(dir.path().join("concurrent.sqlite"));
    client
        .init(
            "Concurrent checkpoint replay",
            BTreeMap::from([
                ("lead".into(), Role::Lead),
                ("writer".into(), Role::Worker),
                ("reviewer".into(), Role::Reviewer),
            ]),
            None,
        )
        .unwrap();
    let mut lead = client.session("lead").unwrap();
    lead.insert_plan("p", 0, json!([
        {"id":"analysis", "goal":"Compare runs", "criteria":"Document the denominator", "requires":[]},
        {"id":"noise", "goal":"telemetry run marker", "criteria":"decoy", "requires":[]}
    ])).unwrap();
    lead.write_raw(
        "assign",
        1,
        "assign",
        json!({"task":"analysis","to":"writer","reason":"start"}),
    )
    .unwrap();
    let mut writer = client.session("writer").unwrap();
    let mut reader = client.session("writer").unwrap();

    let append = |writer: &mut axiomem_sdk::AgentSession, seq: usize| {
        writer
            .insert_checkpoint(
                &format!("run-{seq}"),
                seq - 1,
                "analysis",
                &BTreeMap::new(),
                "telemetry",
                &format!("inspect run {seq}"),
                &format!("marker={seq}"),
                None,
            )
            .unwrap();
    };
    let query = || {
        reader
            .search_context(
                "telemetry marker",
                SearchOptions {
                    task: Some("analysis"),
                    ..Default::default()
                },
            )
            .unwrap()
    };
    let check = |packet: &Value| {
        let seq = packet["head"].as_u64().unwrap();
        assert_eq!(packet["at"], seq);
        assert_eq!(packet["known"], seq);
        let data = &packet["data"];
        let record_id = format!("run-{seq}");
        assert_eq!(data["resume"]["record"]["id"], record_id);
        assert_eq!(
            data["resume"]["record"]["next_step"],
            format!("inspect run {seq}")
        );
        assert_eq!(data["components"][0]["id"], record_id);
        let text = data["rendered_context"].as_str().unwrap();
        assert!(text.contains(&format!("[#{seq}] {record_id}:")));
        assert!(text.contains(&format!("content=marker={seq}")));
        assert_eq!(text.matches("marker=").count(), 1);
        assert!(!text.contains("decoy"));
    };

    append(&mut writer, 3);
    let initial = query();
    check(&initial);
    let start = Barrier::new(2);
    thread::scope(|scope| {
        scope.spawn(|| {
            start.wait();
            for seq in 4..=35 {
                append(&mut writer, seq);
            }
        });
        start.wait();
        for _ in 0..32 {
            check(&query());
        }
    });
    let last = query();
    check(&last);
    assert_eq!(last["head"], 35);
    // A previously correct packet is not authorization to write after the head moves.
    let old = initial["head"].as_u64().unwrap() as usize;
    let err = reader
        .insert_artifact(
            "stale",
            old,
            "analysis",
            &BTreeMap::new(),
            "stale submission",
            "old data",
            None,
        )
        .unwrap_err();
    assert!(err.to_string().contains("stale head"));
    assert_eq!(client.verify().unwrap().event_count, 35);
}
