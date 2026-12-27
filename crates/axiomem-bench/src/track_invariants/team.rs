//! Independent oracle for human delegation, observations and time. Two people
//! each have an account on both source roots. Each of four channels is absent,
//! supports one of two values, refutes, is revoked, or is corrected later.

use axiomem_core::{create_configured_store, Event, World};
use axiomem_ontology::sha256_hex_bytes;
use serde_json::{json, Value};

use crate::{BenchError, MetricValue, TrackOutput};

fn push(stream: &mut Vec<Event>, actor: &str, op: &str, id: &str, data: Value) {
    stream.push(Event {
        seq: stream.len() + 1,
        actor: actor.into(),
        op: op.into(),
        id: id.into(),
        data,
        time: "2026-01-01T00:00:00Z".into(),
    });
}

#[derive(Clone, Copy)]
enum View {
    Then,
    Revised,
    Current,
}

fn expected(channels: [usize; 4], view: View) -> (bool, bool, Option<i64>) {
    let mut roots = [false; 2];
    let mut people = [false; 2];
    let mut readings = [false; 2];
    let mut negative = false;
    for (i, state) in channels.into_iter().enumerate() {
        let value = match (state, view) {
            (3, _) => {
                negative = true;
                continue;
            }
            (1, _) | (4, View::Then) | (5, View::Current) => 0,
            (2, _) | (5, View::Then) => 1,
            _ => continue,
        };
        roots[i % 2] = true;
        people[i / 2] = true;
        readings[value] = true;
    }
    let mixed = readings == [true, true] || (negative && readings.contains(&true));
    let allow = !mixed && !negative && !roots.contains(&false) && !people.contains(&false);
    let value = allow.then_some(if readings[0] { 90 } else { 91 });
    (allow, mixed, value)
}

pub(super) fn run(out: &mut TrackOutput) -> Result<(), BenchError> {
    let directory = tempfile::tempdir()?;
    let config = create_configured_store(
        directory.path().join("team.sqlite"),
        serde_json::from_value(json!({
            "title":"Cross-check",
            "roster":{"lead":"lead","owner":"worker","editor":"reviewer",
                "p":"reviewer","p_bot":"reviewer","q":"reviewer","q_bot":"reviewer"},
            "delegations":{"p_bot":"p","q_bot":"q"},
            "policies":{"measure":{"kind":"research","signers":["editor"],"slots":{
                "A":{"actors":["p","q"],"root":"east"},
                "B":{"actors":["p_bot","q_bot"],"root":"west"}
            }}},
            "fact_schema":{"measure":{"A":{"count":"integer"},"B":{"count":"integer"}}}
        }))?,
    )?;
    let mut base = Vec::new();
    push(
        &mut base,
        "lead",
        "plan",
        "plan",
        json!({"tasks":[
            {"id":"measure","goal":"measure","criteria":"agree","requires":[]},
            {"id":"brief","goal":"report","criteria":"exact","requires":["measure"]}
        ]}),
    );
    for task in ["measure", "brief"] {
        push(
            &mut base,
            "lead",
            "assign",
            &format!("own_{task}"),
            json!({"task": task, "to":"owner","reason":"assignment"}),
        );
    }
    push(
        &mut base,
        "owner",
        "submit",
        "item",
        json!({
            "task":"measure","inputs":{},"summary":"test","content":"count"
        }),
    );
    let digest = sha256_hex_bytes(b"count");
    let vote = json!({"task":"measure","artifact":"item","verdict":"approve","reason":"agree"});
    let mut total = 0;
    let mut passed = 0;
    let mut approvals = 0;
    for mask in 0..6usize.pow(4) {
        let states = std::array::from_fn(|i| mask / 6usize.pow(i as u32) % 6);
        let mut events = base.clone();
        let mut late = Vec::new();
        for (i, actor) in ["p", "p_bot", "q", "q_bot"].into_iter().enumerate() {
            let state = states[i];
            if state == 0 {
                continue;
            }
            let id = format!("lab{i}");
            let mut data = json!({
                "task":"measure","artifact":"item","sha256":digest,
                "slot": if i % 2 == 0 {"A"} else {"B"},
                "result":if state == 3 {"refute"} else {"support"},
                "evidence":"observation","replaces":null
            });
            if state != 3 {
                data["facts"] = json!({"count": if state == 2 || state == 5 {91} else {90}});
            }
            push(&mut events, actor, "attest", &id, data.clone());
            if state == 4 {
                push(
                    &mut late,
                    actor,
                    "revoke",
                    &format!("void{i}"),
                    json!({"task":"measure","evidence":id,"reason":"withdrawn"}),
                );
            } else if state == 5 {
                data["facts"]["count"] = json!(90);
                data["replaces"] = json!(id);
                push(&mut late, actor, "attest", &format!("fix{i}"), data);
            }
        }
        let cutoff = events.len();
        for mut event in late {
            event.seq = events.len() + 1;
            events.push(event);
        }
        for (at, known, view) in [
            (cutoff, cutoff, View::Then),
            (cutoff, events.len(), View::Revised),
            (events.len(), events.len(), View::Current),
        ] {
            let (allow, mixed, value) = expected(states, view);
            let world = World::from_project(&config, &events[..at], &events[at..known])?;
            let actual = world.validate("editor", "review", &vote).is_ok();
            let mut correct = actual == allow && world.model.has(&["conflict", "item"]) == mixed;
            out.gates.false_accepts += usize::from(actual && !allow);
            // Only project a new signature at a live horizon. A retrospective
            // view never receives a signature from a later point in time.
            if allow && actual && matches!(view, View::Current) {
                let mut signed = events.clone();
                push(&mut signed, "editor", "review", "pass", vote.clone());
                let signed = World::from_project(&config, &signed, &[])?;
                let resume = signed.resume_brief("owner", "brief")?;
                let mut report = json!({"task":"brief","inputs":{"measure":"item"},
                    "basis":resume["required_basis"],"claims":{"item":{"count":value}},
                    "content":"report","summary":"summary"});
                correct &= resume["required_claims"] == report["claims"]
                    && signed.validate("owner", "submit", &report).is_ok();
                report["claims"]["item"]["count"] = json!(99);
                let false_number = signed.validate("owner", "submit", &report).is_ok();
                out.gates.false_accepts += usize::from(false_number);
                correct &= !false_number;
                approvals += 1;
            }
            passed += usize::from(correct);
            total += 1;
        }
    }
    out.metrics.push(MetricValue::ratio(
        "invariants.team.qualified_observations", "invariants","team_observation_states",passed,total,
        format!("6^4 channels × 3 views, two human principals and two roots. {approvals} live approvals also tested for wrong values with current IDs."),
    ));
    Ok(())
}
