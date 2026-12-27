use std::collections::BTreeMap;

use axiomem_core::{create_configured_store, InitConfig, TeamStore};
use axiomem_ontology::sha256_hex_bytes;
use axiomem_sdk::{Attestation, AuditOptions, AxiomemClient, Claims, FactValue, RecordSources};
use serde_json::{json, Value};
use tempfile::tempdir;

fn config() -> Value {
    json!({
        "title":"Shared evidence",
        "roster":{
            "mei":"lead","yan":"worker","author":"worker","analysis":"worker",
            "selfcheck":"reviewer","qiao":"reviewer","second":"reviewer",
            "lab":"reviewer","editor":"reviewer","alias":"reviewer"
        },
        "delegations":{"author":"mei","analysis":"yan","selfcheck":"mei","lab":"qiao","alias":"editor"},
        "policies":{"claim":{"kind":"research","signers":["editor","alias"],"slots":{
            "first":{"actors":["qiao","selfcheck"],"root":"sampleA"},
            "other":{"actors":["second"],"root":"sampleB"}
        }}}
    })
}

#[test]
fn delegation_requires_real_roster_endpoints_and_independent_signers() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("team.sqlite");
    for invalid in [
        json!({"ghost":"yan"}),
        json!({"author":"ghost"}),
        json!({"author":"author"}),
        json!({"author":"analysis","analysis":"yan"}),
        json!({"author":"analysis","analysis":"author"}),
        json!({"qiao":"editor"}),
        json!({"alias":"qiao"}),
    ] {
        let mut cfg = config();
        cfg["delegations"] = invalid;
        let result = create_configured_store(&path, serde_json::from_value(cfg).unwrap());
        assert!(result.is_err());
        assert!(!path.exists());
    }
    let mut invalid = config();
    invalid["delegation"] = invalid["delegations"].take();
    assert!(serde_json::from_value::<InitConfig>(invalid).is_err());
}

#[test]
fn principal_facts_prevent_self_signing_alias_votes_and_evidence_laundering() {
    let dir = tempdir().unwrap();
    let client = AxiomemClient::new(dir.path().join("team.sqlite"));
    client
        .init_configured(serde_json::from_value(config()).unwrap())
        .unwrap();
    let mut lead = client.session("mei").unwrap();
    let mut writer = client.session("author").unwrap();
    let mut helper = client.session("analysis").unwrap();
    let mut related = client.session("selfcheck").unwrap();
    let mut editor = client.session("editor").unwrap();
    let mut alias = client.session("alias").unwrap();
    let mut qa = client.session("qiao").unwrap();
    let mut second = client.session("second").unwrap();
    let verify = client.verify().unwrap();
    assert_eq!(verify.format, 3);
    assert!(verify.ontology_id.ends_with("+axiomem-team/1"));
    assert_eq!(
        writer.contract().unwrap()["data"]["identity"],
        json!({"kind":"agent","principal":"mei"})
    );
    assert_eq!(
        lead.contract().unwrap()["data"]["identity"]["kind"],
        "human"
    );
    lead.insert_plan(
        "plan",
        0,
        json!([
            {"id":"claim","goal":"verify","criteria":"two sources","requires":[]},
            {"id":"report","goal":"report","criteria":"pin sources","requires":["claim"]},
            {"id":"memo","goal":"independent","criteria":"record scoped sources","requires":[]}
        ]),
    )
    .unwrap();
    for (n, (task, owner)) in [
        ("claim", "author"),
        ("report", "analysis"),
        ("memo", "author"),
    ]
    .into_iter()
    .enumerate()
    {
        lead.write_raw(
            &format!("own-{task}"),
            n + 1,
            "assign",
            json!({"task":task,"to":owner,"reason":"initial"}),
        )
        .unwrap();
    }
    writer
        .insert_artifact("hyp", 4, "claim", &BTreeMap::new(), "effect", "same", None)
        .unwrap();
    let attestation = |slot: &str| {
        json!({"task":"claim","artifact":"hyp","slot":slot,"result":"support",
        "sha256":sha256_hex_bytes(b"same"),"evidence":"49 observations","replaces":null})
    };
    assert!(related
        .write_raw("biased", 5, "attest", attestation("first"))
        .is_err());
    assert_eq!(
        related.resume_brief("claim", None, None).unwrap()["data"]["next_action"],
        "observe"
    );
    qa.write_raw("qa1", 5, "attest", attestation("first"))
        .unwrap();
    second
        .write_raw("other1", 6, "attest", attestation("other"))
        .unwrap();
    let vote = |task: &str, artifact: &str| json!({"task":task,"artifact":artifact,"verdict":"approve","reason":"checked"});
    editor
        .write_raw("approval", 7, "review", vote("claim", "hyp"))
        .unwrap();
    assert!(alias
        .write_raw("dup", 8, "review", vote("claim", "hyp"))
        .is_err());
    let snapshot = TeamStore::open(client.path(), "editor")
        .unwrap()
        .shared_world(None, None)
        .unwrap()
        .3;
    for atom in [
        ["actsFor", "author", "mei"],
        ["ownWork", "hyp", "selfcheck"],
        ["alreadyVoted", "hyp", "alias"],
    ] {
        assert!(snapshot.model.has(&atom), "{atom:?}");
    }
    let inputs = BTreeMap::from([("claim".to_string(), "hyp".to_string())]);
    let brief = helper.resume_brief("report", None, None).unwrap();
    assert_eq!(
        brief["data"]["required_basis"],
        json!({"hyp":["other1","qa1"]})
    );
    let basis: BTreeMap<String, Vec<String>> =
        serde_json::from_value(brief["data"]["required_basis"].clone()).unwrap();
    assert!(helper
        .insert_artifact("paper", 8, "report", &inputs, "memo", "text", None)
        .is_err());
    helper
        .insert_artifact_with_sources(
            "paper",
            8,
            "report",
            RecordSources {
                basis: Some(&basis),
                adoptions: None,
                ..RecordSources::new(&inputs)
            },
            "memo",
            "text",
        )
        .unwrap();
    editor
        .write_raw("paperPass", 9, "review", vote("report", "paper"))
        .unwrap();
    writer
        .write_raw(
            "adopt",
            10,
            "adopt",
            json!({"task":"memo","source_task":"claim","finding":"hyp","purpose":"scope"}),
        )
        .unwrap();
    let memo = writer.resume("memo", None, None).unwrap();
    assert_eq!(memo["data"]["adoptions"][0]["basis"], json!(basis));
    assert!(writer
        .insert_artifact(
            "memo1",
            11,
            "memo",
            &BTreeMap::new(),
            "memo",
            "text",
            Some(&["hyp"])
        )
        .is_err());
    writer
        .insert_artifact_with_sources(
            "memo1",
            11,
            "memo",
            RecordSources {
                basis: Some(&basis),
                adoptions: Some(&["hyp"]),
                ..RecordSources::new(&BTreeMap::new())
            },
            "memo",
            "text",
        )
        .unwrap();
    assert!(related
        .write_raw("self", 12, "review", vote("memo", "memo1"))
        .is_err());
    assert_eq!(
        related.resume_brief("memo", None, None).unwrap()["data"]["next_action"],
        "observe"
    );
    editor
        .write_raw("memoPass", 12, "review", vote("memo", "memo1"))
        .unwrap();
    let mut fix = attestation("other");
    fix["replaces"] = json!("other1");
    fix["evidence"] = json!("47 observations");
    second.write_raw("other2", 13, "attest", fix).unwrap();
    alias
        .write_raw("approval2", 14, "review", vote("claim", "hyp"))
        .unwrap();
    for task in ["memo", "report"] {
        assert_eq!(
            helper.resume_brief(task, None, None).unwrap()["data"]["state"],
            "RECHECK"
        );
    }
    let entry = &helper
        .audit(Some("id:paper"), AuditOptions::default())
        .unwrap()["data"]["events"][0];
    assert_eq!(entry["identity"]["principal"], "yan");
    assert_eq!(entry["record"]["lost_witnesses"], json!(["other1"]));
    assert!(entry["links"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["relation"] == "relies_on" && l["to"] == "other1"));
    assert_eq!(
        client
            .trace(None, None, None, None)
            .unwrap()
            .header
            .ontology_id,
        verify.ontology_id
    );
    for wrong in [
        json!(basis),
        json!({"hyp":["qa1"]}),
        json!({"hyp":["qa1","other2","other2"]}),
        json!({"hyp":["qa1","approval2"]}),
    ] {
        assert!(helper
            .write_raw(
                "paper2",
                15,
                "submit",
                json!({"task":"report","summary":"memo","content":"text",
            "inputs":inputs,"basis":wrong})
            )
            .is_err());
    }
    let fresh = helper.resume_brief("report", None, None).unwrap();
    let basis = serde_json::from_value(fresh["data"]["required_basis"].clone()).unwrap();
    helper
        .insert_artifact_with_sources(
            "paper2",
            15,
            "report",
            RecordSources {
                basis: Some(&basis),
                adoptions: None,
                ..RecordSources::new(&inputs)
            },
            "memo",
            "corrected",
        )
        .unwrap();
    editor
        .write_raw("signAgain", 16, "review", vote("report", "paper2"))
        .unwrap();
    assert_eq!(
        helper.resume("report", None, None).unwrap()["data"]["state"],
        "DONE"
    );
    assert_eq!(client.verify().unwrap().event_count, 17);
}

#[test]
fn research_needs_two_source_roots_and_two_responsible_people() {
    let dir = tempdir().unwrap();
    let client = AxiomemClient::new(dir.path().join("roles.sqlite"));
    let mut cfg = config();
    let slots = &mut cfg["policies"]["claim"]["slots"];
    slots["first"]["actors"] = json!(["qiao"]);
    slots["other"]["actors"] = json!(["lab"]);
    // Both labs would answer to qiao, with no way to obtain an independent vote.
    assert!(client
        .init_configured(serde_json::from_value(cfg.clone()).unwrap())
        .is_err());
    cfg["policies"]["claim"]["slots"]["other"]["actors"] = json!(["lab", "second"]);
    client
        .init_configured(serde_json::from_value(cfg).unwrap())
        .unwrap();
    let mut lead = client.session("mei").unwrap();
    lead.insert_plan(
        "plan",
        0,
        json!([
            {"id":"claim","goal":"verify","criteria":"independent","requires":[]}
        ]),
    )
    .unwrap();
    lead.write_raw(
        "as1",
        1,
        "assign",
        json!({"task":"claim","to":"author","reason":"write"}),
    )
    .unwrap();
    client
        .session("author")
        .unwrap()
        .insert_artifact("hyp", 2, "claim", &BTreeMap::new(), "test", "text", None)
        .unwrap();
    let attest = |actor: &str, id: &str, n, slot: &str| {
        client
            .session(actor)
            .unwrap()
            .write_raw(
                id,
                n,
                "attest",
                json!({
                    "task":"claim","artifact":"hyp","slot":slot,"result":"support",
                    "sha256":sha256_hex_bytes(b"text"),"evidence":"checked","replaces":null
                }),
            )
            .unwrap();
    };
    attest("qiao", "one", 3, "first");
    attest("lab", "two", 4, "other");
    let mut signer = client.session("editor").unwrap();
    let vote = json!({"task":"claim","artifact":"hyp","verdict":"approve","reason":"checked"});
    let read = || signer.resume_brief("claim", None, None).unwrap()["data"].clone();
    let before = read();
    assert_eq!(before["state"], "EVIDENCE");
    assert_eq!(
        before["assurance"]["distinct_support_roots"],
        json!(["sampleA", "sampleB"])
    );
    assert_eq!(before["assurance"]["support_principals"], json!(["qiao"]));
    assert!(signer
        .write_raw("premature", 5, "review", vote.clone())
        .is_err());
    let mut second = client.session("second").unwrap();
    assert_eq!(
        second.resume_brief("claim", None, None).unwrap()["data"]["next_action"],
        "attest"
    );
    attest("second", "independent", 5, "other");
    let full = signer.record("hyp", None, None).unwrap();
    assert_eq!(
        full["data"]["assurance"]["support_principals"],
        json!(["qiao", "second"])
    );
    assert!(full["data"]["assurance"]["proof"]
        .to_string()
        .contains("two-people"));
    signer.write_raw("approved", 6, "review", vote).unwrap();
    assert_eq!(
        signer.resume_brief("claim", None, None).unwrap()["data"]["state"],
        "DONE"
    );
    second
        .write_raw(
            "undo",
            7,
            "revoke",
            json!({
                "task":"claim","evidence":"independent","reason":"bad measurement"
            }),
        )
        .unwrap();
    for (at, known, expected) in [(7, 7, "DONE"), (7, 8, "EVIDENCE"), (8, 8, "EVIDENCE")] {
        let packet = signer.resume_brief("claim", Some(at), Some(known)).unwrap();
        assert_eq!(packet["data"]["state"], expected);
    }
}

#[test]
fn typed_handoff_exposes_replaced_measurements_without_reviving_them() {
    let dir = tempdir().unwrap();
    let client = AxiomemClient::new(dir.path().join("handoff.sqlite"));
    let mut cfg = config();
    cfg["fact_schema"] = json!({"claim":{"first":{"count":"integer"},"other":{"count":"integer"}}});
    client
        .init_configured(serde_json::from_value(cfg).unwrap())
        .unwrap();
    let mut lead = client.session("mei").unwrap();
    let mut author = client.session("author").unwrap();
    let mut peer = client.session("analysis").unwrap();
    let mut first = client.session("qiao").unwrap();
    let mut other = client.session("second").unwrap();
    let mut editor = client.session("editor").unwrap();
    lead.insert_plan(
        "plan",
        0,
        json!([
            {"id":"claim","goal":"measure","criteria":"agree","requires":[]},
            {"id":"report","goal":"publish","criteria":"exact","requires":["claim"]}
        ]),
    )
    .unwrap();
    lead.assign_task("assign", 1, "claim", "author", "collect")
        .unwrap();
    lead.assign_task("own", 2, "report", "author", "draft")
        .unwrap();
    author
        .insert_artifact(
            "study",
            3,
            "claim",
            &BTreeMap::new(),
            "study",
            "observations",
            None,
        )
        .unwrap();
    let digest = sha256_hex_bytes(b"observations");
    let facts = BTreeMap::from([("count".into(), FactValue::Integer(51))]);
    let obs = Attestation {
        task: "claim",
        artifact: "study",
        sha256: &digest,
        slot: "first",
        result: "support",
        evidence: "counted",
        replaces: None,
        facts: Some(&facts),
    };
    first.attest("east", 4, obs).unwrap();
    other
        .attest(
            "west",
            5,
            Attestation {
                slot: "other",
                ..obs
            },
        )
        .unwrap();
    editor
        .insert_review("sign", 6, "claim", "study", "approve", "checked")
        .unwrap();
    let decision = author.resume_brief("report", None, None).unwrap();
    let values = &decision["data"];
    let inputs = serde_json::from_value(values["required_inputs"].clone()).unwrap();
    let basis = serde_json::from_value(values["required_basis"].clone()).unwrap();
    let claims: Claims = serde_json::from_value(values["required_claims"].clone()).unwrap();
    assert_eq!(claims["study"], facts);
    let pinned = RecordSources {
        basis: Some(&basis),
        claims: Some(&claims),
        ..RecordSources::new(&inputs)
    };
    author
        .insert_checkpoint_with_sources(
            "draft", 7, "report", pinned, "started", "check", "count=51",
        )
        .unwrap();
    author
        .offer_handoff("offer", 8, "report", "analysis", "draft", "transfer")
        .unwrap();
    peer.accept_handoff("accept", 9, "report", "offer").unwrap();
    peer.insert_artifact_with_sources("memo", 10, "report", pinned, "final", "count=51")
        .unwrap();
    editor
        .insert_review("approve", 11, "report", "memo", "approve", "checked")
        .unwrap();

    let saved = peer.sync(None, 1).unwrap();
    let revised = BTreeMap::from([("count".into(), FactValue::Integer(49))]);
    first
        .attest(
            "fix",
            12,
            Attestation {
                facts: Some(&revised),
                replaces: Some("east"),
                ..obs
            },
        )
        .unwrap();
    let page = peer.sync(saved["data"]["cursor"].as_str(), 1).unwrap();
    assert_eq!(page["data"]["changes"][0]["now"]["state"], "CONFLICT");
    assert_eq!(page["data"]["changes"][1]["impact"], "derived");
    let reader = client.read_only_session("analysis").unwrap();
    assert!(reader.sync(None, 1).unwrap()["data"]["write_expected"].is_null());
    for (known, grounded) in [(12, true), (13, false)] {
        let then = reader
            .audit(
                Some("fact:count=51"),
                AuditOptions {
                    at: Some(12),
                    known: Some(known),
                    operation: Some("submit"),
                    ..Default::default()
                },
            )
            .unwrap();
        let matches = then["data"]["events"].as_array().unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0]["excerpt"]["matches"][0]["grounded"], grounded);
        assert_eq!(matches[0]["record"]["usable"], grounded);
    }
}
