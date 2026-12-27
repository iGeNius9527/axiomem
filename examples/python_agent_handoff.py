"""Runnable end-to-end demo: Multi-agent/model handoff, evidence amendment, and causal trace."""

from __future__ import annotations

import argparse
from contextlib import ExitStack
import json
import tempfile
from pathlib import Path

from axiomem import AxiomemClient, AxiomemError, digest_content


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--db", type=Path, help="save this synthetic history to a new database for inspection")
    args = parser.parse_args()
    if args.db is not None and (args.db.exists() or args.db.is_symlink()):
        parser.error("--db must point to a new file")
    with ExitStack() as sessions:
        db = args.db
        if db is None:
            db = Path(sessions.enter_context(tempfile.TemporaryDirectory())) / "handoff-demo.sqlite"
        client = AxiomemClient(db)

        config = Path(__file__).with_name("configs") / "explicit-team.json"
        client.init(**json.loads(config.read_text(encoding="utf-8")))

        # Each session owns an independent actor-bound MCP process.
        lead = sessions.enter_context(client.connect("lead"))
        agent_a = sessions.enter_context(client.connect("agent_model_a"))
        editor = sessions.enter_context(client.connect("editor"))
        source_b = sessions.enter_context(client.connect("source_b"))
        # 1. The lead defines the plan and assigns both tasks.
        lead.insert_plan(
            "plan1",
            0,
            [
                {"id": "claim", "goal": "Validate treatment effect", "criteria": "2 independent roots", "requires": []},
                {"id": "brief", "goal": "Write decision brief", "criteria": "Bound to valid claim", "requires": ["claim"]},
            ],
        )
        lead.assign_task("assign1", 1, "claim", "agent_model_a", "Initial research owner")
        lead.assign_task("assign2", 2, "brief", "agent_model_a", "Initial brief owner")

        # 2. Model A submits a claim. Independent people supply observations and sign.
        claim_text = "Cohort comparison indicates treatment B improves retention over A."
        claim_sha = digest_content(claim_text)
        agent_a.insert_artifact("hyp1", 3, "claim", {}, "Initial hypothesis", claim_text)
        client.session("source_a").insert_evidence(
            "evA", 4, "claim", "hyp1", claim_sha, "lab_a", "support", "A: 42% vs 55%",
            facts={"a_before_pct": 42, "a_after_pct": 55},
        )
        source_b.insert_evidence(
            "evB", 5, "claim", "hyp1", claim_sha, "lab_b", "support", "B: 40% vs 51%",
            facts={"b_before_pct": 40, "b_after_pct": 51},
        )
        editor.insert_review("sig1", 6, "claim", "hyp1", "approve", "Two independent roots verified.")

        # 3. Agent A checkpoints brief and hands off cleanly to Agent B (different model/session!)
        start = agent_a.resume("brief", brief=True)
        assert start["data"]["required_basis"] == {"hyp1": ["evA", "evB"]}
        agent_a.insert_checkpoint(
            "cp1",
            start["head"],
            "brief",
            start["data"]["required_inputs"],
            "Verified claim digest and drafted outline.",
            "Expand limitations and submit brief bound to hyp1.",
            "Outline referencing hyp1.",
            basis=start["data"]["required_basis"], claims=start["data"]["required_claims"],
        )
        agent_a.offer_handoff("off1", 8, "brief", "agent_model_b", "cp1", "Replacing Model A with Model B")

        # 4. Agent B has no chat history. Get the handoff and its evidence together.
        agent_b = sessions.enter_context(client.connect("agent_model_b"))
        first = agent_b.search("outline lab_b", task="brief")
        pkt = first["data"]["resume"]
        assert pkt["next_action"] == "accept" and pkt["record"]["id"] == "cp1"
        print(f"[Agent B] next_action={pkt['next_action']}, checkpoint={pkt['record']['id']}")
        agent_b.accept_handoff("acc1", first["head"], "brief", pkt["handoff"]["offer"])
        ready = agent_b.search("lab_b", task="brief")
        assert "51%" in ready["data"]["rendered_context"]
        receipt = agent_b.insert_artifact(
            "brief1", ready["head"], "brief", ready["data"]["resume"]["required_inputs"],
            "Decision brief v1", "Lab B reports 40% vs 51% (hyp1).",
            basis=ready["data"]["resume"]["required_basis"],
            claims=ready["data"]["resume"]["required_claims"],
        )
        editor.insert_review("sigB1", receipt["head"], "brief", "brief1", "approve", "Approved v1.")

        # 5. Later, Source B amends its evidence (claim text SHA-256 unchanged!)
        # In a real deployment persist this cursor separately after processing the snapshot.
        cursor = agent_b.sync()["data"]["cursor"]
        source_b.amend_evidence(
            "evB_fix", 12, "claim", "hyp1", claim_sha, "lab_b", "support", "B corrected: 40% vs 49%", "evB",
            facts={"b_before_pct": 40, "b_after_pct": 49},
        )
        editor.insert_review("sig2", 13, "claim", "hyp1", "approve", "Re-signed after correction.")

        # 6. The claim is usable again, but the old brief consumed a different basis.
        delta = agent_b.sync(cursor)["data"]
        assert not delta["has_more"] and delta["write_expected"] == 14
        impact = next(c for c in delta["changes"] if c["task"] == "brief")
        assert impact["impact"] == "derived" and impact["now"]["state"] == "RECHECK"
        then = agent_b.audit("id:evB", at=12, known=12)["data"]["events"][0]
        now = agent_b.audit("id:evB", at=12, known=14)["data"]["events"][0]
        assert then["status"] == "active" and now["voided_by"] == "evB_fix"
        print(f"[History] evB was {then['status']}, now {now['status']} by {now['voided_by']}")
        response = agent_b.search("lab_b corrected", task="brief", budget=120)
        recheck = response["data"]["resume"]
        change = recheck["changes"][0]
        assert recheck["state"] == "RECHECK" and recheck["next_action"] == "revalidate"
        assert change["evidence_changed"] and change["used"] == change["usable_now"] == "hyp1"
        assert change["changed_by"] == "evB_fix" and change["approved_by"] == "sig2"
        context = response["data"]["rendered_context"]
        assert "49%" in context and "51%" not in context
        print(f"[Agent B] state={recheck['state']}, changes={recheck['changes']}")
        print(context)

        # 7. Check the full source at the same horizons before updating the brief.
        claim = agent_b.record(change["usable_now"], at=response["at"], known=response["known"])["data"]
        corrected = next(e for e in claim["assurance"]["primary"] if e["id"] == change["changed_by"])
        assert corrected["void_by"] is None and corrected["result"] == "support"
        assert corrected["root"] == "cohort_b" and corrected["replaces"] == "evB"
        # Even a client that knows the latest head cannot silently reuse the old basis.
        try:
            agent_b.insert_artifact(
                "brief2", response["head"], "brief", recheck["required_inputs"],
                "Unverified brief", "Lab B reports 40% vs 51% (hyp1).",
                basis=ready["data"]["resume"]["required_basis"],
            )
        except AxiomemError as exc:
            if "evidence basis mismatch" not in str(exc):
                raise
        else:
            raise RuntimeError("an obsolete basis was accepted")

        # A correct set of IDs with old measurements is rejected independently.
        try:
            agent_b.insert_artifact(
                "brief2", response["head"], "brief", recheck["required_inputs"],
                "Old reading", "Lab B reports 40% vs 51% (hyp1).",
                basis=recheck["required_basis"], claims=ready["data"]["resume"]["required_claims"],
            )
        except AxiomemError as exc:
            if "structured claim mismatch" not in str(exc):
                raise
        else:
            raise RuntimeError("a conflicting reading was accepted")

        # Generate the prose from the exact fields the store will check.
        facts = recheck["required_claims"]["hyp1"]
        assert corrected["facts"]["b_after_pct"] == facts["b_after_pct"] == 49
        text = f"Lab B reports {facts['b_before_pct']}% vs {facts['b_after_pct']}% (hyp1, {corrected['id']})."
        receipt = agent_b.insert_artifact(
            "brief2", response["head"], "brief", recheck["required_inputs"],
            "Decision brief v2", text, basis=recheck["required_basis"], claims=recheck["required_claims"],
        )
        editor.insert_review("sigB2", receipt["head"], "brief", "brief2", "approve", "Checked corrected data.")
        final = agent_b.resume("brief", brief=True)["data"]
        assert final["state"] == "DONE" and final["record"]["id"] == "brief2"
        verified = client.verify(anchor=cursor, replay=True, record="brief1", content="Lab B reports 40% vs 51% (hyp1).")
        assert verified["anchored_at"] == 12 and verified["replayed_events"] == 16
        assert verified["record"]["matches"] and not verified["record"]["usable"]
        assert verified["record"]["identity"]["principal"] == "mei"
        by_person = editor.audit(principal="mei", operation="submit")["data"]["events"]
        assert [e["id"] for e in by_person] == ["brief1", "brief2"]
        proof = editor.record("brief2")["data"]["claim_proof"]
        assert any(row["fact"] == ["supportedClaim", "brief2", "hyp1", "b_after_pct", "49"] for row in proof)
        print(f"[Editor approved] state={final['state']}, record={final['record']['id']}")
        for n in (51, 49):
            events = editor.audit(f"fact:b_after_pct={n}")["data"]["events"]
            assert all(hit["excerpt"]["matches"][0]["grounded"] == (n == 49) for hit in events)
            print(f"[Audit] {n}% in " + ", ".join(hit["id"] for hit in events))
        if args.db:
            print(f"[Inspect] {db} | saved prefix after event 12 | {cursor}")

        # 8. A human can still inspect the full history, including the old evidence.
        print()
        print(client.trace(format="full"))


if __name__ == "__main__":
    main()
