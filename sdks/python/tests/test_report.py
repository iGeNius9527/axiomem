"""The UI gets its answers and both history horizons from the real engine."""

import base64
import hashlib
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from axiomem import AxiomemClient, AxiomemError, digest_content
from axiomem.report import collect_report, generate_report, write_report


def payload(html):
    return json.loads(html.split('<script id="data" type="application/json">')[1].split("</script>")[0])


class ReportTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.client = AxiomemClient(self.root / "memory.sqlite")

    def sample(self):
        self.client.init(
            "Lab </script><img src=x> & __REPORT_JSON__",
            {"lead": "lead", "bot": "worker", "a": "reviewer", "b": "reviewer", "editor": "reviewer"},
            {"lab": {"kind": "research", "signers": ["editor"], "slots": {
                "a": {"actors": ["a"], "root": "site_a"}, "b": {"actors": ["b"], "root": "site_b"},
            }}},
            delegations={"bot": "lead"},
            fact_schema={"lab": {"b": {"total": "integer", "unit": "text", "ok": "boolean"}}},
        )
        lead = self.client.session("lead")
        lead.insert_plan("p", 0, [{"id": "lab", "requires": [], "goal": "Count", "criteria": "review"}])
        lead.assign_task("task", 1, "lab", "bot", "work")
        content = "PRIVATE_BODY_NOT_IN_HTML"
        sha = digest_content(content)
        self.client.session("bot").insert_artifact("r", 2, "lab", {}, "</script> 中文概要", content)
        self.client.session("a").insert_evidence("first", 3, "lab", "r", sha, "a", "support", "check")
        b = self.client.session("b")
        facts = {"total": 9223372036854775807, "unit": "台", "ok": True}
        b.insert_evidence("old", 4, "lab", "r", sha, "b", "support", "initial", facts=facts)
        editor = self.client.session("editor")
        editor.insert_review("ok", 5, "lab", "r", "approve", "checked")
        cursor = editor.sync()["data"]["cursor"]
        b.amend_evidence("fix", 6, "lab", "r", sha, "b", "support", "NEW_PROSE", "old",
                         facts={**facts, "total": 812345})
        editor.insert_review("again", 7, "lab", "r", "approve", "checked again")
        return cursor

    def test_views_are_engine_answers_and_preserve_typed_values(self):
        cursor = self.sample()
        previous = self.client.verify()
        report = collect_report(self.client, "editor", anchor=cursor, replay=True)
        self.assertTrue(report["anchored"] and report["replayed"])
        self.assertEqual(self.client.verify(), previous)
        now, then, revised = report["views"]
        self.assertEqual([(v["at"], v["known"]) for v in report["views"]], [(8, 8), (6, 6), (6, 8)])
        self.assertEqual(then["at_hash"], cursor.split(":")[1])
        self.assertEqual(now["events"][2]["identity"], {"kind": "agent", "principal": "lead"})
        self.assertEqual(then["tasks"][0]["state"], "DONE")
        self.assertEqual(revised["tasks"][0]["state"], "EVIDENCE")
        self.assertTrue(then["events"][4]["usable_as_support"])
        self.assertFalse(revised["events"][4]["usable_as_support"])
        self.assertFalse(now["events"][4]["usable_as_support"])
        self.assertTrue(now["events"][4]["record"]["usable"])
        self.assertTrue(now["events"][6]["usable_as_support"])
        self.assertEqual(now["events"][6]["replaces"], "old")
        values = {v["field"]: v["json"] for v in then["events"][4]["values"]}
        self.assertEqual(values, {"total": "9223372036854775807", "ok": "true", "unit": '"台"'})
        self.assertTrue(all(v["grounded"] for v in then["events"][4]["values"]))
        self.assertFalse(any(v["grounded"] for v in now["events"][4]["values"]))

    def test_historical_work_excludes_future_positive_data_and_prose(self):
        self.sample()
        for known in (6, 8):
            report = payload(generate_report(self.client, "editor", at=6, known=known))
            for view in report["views"]:
                self.assertEqual(len(view["events"]), 6)
                self.assertNotIn("NEW_PROSE", json.dumps(view))
                self.assertNotIn('"json": "812345"', json.dumps(view))
            self.assertEqual(report["views"][0]["events"][4]["status"], "active" if known == 6 else "voided")

    def test_json_is_inert_and_record_bodies_are_excluded(self):
        self.sample()
        html = generate_report(self.client, "editor")
        self.assertNotIn("PRIVATE_BODY_NOT_IN_HTML", html)
        self.assertNotIn(str(self.root), html)
        self.assertNotIn("<img src=x>", html)
        self.assertNotIn("innerHTML", html)
        self.assertEqual(html.count("</script>"), 2)
        self.assertIn("default-src 'none'", html)
        script = html.split("<script>")[1].split("</script>")[0]
        digest = base64.b64encode(hashlib.sha256(script.encode()).digest()).decode()
        self.assertIn("script-src 'sha256-" + digest + "'", html)
        report = payload(html)
        self.assertEqual(report["project"], "Lab </script><img src=x> & __REPORT_JSON__")
        self.assertEqual(report["views"][0]["events"][2]["summary"], "</script> 中文概要")

    def test_unknown_actor_wrong_anchor_and_bad_horizons_fail(self):
        self.client.demo("workflow", stop=4)
        with self.assertRaises(AxiomemError):
            collect_report(self.client, "unknown")
        for args in ({"anchor": "3:" + "0" * 64}, {"at": 4, "known": 3}, {"at": True},
                     {"known": 5}, {"at": -1}):
            with self.subTest(args=args), self.assertRaises(AxiomemError):
                collect_report(self.client, "yan", **args)
        zero = collect_report(self.client, "yan", known=0)["views"][0]
        self.assertEqual(zero["events"], [])
        self.assertEqual(zero["tasks"], [])
        self.assertEqual(zero["at_hash"], zero["known_hash"])

    def test_multiple_pages_and_a_concurrent_append(self):
        self.client.init("Team", {"lead": "lead", "worker": "worker", "reviewer": "reviewer"})
        lead = self.client.session("lead")
        lead.insert_plan("p", 0, [{"id": "task", "requires": [], "goal": "Draft", "criteria": "review"}])
        lead.assign_task("a", 1, "task", "worker", "write")
        with self.client.connect("worker") as worker:
            for n in range(101):
                worker.insert_checkpoint(f"draft{n}", n + 2, "task", {}, "step", "next", "hidden")
            connect = self.client.connect

            def append_then_open(actor, *, read_only):
                self.assertTrue(read_only)
                worker.insert_checkpoint("newer", 103, "task", {}, "later", "next", "hidden")
                return connect(actor, read_only=read_only)

            with patch.object(self.client, "connect", side_effect=append_then_open):
                view = collect_report(self.client, "lead")["views"][0]
        self.assertEqual(view["at"], 103)
        self.assertEqual([e["seq"] for e in view["events"]], list(range(1, 104)))
        self.assertEqual(view["events"][-1]["id"], "draft100")
        self.assertEqual(self.client.verify()["event_count"], 104)

    def test_write_creates_private_file_and_refuses_overwrite_or_symlink(self):
        path = self.root / "report.axiomem.html"
        write_report(path, "first")
        with self.assertRaises(FileExistsError):
            write_report(path, "second")
        self.assertEqual(path.read_text(encoding="utf-8"), "first")
        if os.name == "posix":
            self.assertEqual(path.stat().st_mode & 0o077, 0)
            other = self.root / "other"
            link = self.root / "alias"
            link.symlink_to(other)
            with self.assertRaises(FileExistsError):
                write_report(link, "third")
            self.assertFalse(other.exists())
