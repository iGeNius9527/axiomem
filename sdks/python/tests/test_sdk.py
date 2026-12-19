"""End-to-end tests for the zero-dependency Axiomem Python SDK and stdio MCP server."""

from __future__ import annotations

import json
import subprocess
import tempfile
import unittest
from pathlib import Path

from axiomem import (
    AxiomemClient,
    AxiomemError,
    ToolDispatcher,
    anthropic_tools,
    digest_content,
    openai_tools,
)


class PythonSdkTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.db = Path(self._tmp.name) / "test.sqlite"
        self.client = AxiomemClient(self.db)

    def test_multi_agent_handoff_and_takeover(self) -> None:
        self.client.init(
            title="Python SDK Handoff",
            roster={
                "lead": "lead",
                "model_a": "worker",
                "model_b": "worker",
                "reviewer": "reviewer",
            },
        )
        lead = self.client.session("lead")
        r = lead.insert_plan(
            "p1",
            0,
            [{"id": "analysis", "goal": "Evaluate metrics", "criteria": "Independent review", "requires": []}],
        )
        lead.assign_task("a1", r["head"], "analysis", "model_a", "initial")

        a = self.client.session("model_a")
        a.insert_checkpoint("cp1", 2, "analysis", {}, "Parsed raw logs", "Compute summary stats", "raw-data")
        a.offer_handoff("off1", 3, "analysis", "model_b", "cp1", "swap model A -> model B")

        # Frozen owner rejected
        with self.assertRaises(AxiomemError):
            a.insert_checkpoint("cp2", 4, "analysis", {}, "late write", "nope", "stale")

        b = self.client.session("model_b")
        pkt = b.resume("analysis")["data"]
        self.assertEqual(pkt["next_action"], "accept")
        b.accept_handoff("acc1", 4, "analysis", "off1")
        b.insert_artifact("art1", 5, "analysis", {}, "Final stats", "median=42")

        rev = self.client.session("reviewer")
        rev.insert_review("ok1", 6, "analysis", "art1", "approve", "verified")
        self.assertEqual(b.resume("analysis")["data"]["state"], "DONE")
        self.assertTrue(self.client.verify()["valid"])

        trace_text = self.client.trace(format="full")
        self.assertIn("model_a", trace_text)
        self.assertIn("model_b", trace_text)
        self.assertIn("sha256:", trace_text)

    def test_research_amendment_and_scoped_adoption(self) -> None:
        self.client.demo(scenario="research")
        nxt = self.client.session("next")
        rep18 = nxt.resume("report", at=18, known=18)["data"]
        self.assertEqual(rep18["state"], "RECHECK")
        self.assertEqual(
            rep18["changes"],
            [{"task": "claim", "used": "hyp", "usable_now": "hyp", "evidence_changed": True}],
        )

        # Fresh policy store testing insert_evidence -> amend_evidence -> retire_source -> adopt_finding
        db2 = Path(self._tmp.name) / "policy.sqlite"
        c2 = AxiomemClient(db2)
        c2.init(
            title="Evidence Amendment",
            roster={
                "lead": "lead",
                "w1": "worker",
                "w2": "worker",
                "editor": "reviewer",
                "qa1": "reviewer",
                "qa2": "reviewer",
            },
            policies={
                "claim": {
                    "kind": "research",
                    "signers": ["editor"],
                    "slots": {
                        "sA": {"actors": ["qa1"], "root": "rA"},
                        "sB": {"actors": ["qa2"], "root": "rB"},
                    },
                }
            },
        )
        lead = c2.session("lead")
        lead.insert_plan(
            "p1",
            0,
            [
                {"id": "claim", "goal": "Claim", "criteria": "2 roots", "requires": []},
                {"id": "memo", "goal": "Parallel memo", "criteria": "Adopt claim", "requires": []},
            ],
        )
        lead.assign_task("a1", 1, "claim", "w1", "own")
        lead.assign_task("a2", 2, "memo", "w2", "own")
        claim_text = "B outperforms A"
        c2.session("w1").insert_artifact("hyp", 3, "claim", {}, "claim", claim_text)
        sha = digest_content(claim_text)
        c2.session("qa1").insert_evidence("eA", 4, "claim", "hyp", sha, "sA", "support", "data A")
        c2.session("qa2").insert_evidence("eB0", 5, "claim", "hyp", sha, "sB", "refute", "bad entry")
        c2.session("qa2").amend_evidence("eB1", 6, "claim", "hyp", sha, "sB", "support", "fixed entry", "eB0")
        c2.session("editor").insert_review("okH", 7, "claim", "hyp", "approve", "2 roots verified")

        w2 = c2.session("w2")
        w2.adopt_finding("ad1", 8, "memo", "claim", "hyp", "executive summary")
        w2.insert_artifact("memo1", 9, "memo", {}, "memo", "Summary using hyp", adoptions=["hyp"])
        self.assertEqual(w2.resume("memo")["data"]["adoptions"][0]["status"], "active")

        lead.retire_source("retA", 10, "claim", "rA", "withdrawn")
        full_memo = w2.resume("memo")
        brief_memo = w2.resume("memo", brief=True)
        self.assertEqual(full_memo["data"]["state"], "RECHECK")
        self.assertEqual(full_memo["data"]["adoptions"][0]["status"], "needs_review")
        self.assertEqual(brief_memo["data"]["state"], full_memo["data"]["state"])
        self.assertEqual(brief_memo["data"]["next_action"], full_memo["data"]["next_action"])
        self.assertTrue(len(brief_memo["data"]["causal_ids"]) > 0)
        self.assertLess(
            len(json.dumps(brief_memo, separators=(",", ":"))),
            len(json.dumps(full_memo, indent=2)),
        )
        # Full resume lineage now includes cross-branch adopted finding `hyp`
        self.assertTrue(any(item["id"] == "hyp" for item in full_memo["data"]["evidence"]))

    def test_tool_dispatcher_and_schemas(self) -> None:
        self.assertEqual(len(openai_tools()), 4)
        self.assertEqual(len(anthropic_tools()), 4)

        self.client.init(
            title="Tool Dispatch",
            roster={"lead": "lead", "w1": "worker", "rev": "reviewer"},
        )
        lead_dispatch = ToolDispatcher(self.client.session("lead"))
        res = lead_dispatch.dispatch(
            "axiomem_insert",
            json.dumps(
                {
                    "event_id": "p1",
                    "expected": 0,
                    "operation": "plan",
                    "data": {"tasks": [{"id": "t1", "goal": "g", "criteria": "c", "requires": []}]},
                }
            ),
        )
        self.assertEqual(res["head"], 1)

        # Wrong category verb is rejected
        with self.assertRaises(AxiomemError):
            lead_dispatch.dispatch(
                "axiomem_insert",
                {"event_id": "bad", "expected": 1, "operation": "assign", "data": {}},
            )

        # Unauthorized role via tool dispatch is rejected
        worker_dispatch = ToolDispatcher(self.client.session("w1"))
        with self.assertRaises(AxiomemError):
            worker_dispatch.dispatch(
                "axiomem_update",
                {
                    "event_id": "badrole",
                    "expected": 1,
                    "operation": "assign",
                    "data": {"task": "t1", "to": "w1", "reason": "self-assign"},
                },
            )

        board = worker_dispatch.dispatch("axiomem_query", {"kind": "board"})
        self.assertEqual(board["data"]["tasks"][0]["id"], "t1")

    def test_search_and_superseded_exclusion(self) -> None:
        self.client.init(
            title="Search Demo",
            roster={"lead": "lead", "w1": "worker", "rev": "reviewer"},
        )
        lead = self.client.session("lead")
        lead.insert_plan(
            "p1",
            0,
            [{"id": "t1", "goal": "Ship search", "criteria": "Clean recall", "requires": []}],
        )
        lead.assign_task("a1", 1, "t1", "w1", "start")
        w1 = self.client.session("w1")
        w1.insert_checkpoint("cp1", 2, "t1", {}, "old draft", "keep working", "obsolete placeholder")
        w1.insert_artifact("art1", 3, "t1", {}, "final report", "xMemory hierarchical retrieval report")

        res = w1.search("hierarchical retrieval report t1", budget=250)
        self.assertEqual(res["actor"], "w1")
        self.assertEqual(res["head"], 4)
        data = res["data"]
        self.assertLessEqual(data["estimated_tokens"], 250)
        comp_ids = [c["id"] for c in data["components"]]
        self.assertIn("art1", comp_ids)
        self.assertNotIn("cp1", comp_ids)
        self.assertGreaterEqual(data["superseded_excluded_count"], 1)

        # ToolDispatcher forwards kind='search' and budget
        via_tool = ToolDispatcher(w1).dispatch(
            "axiomem_query",
            {"kind": "search", "target": "hierarchical retrieval report t1", "budget": 200},
        )
        self.assertLessEqual(via_tool["data"]["estimated_tokens"], 200)
        self.assertIn("art1", [c["id"] for c in via_tool["data"]["components"]])
        self.assertNotIn("cp1", [c["id"] for c in via_tool["data"]["components"]])

        # Bi-temporal query sees cp1 when it was active at seq 3
        hist = w1.search("old draft obsolete placeholder", budget=250, at=3, known=3)
        self.assertEqual(hist["at"], 3)
        self.assertEqual(hist["known"], 3)
        self.assertIn("cp1", [c["id"] for c in hist["data"]["components"]])

        # Invalid budget, invalid embedder, and missing query target rejected
        with self.assertRaises(AxiomemError):
            w1.search("report", budget=0)
        with self.assertRaises(AxiomemError):
            w1.search("report", embedder="bogus")
        with self.assertRaises(AxiomemError):
            w1.query("search")

        # Embedder modes (tfidf, dense, hybrid) and verbose_context vs compact
        oai_props = openai_tools()[0]["function"]["parameters"]["properties"]
        ant_props = anthropic_tools()[0]["input_schema"]["properties"]
        for props in (oai_props, ant_props):
            self.assertEqual(props["embedder"]["enum"], ["tfidf", "dense", "hybrid"])
            self.assertEqual(props["verbose_context"]["type"], "boolean")

        for mode in ("tfidf", "dense", "hybrid"):
            mode_res = w1.search("hierarchical retrieval report t1", budget=250, embedder=mode)
            self.assertEqual(mode_res["embedder"], mode)
            self.assertEqual(mode_res["render_style"], "compact")
            mode_ids = [c["id"] for c in mode_res["data"]["components"]]
            self.assertIn("art1", mode_ids)
            self.assertNotIn("cp1", mode_ids)

        compact_hyb = w1.search("hierarchical retrieval report t1", budget=400, embedder="hybrid")
        verbose_hyb = ToolDispatcher(w1).dispatch(
            "axiomem_query",
            {
                "kind": "search",
                "target": "hierarchical retrieval report t1",
                "budget": 400,
                "embedder": "hybrid",
                "verbose_context": True,
            },
        )
        self.assertEqual(verbose_hyb["embedder"], "hybrid")
        self.assertEqual(verbose_hyb["render_style"], "verbose")
        self.assertGreater(
            verbose_hyb["data"]["estimated_tokens"],
            compact_hyb["data"]["estimated_tokens"],
        )

    def test_stdio_mcp_server(self) -> None:
        self.client.init(
            title="MCP Smoke",
            roster={"lead": "lead", "w1": "worker", "rev": "reviewer"},
        )
        requests = [
            {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05"}},
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
            {
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "axiomem_insert",
                    "arguments": {
                        "event_id": "p1",
                        "expected": 0,
                        "operation": "plan",
                        "data": {"tasks": [{"id": "core", "goal": "Build core", "criteria": "Tests pass", "requires": []}]},
                    },
                },
            },
            {
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {"name": "axiomem_query", "arguments": {"kind": "board"}},
            },
            {
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {"name": "axiomem_query", "arguments": {"kind": "resume", "target": "core", "brief": True}},
            },
            {
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "axiomem_query",
                    "arguments": {"kind": "search", "target": "Build core", "budget": 180},
                },
            },
            {
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "axiomem_query",
                    "arguments": {
                        "kind": "search",
                        "target": "Build core",
                        "budget": 250,
                        "embedder": "hybrid",
                        "verbose_context": True,
                    },
                },
            },
        ]
        stdin_data = "\n".join(json.dumps(r) for r in requests) + "\n"
        proc = subprocess.run(
            [self.client.binary, "mcp", "--db", str(self.db), "--actor", "lead"],
            input=stdin_data,
            text=True,
            capture_output=True,
            check=True,
        )
        lines = [json.loads(line) for line in proc.stdout.strip().splitlines()]
        self.assertEqual(len(lines), 7)  # notification emits no response
        self.assertEqual(lines[0]["result"]["serverInfo"]["name"], "axiomem")
        self.assertIn("kind='search'", lines[0]["result"]["instructions"])
        self.assertEqual(len(lines[1]["result"]["tools"]), 4)
        self.assertFalse(lines[2]["result"]["isError"])
        self.assertEqual(lines[2]["result"]["structuredContent"]["head"], 1)
        self.assertEqual(lines[3]["result"]["structuredContent"]["data"]["tasks"][0]["id"], "core")
        self.assertFalse(lines[4]["result"]["isError"])
        self.assertEqual(lines[4]["result"]["structuredContent"]["data"]["state"], "UNASSIGNED")
        self.assertNotIn("\n", lines[4]["result"]["content"][0]["text"])
        self.assertFalse(lines[5]["result"]["isError"])
        self.assertNotIn("\n", lines[5]["result"]["content"][0]["text"])
        search_payload = lines[5]["result"]["structuredContent"]
        self.assertEqual(search_payload["head"], 1)
        self.assertEqual(search_payload["embedder"], "tfidf")
        self.assertEqual(search_payload["render_style"], "compact")
        self.assertLessEqual(search_payload["data"]["estimated_tokens"], 180)
        self.assertIn("task:core", [c["id"] for c in search_payload["data"]["components"]])
        self.assertFalse(lines[6]["result"]["isError"])
        self.assertNotIn("\n", lines[6]["result"]["content"][0]["text"])
        hybrid_payload = lines[6]["result"]["structuredContent"]
        self.assertEqual(hybrid_payload["embedder"], "hybrid")
        self.assertEqual(hybrid_payload["render_style"], "verbose")
        self.assertGreater(
            hybrid_payload["data"]["estimated_tokens"],
            search_payload["data"]["estimated_tokens"],
        )


if __name__ == "__main__":
    unittest.main()
