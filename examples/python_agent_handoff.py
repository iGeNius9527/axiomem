"""Runnable end-to-end demo: Multi-agent/model handoff, evidence amendment, and causal trace."""

from __future__ import annotations

import tempfile
from pathlib import Path

from axiomem import AxiomemClient, digest_content


def main() -> None:
    with tempfile.TemporaryDirectory() as tmp:
        db = Path(tmp) / "handoff-demo.sqlite"
        client = AxiomemClient(db)

        client.init(
            title="Multi-Model Handoff & Maker's Mark Demo",
            roster={
                "lead": "lead",
                "agent_model_a": "worker",
                "agent_model_b": "worker",
                "editor": "reviewer",
                "source_a": "reviewer",
                "source_b": "reviewer",
            },
            policies={
                "claim": {
                    "kind": "research",
                    "signers": ["editor"],
                    "slots": {
                        "lab_a": {"actors": ["source_a"], "root": "cohort_a"},
                        "lab_b": {"actors": ["source_b"], "root": "cohort_b"},
                    },
                }
            },
        )

        # 1. Lead defines plan and assigns tasks
        lead = client.session("lead")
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

        # 2. Agent A (Model A) inserts claim, collects evidence, and signs off
        claim_text = "Cohort comparison indicates treatment B improves retention over A."
        claim_sha = digest_content(claim_text)
        client.session("agent_model_a").insert_artifact("hyp1", 3, "claim", {}, "Initial hypothesis", claim_text)
        client.session("source_a").insert_evidence("evA", 4, "claim", "hyp1", claim_sha, "lab_a", "support", "A: 42% vs 55%")
        client.session("source_b").insert_evidence("evB", 5, "claim", "hyp1", claim_sha, "lab_b", "support", "B: 40% vs 51%")
        client.session("editor").insert_review("sig1", 6, "claim", "hyp1", "approve", "Two independent roots verified.")

        # 3. Agent A checkpoints brief and hands off cleanly to Agent B (different model/session!)
        client.session("agent_model_a").insert_checkpoint(
            "cp1",
            7,
            "brief",
            {"claim": "hyp1"},
            "Verified claim digest and drafted outline.",
            "Expand limitations and submit brief bound to hyp1.",
            "Outline referencing hyp1.",
        )
        client.session("agent_model_a").offer_handoff("off1", 8, "brief", "agent_model_b", "cp1", "Replacing Model A with Model B")

        # 4. Agent B starts fresh with ZERO prior chat history and resumes from Axiomem
        agent_b = client.session("agent_model_b")
        pkt = agent_b.resume("brief")["data"]
        print(f"[Agent B resume before accept] next_action={pkt['next_action']}, checkpoint={pkt['last_record']['id']}")
        agent_b.accept_handoff("acc1", 9, "brief", "off1")
        agent_b.insert_artifact("brief1", 10, "brief", {"claim": "hyp1"}, "Decision brief v1", "Brief citing hyp1.")
        client.session("editor").insert_review("sigB1", 11, "brief", "brief1", "approve", "Approved v1.")

        # 5. Later, Source B amends its evidence (claim text SHA-256 unchanged!)
        client.session("source_b").amend_evidence(
            "evB_fix", 12, "claim", "hyp1", claim_sha, "lab_b", "support", "B corrected: 40% vs 49%", "evB"
        )
        client.session("editor").insert_review("sig2", 13, "claim", "hyp1", "approve", "Re-signed after correction.")

        # 6. Agent B detects RECHECK + evidence_changed=True automatically!
        recheck = agent_b.resume("brief")["data"]
        print(f"[Agent B resume after amendment] state={recheck['state']}, changes={recheck['changes']}")

        # 7. Human inspects the complete causal trace (Maker's Mark provenance)
        print()
        print(client.trace(format="full"))


if __name__ == "__main__":
    main()
