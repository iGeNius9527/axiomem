"""Verify typed claims across people, tools, corrections and scoped adoptions."""

from contextlib import ExitStack
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from axiomem import AxiomemClient, AxiomemError, ToolDispatcher, digest_content


ROSTER = {"lead": "lead", "writer": "worker", "a": "reviewer", "b": "reviewer", "signer": "reviewer"}
FIELDS = {"samples": "integer", "unit": "text", "verified": "boolean"}
INITIAL = {"samples": 51, "unit": "条", "verified": True}
REVISED = {**INITIAL, "samples": 49}


def policy(kind):
    slots = {name: {"actors": [name]} for name in ("a", "b")}
    if kind == "research":
        for name in slots:
            slots[name]["root"] = f"cohort_{name}"
    return {"study": {"kind": kind, "signers": ["signer"], "slots": slots}}


class ObservationTests(unittest.TestCase):
    def setUp(self):
        self.stack = ExitStack()
        self.addCleanup(self.stack.close)
        folder = self.stack.enter_context(TemporaryDirectory())
        self.path = Path(folder) / "memory.sqlite"
        self.client = AxiomemClient(self.path)

    def prepare(self, kind):
        self.client.init("Observations", ROSTER, policy(kind), delegations={"writer": "lead"},
                         fact_schema={"study": {"a": FIELDS, "b": FIELDS}})
        sessions = {a: self.stack.enter_context(self.client.connect(a)) for a in ROSTER}
        lead = sessions["lead"]
        lead.insert_plan("plan", 0, [
            {"id": task, "goal": "Check measurements", "criteria": "agree", "requires": []}
            for task in ("study", "note")
        ])
        lead.assign_task("as1", 1, "study", "writer", "check")
        lead.assign_task("as2", 2, "note", "writer", "summarize")
        sessions["writer"].insert_artifact("claim", 3, "study", {}, "measurement", "source")
        return sessions

    def test_invalid_or_ambiguous_schemas_fail_before_creation(self):
        for schema in ({}, {"missing": {"a": FIELDS}}, {"study": {"x": FIELDS}},
                       {"study": {"a": {}}}, {"study": {"a": {"1x": "integer"}}},
                       {"study": {"a": FIELDS, "b": {"samples": "text"}}},
                       {"study": {"a": {"samples": "float"}}}):
            with self.subTest(schema=schema), self.assertRaises(AxiomemError):
                self.client.init("invalid", ROSTER, policy("research"), delegations={}, fact_schema=schema)
            self.assertFalse(self.path.exists())
        with self.assertRaises(AxiomemError):
            self.client.init("legacy", ROSTER, policy("research"), fact_schema={"study": {"a": FIELDS}})
        self.assertFalse(self.path.exists())

    def test_owner_needs_an_independent_provider_for_each_declared_slot(self):
        policies = policy("research")
        policies["study"]["slots"]["c"] = {"actors": ["worker_bot"], "root": "lab_c"}
        team = {**ROSTER, "worker_bot": "reviewer", "other": "worker"}
        self.client.init("Ownership", team, policies, delegations={"worker_bot": "writer"},
                         fact_schema={"study": {"c": FIELDS}})
        with self.client.connect("lead") as lead:
            lead.insert_plan("p", 0, [{"id": "study", "goal": "Agree", "criteria": "C required", "requires": []}])
            with self.assertRaisesRegex(AxiomemError, "independent evidence providers"):
                lead.assign_task("bad", 1, "study", "writer", "would depend on own measurements")
            self.assertEqual(lead.assign_task("owner", 1, "study", "other", "independent")["head"], 2)

    def test_mismatch_correction_adoption_and_historical_proof(self):
        s = self.prepare("research")
        self.assertEqual(s["a"].contract()["data"]["fact_schema"]["study"]["a"], FIELDS)
        sha = digest_content("source")
        for facts in (None, {}, {**INITIAL, "samples": True}, {**INITIAL, "samples": 51.0},
                      {**INITIAL, "samples": "51"}, {**INITIAL, "unit": " "},
                      {**INITIAL, "verified": 1}, {**INITIAL, "extra": 1}):
            with self.subTest(facts=facts), self.assertRaises(AxiomemError):
                s["a"].insert_evidence("first", 4, "study", "claim", sha, "a", "support", "test", facts=facts)
        s["a"].insert_evidence("first", 4, "study", "claim", sha, "a", "support", "test", facts=INITIAL)
        s["b"].insert_evidence("next", 5, "study", "claim", sha, "b", "support", "test", facts=REVISED)
        signer = s["signer"]
        brief = signer.resume("study", brief=True)["data"]
        self.assertEqual(brief["state"], "CONFLICT")
        self.assertEqual(brief["assurance"]["disputed_fields"], ["samples"])
        self.assertEqual(brief["next_action"], "investigate")
        with self.assertRaises(AxiomemError):
            signer.insert_review("v1", 6, "study", "claim", "approve", "overlooked")
        s["a"].amend_evidence("fix", 6, "study", "claim", sha, "a", "support", "corrected",
                              "first", facts=REVISED)
        signer.insert_review("v1", 7, "study", "claim", "approve", "checked")
        writer = s["writer"]
        writer.adopt_finding("take", 8, "note", "study", "claim", "measurement")
        link = writer.resume("note", brief=True)["data"]["adoptions"][0]
        self.assertEqual(link["claims"], {"claim": REVISED})
        self.assertEqual(link["basis"], {"claim": ["fix", "next"]})
        for claims in (None, {}, {"claim": INITIAL}, {"claim": {**REVISED, "verified": 1}},
                       {"claim": REVISED, "other": REVISED}):
            with self.subTest(claims=claims), self.assertRaisesRegex(AxiomemError, "structured claim mismatch"):
                writer.insert_artifact("draft", 9, "note", {}, "test", "test", adoptions=["claim"],
                                       basis=link["basis"], claims=claims)
        with self.assertRaises(AxiomemError):
            writer.insert_artifact("draft", 9, "note", {}, "unused", "unused", claims=link["claims"])
        ToolDispatcher(writer).dispatch("axiomem_insert", {
            "operation": "submit", "event_id": "draft", "expected": 9, "data": {
                "task": "note", "inputs": {}, "summary": "test", "content": "49 条",
                "adoptions": ["claim"], "basis": link["basis"], "claims": link["claims"],
            },
        })
        signer.insert_review("vote", 10, "note", "draft", "approve", "checked")
        old = signer.record("draft")["data"]
        self.assertEqual(old["claims"]["claim"], REVISED)
        self.assertTrue(any(row["fact"] == ["supportedClaim", "draft", "claim", "samples", "49"]
                            for row in old["claim_proof"]))
        self.assertEqual(signer.record("claim")["data"]["assurance"]["verified_facts"], REVISED)
        self.assertEqual(signer.audit("samples", author="a")["data"]["events"][0]["facts"], INITIAL)
        # Literal numbers in text, names and JSON are not typed observations.
        audit = signer.audit("fact:samples=49", limit=2)["data"]
        self.assertEqual([e["id"] for e in audit["events"]], ["next", "fix"])
        self.assertEqual(audit["next_after"], 7)
        hit = signer.audit("fact:samples=49", after=7)["data"]["events"][0]
        self.assertEqual((hit["id"], hit["excerpt"]["field"]), ("draft", "claims"))
        self.assertEqual(hit["excerpt"]["matches"], [{"source": "claim", "value": 49, "grounded": True}])
        self.assertEqual(signer.audit("fact:samples", task="study", author="a")["data"]["events"][0]
                         ["excerpt"]["matches"][0], {"source": "claim", "value": 51, "grounded": False})
        self.assertEqual(len(signer.audit('fact:unit="条"')["data"]["events"]), 4)
        self.assertEqual(len(signer.audit("fact:verified=true", operation="submit")["data"]["events"]), 1)
        for query in ('fact:samples="49"', "fact:verified=1", "fact:count=49", "fact:samples=4"):
            self.assertFalse(signer.audit(query)["data"]["events"])
        for query in ("fact:", "fact:samples=49.0", "fact:samples=null", "fact:unit=条", "fact:count=[]"):
            with self.subTest(query=query), self.assertRaises(AxiomemError):
                signer.audit(query)
        # Loss of a *different* witness also invalidates the reported quantity.
        s["b"].revoke_evidence("retract", 11, "study", "next", "withdraw reading")
        self.assertFalse(signer.record("draft")["data"]["claim_proof"])
        self.assertEqual(signer.record("draft", at=11, known=11)["data"], old)
        revised = signer.record("draft", at=11, known=12)["data"]
        self.assertTrue(revised["stale"])
        self.assertFalse(revised["claim_proof"])
        self.assertEqual(revised["claims"], old["claims"])
        for known in (11, 12):
            item = self.client.session("signer").audit("fact:samples=49", task="note", at=11,
                                                       known=known)["data"]["events"][0]
            self.assertEqual(item["excerpt"]["matches"][0]["grounded"], known == 11)
            self.assertEqual(item["record"]["usable"], known == 11)
        self.assertEqual(self.client.verify(replay=True)["replayed_events"], 12)

    def test_release_cannot_use_an_early_or_superseded_signature(self):
        s = self.prepare("release")
        sha = digest_content("source")
        editor = s["signer"]
        with self.assertRaises(AxiomemError):
            editor.insert_review("early", 4, "study", "claim", "approve", "missing")
        s["a"].insert_evidence("fail", 4, "study", "claim", sha, "a", "fail", "crashed")
        s["a"].amend_evidence("test1", 5, "study", "claim", sha, "a", "pass", "passed", "fail", facts=INITIAL)
        s["b"].insert_evidence("test2", 6, "study", "claim", sha, "b", "pass", "passed", facts=INITIAL)
        editor.insert_review("sign", 7, "study", "claim", "approve", "verified")
        self.assertEqual(editor.resume("study")["data"]["state"], "DONE")
        s["a"].amend_evidence("again", 8, "study", "claim", sha, "a", "pass", "re-run", "test1", facts=INITIAL)
        self.assertEqual(editor.resume("study")["data"]["state"], "REVIEW")
        self.assertEqual(editor.audit("id:sign")["data"]["events"][0]["status"], "obsolete")
        editor.insert_review("renewed", 9, "study", "claim", "approve", "verified")
        self.assertEqual(self.client.verify(replay=True)["replayed_events"], 10)
