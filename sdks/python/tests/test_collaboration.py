"""Independent local MCP clients share one append-only team history."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

from axiomem import AxiomemClient, AxiomemError, ToolDispatcher


class TeamSessionTests(unittest.TestCase):
    def setUp(self):
        workspace = TemporaryDirectory()
        self.addCleanup(workspace.cleanup)
        self.client = AxiomemClient(Path(workspace.name) / "team.sqlite")

    def test_archive_parity_and_role_boundary(self):
        self.client.demo("research")
        cli = self.client.session("next")
        with self.client.connect("next") as resident:
            tool = ToolDispatcher(resident)
            for query in [
                {"kind": "audit", "target": "[#7]", "at": 15, "known": 21},
                {"kind": "audit", "target": "related:hyp", "author": "editor", "limit": 2},
                {"kind": "audit", "task": "claim", "operation": "attest", "after": 8},
                {"kind": "audit", "target": "--not-a-flag"},
                {"kind": "sync"},
                {"kind": "trace", "target": "claim", "at": 8},
                {"kind": "search", "task": "claim", "target": "id:first"},
            ]:
                self.assertEqual(tool.dispatch("axiomem_query", query), cli.query(**query))
            for bad in [
                {"kind": "audit", "actor": "lead", "target": "id:first"},
                {"kind": "audit", "author": 3},
                {"kind": "audit", "target": "id:first", "operation": "retire_all"},
                {"kind": "audit", "author": "fake"},
                {"kind": "audit", "target": "id:"},
                {"kind": "sync", "target": "10:invalid"},
                {"kind": "sync", "at": 15},
                {"kind": "sync", "task": "claim"},
                {"kind": "board", "author": "next"},
            ]:
                for session in (cli, resident):
                    with self.subTest(query=bad), self.assertRaises(AxiomemError):
                        ToolDispatcher(session).dispatch("axiomem_query", bad)
            saved = resident.sync()["data"]["cursor"]
            self.assertEqual(resident.sync(saved)["data"]["events"], [])
            self.assertEqual(resident.audit("id:copy2")["data"]["events"][0]["voided_by"], "removeA")
            self.assertNotIn("copy2", resident.search("id:copy2")["data"]["rendered_context"])
            with self.assertRaises(AttributeError):
                resident.actor = "lead"
        with self.assertRaises(AxiomemError):
            resident.sync()
        with self.assertRaises(AxiomemError):
            with self.client.connect("forged"):
                self.fail("unauthorized session opened")
        with self.assertRaises(AxiomemError):
            self.client.session("forged").query("trace")

    def test_ambiguous_tool_and_project_json_cannot_choose_a_last_value(self):
        binary, db = self.client.binary, str(self.client.db_path)
        config = self.client.db_path.parent / "ambiguous.json"
        config.write_text('{"title":"test","roster":{"lead":"lead","r":"reviewer","a":"worker"},'
                          '"delegations":{"a":"r","a":"lead"}}', encoding="utf-8")
        proc = subprocess.run([binary, "init", db, str(config), "--require-team"], capture_output=True, text=True)
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("duplicate JSON object key", proc.stderr)
        self.assertFalse(self.client.db_path.exists())

        self.client.demo("workflow", stop=5)
        data = r'{"task":"source","inputs":{},"summary":"x","content":"A","co\u006etent":"B"}'
        args = '{"operation":"submit","event_id":"ambiguous","expected":5,"data":' + data + '}'
        dispatcher = ToolDispatcher(self.client.session("yan"))
        with self.assertRaisesRegex(AxiomemError, "duplicate JSON object key"):
            dispatcher.dispatch("axiomem_insert", args)
        proc = subprocess.run([binary, "insert", db, "yan", "ambiguous", "5", "submit", data],
                              capture_output=True, text=True)
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("duplicate JSON object key", proc.stderr)
        message = ('{"jsonrpc":"2.0","id":1,"method":"tools/call",'
                   '"params":{"name":"axiomem_insert","arguments":' + args + '}}')
        mcp = subprocess.run([binary, "mcp", "--db", db, "--actor", "yan"], input=message + "\n",
                             capture_output=True, text=True, check=True)
        self.assertIn("duplicate JSON object key", json.loads(mcp.stdout)["error"]["message"])
        self.assertEqual(self.client.verify()["event_count"], 5)

    def test_mcp_read_only_rejects_writes_and_logs_no_payloads(self):
        self.client.demo("workflow", stop=5)
        directory = self.client.db_path.parent
        with self.client.connect("yan", read_only=True, call_log_dir=directory) as reader:
            self.assertTrue(reader.contract()["data"]["read_only"])
            self.assertEqual(reader.contract()["data"]["allowed"], {})
            self.assertIsNone(reader.sync()["data"]["write_expected"])
            reader.search("private search string", task="source")
            with self.assertRaisesRegex(AxiomemError, "read-only"):
                reader.insert_artifact("secret_event", 5, "source", {}, "secret summary", "secret body")
            with self.assertRaises(AxiomemError):
                reader.query("secret_kind")
        self.assertEqual(self.client.verify()["event_count"], 5)
        with self.client.connect("yan", call_log_dir=directory) as writer:
            writer.insert_artifact("safe_id", 5, "source", {}, "secret summary", "secret body")
        files = list(directory.glob("axiomem-*.jsonl"))
        self.assertEqual(len(files), 2)
        rows = []
        for path in files:
            data = path.read_text(encoding="utf-8")
            self.assertNotIn("secret", data)
            self.assertNotIn("private", data)
            rows.extend(json.loads(line) for line in data.splitlines())
        self.assertEqual(len(rows), 7)
        self.assertEqual(sum(row["ok"] for row in rows), 5)
        self.assertTrue(all(row["actor"] == "yan" and row["elapsed_us"] >= 0 for row in rows))
        self.assertEqual([row["id"] for row in rows if "id" in row], ["safe_id"])
        with self.assertRaises(AxiomemError):
            with self.client.connect("yan", call_log_dir=directory / "missing"):
                self.fail("missing audit directory should fail before processing calls")

    def test_verified_bytes_and_principal_filter_across_separate_agents(self):
        self.client.init(
            "共享记忆", {"mei": "lead", "writer": "worker", "agent": "worker", "editor": "reviewer"},
            delegations={"writer": "mei", "agent": "mei"},
        )
        with self.client.connect("mei") as lead, self.client.connect("writer") as writer:
            lead.insert_plan("plan", 0, [{"id": "memo", "goal": "记录", "criteria": "归档", "requires": []}])
            lead.assign_task("assign", 1, "memo", "writer", "撰写")
            original = "旧报告\n数值 51%\n"
            writer.insert_checkpoint("d1", 2, "memo", {}, "草稿", "复核", original)
            saved = lead.sync()["data"]["cursor"]
            self.assertIn("51%", lead.search("id:d1", task="memo")["data"]["rendered_context"])
            self.assertEqual(lead.search("id:d1", task="memo", budget=1)["data"]["rendered_context"], "")
            writer.offer_handoff("handoff", 3, "memo", "agent", "d1", "交接")
            successor = self.client.session("agent")
            successor.accept_handoff("received", 4, "memo", "handoff")
            successor.insert_artifact("m1", 5, "memo", {}, "已核验", "新报告 49%")
            self.client.session("editor").insert_review("v1", 6, "memo", "m1", "approve", "复核完成")
            self.assertEqual(lead.search("id:d1", task="memo")["data"]["rendered_context"], "")
            self.assertIn("51%", lead.search("id:d1", task="memo", at=3, known=3)["data"]["rendered_context"])
            self.assertEqual(lead.search("id:d1", task="memo")["data"]["rendered_context"], "")
            entries = lead.audit(principal="mei", task="memo")["data"]["events"]
            self.assertEqual([e["author"] for e in entries], ["mei", "mei", "writer", "writer", "agent", "agent"])
            self.assertEqual(entries, successor.audit(principal="mei")["data"]["events"])
            self.assertEqual(len(lead.audit(principal="mei", author="writer")["data"]["events"]), 2)
            self.assertFalse(lead.audit(principal="mei", operation="review")["data"]["events"])
            with self.assertRaises(AxiomemError):
                lead.audit(principal="agent")
            with self.assertRaises(AxiomemError):
                lead.query("board", principal="mei")
        verified = self.client.verify(anchor=saved, replay=True, record="d1", content=original)
        self.assertEqual(verified["anchored_at"], 3)
        self.assertEqual(verified["replayed_events"], 7)
        self.assertEqual(verified["record"]["status"], "superseded")
        self.assertTrue(verified["record"]["matches"])
        self.assertFalse(verified["record"]["usable"])
        self.assertEqual(verified["record"]["identity"]["principal"], "mei")
        self.assertTrue(self.client.verify(record="m1", content="新报告 49%")["record"]["usable"])
        for params in ({"anchor": "0:" + "0"*64}, {"record": "d1"}, {"content": original},
                       {"record": "d1", "content": original.rstrip()}, {"record": "m1", "content": original}):
            with self.subTest(params=params), self.assertRaises(AxiomemError):
                self.client.verify(**params)

    def test_search_cache_never_crosses_scope_style_or_horizon(self):
        self.client.demo("research")
        fresh = self.client.session("next")
        with self.client.connect("next") as resident:
            for task, mode, at, known, verbose in [
                ("report", "tfidf", 18, 18, False), ("claim", "tfidf", 18, 18, False),
                ("claim", "dense", 18, 18, False), ("claim", "dense", 18, 18, True),
                ("claim", "dense", 16, 18, True), (None, "dense", 16, 18, True),
                ("claim", "tfidf", 16, 16, False), ("claim", "tfidf", 16, 24, False),
            ]:
                args = dict(task=task, embedder=mode, at=at, known=known, verbose_context=verbose)
                for target in ("labC columns", "id:contrary", "id:fix", "id:assign-claim"):
                    self.assertEqual(fresh.search(target, **args), resident.search(target, **args))
            with self.assertRaises(AxiomemError):
                resident.audit(principal="next")

    def test_process_race_idempotency_and_recovery(self):
        self.client.demo("workflow", stop=5)
        actors = ("yan", "fei")
        assignments = {"yan": ("source", "log1"), "fei": ("notes", "interview")}
        with ExitStack() as stack:
            connections = {a: stack.enter_context(self.client.connect(a)) for a in actors}
            reader = stack.enter_context(self.client.connect("mo"))
            initial = reader.sync()
            barrier = Barrier(2, timeout=10)

            def submit(actor):
                session = connections[actor]
                head = session.sync()["data"]["write_expected"]
                task, event = assignments[actor]
                barrier.wait()
                try:
                    return session.insert_artifact(event, head, task, {}, "checked", "clean")
                except AxiomemError as exc:
                    return str(exc)

            with ThreadPoolExecutor(max_workers=2) as pool:
                results = dict(zip(actors, pool.map(submit, actors)))
            winners = [a for a, r in results.items() if isinstance(r, dict)]
            self.assertEqual(len(winners), 1, results)
            winner = winners[0]
            loser = next(a for a in actors if a != winner)
            self.assertIn("stale head", results[loser])
            new = connections[loser].sync(initial["data"]["cursor"])
            self.assertEqual(new["data"]["events"][0]["author"], winner)
            task, event = assignments[loser]
            next_action = connections[loser].resume(task, brief=True)
            self.assertEqual(next_action["data"]["next_action"], "work")
            receipt = connections[loser].insert_artifact(event, next_action["head"], task, {}, "checked", "clean")
            self.assertEqual(receipt["head"], 7)
            retry = connections[loser].insert_artifact(event, 5, task, {}, "checked", "clean")
            self.assertTrue(retry["duplicate"])
            self.assertEqual(retry["seq"], 7)
            with self.assertRaises(AxiomemError):
                connections[winner].insert_artifact(event, 7, task, {}, "checked", "clean")
            with self.assertRaises(AxiomemError):
                connections[loser].insert_review("self", 7, task, event, "approve", "untrusted")
            first = reader.sync(initial["data"]["cursor"], limit=1)
            self.assertTrue(first["data"]["has_more"])
            self.assertIsNone(first["data"]["write_expected"])
            final = reader.sync(first["data"]["cursor"])
            self.assertEqual(final["data"]["write_expected"], 7)
            self.assertEqual(reader.audit("id:" + event)["data"]["events"][0]["author"], loser)
            self.assertEqual(self.client.verify()["event_count"], 7)
            self.assertEqual(reader.sync(final["data"]["cursor"])["data"]["changes"], [])
            # A single resident session also serializes calls from concurrent clients.
            with ThreadPoolExecutor(max_workers=4) as pool:
                samples = list(pool.map(lambda i: reader.audit("[#%d]" % i), range(1, 8)))
            self.assertEqual([s["data"]["events"][0]["seq"] for s in samples], list(range(1, 8)))
