"""Restart, fork and concurrency behavior of host-managed subscription cursors."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Barrier, Event
import unittest
from unittest.mock import patch

from axiomem import AxiomemClient, AxiomemError
from axiomem.inbox import Inbox


class InboxTests(unittest.TestCase):
    def setUp(self):
        self.stack = ExitStack()
        self.addCleanup(self.stack.close)
        self.root = Path(self.stack.enter_context(TemporaryDirectory()))
        self.state = self.root / "inbox.sqlite"
        self.client = self.prepare("team", "original")
        self.reader = self.stack.enter_context(self.client.connect("lead", read_only=True))
        self.inbox = Inbox(self.reader, self.state, "summary")

    def prepare(self, path, goal):
        client = AxiomemClient(self.root / (path + ".sqlite"))
        client.init("Team", {"lead": "lead", "bot": "worker", "review": "reviewer"},
                    delegations={"bot": "lead"})
        with client.connect("lead") as lead:
            lead.insert_plan("plan", 0, [{"id": "job", "requires": [], "goal": goal, "criteria": "review"}])
            lead.assign_task("assign", 1, "job", "bot", "write")
        return client

    def test_restart_keeps_unconfirmed_range_even_as_team_appends(self):
        def run(*args):
            result = subprocess.run(
                [sys.executable, "-B", "-m", "axiomem.inbox", str(self.client.db_path), "lead",
                 "--state", str(self.state), "--consumer", "summary", *args],
                capture_output=True, text=True,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            return json.loads(result.stdout)

        original = run("--limit", "10")
        self.assertIsNone(original["data"]["write_expected"])
        self.assertFalse(original["data"]["has_more"])
        self.client.session("bot").insert_checkpoint("note", 2, "job", {}, "draft", "submit", "private body")
        replay = run("--limit", "1")
        self.assertEqual((replay["head"], replay["at"], replay["known"]), (3, 2, 2))
        for key in ("events", "cursor", "changes", "attention"):
            self.assertEqual(original["data"][key], replay["data"][key])
        self.assertTrue(replay["data"]["has_more"])
        cursor = replay["data"]["cursor"]
        self.assertTrue(run("--ack", cursor)["advanced"])
        next_page = run()
        self.assertEqual([e["id"] for e in next_page["data"]["events"]], ["note"])
        self.assertFalse(run("--ack", cursor)["advanced"])
        self.assertEqual(run(), next_page)
        self.assertTrue(self.inbox.ack(next_page["data"]["cursor"]))
        self.assertEqual(run()["data"]["events"], [])
        self.assertEqual(self.client.verify(replay=True)["event_count"], 3)
        self.assertNotIn(b"private body", self.state.read_bytes())
        if os.name == "posix":
            self.assertEqual(self.state.stat().st_mode & 0o077, 0)

    def test_positions_are_independent_even_for_the_same_human_principal(self):
        final = self.reader.sync()["data"]["cursor"]
        with self.assertRaises(AxiomemError):
            self.inbox.ack(final)
        first = self.inbox.poll(limit=1)["data"]["cursor"]
        with self.assertRaises(AxiomemError):
            self.inbox.ack(final)
        self.assertTrue(self.inbox.ack(first))
        self.assertEqual(self.inbox.poll(limit=1)["data"]["cursor"], final)
        self.assertFalse(self.inbox.ack(first))
        self.assertTrue(self.inbox.ack(final))
        with self.assertRaises(AxiomemError):
            self.inbox.ack(first)
        for actor, consumer in [("lead", "dashboard"), ("bot", "summary"), ("review", "summary")]:
            other = Inbox(self.client.session(actor), self.state, consumer)
            self.assertEqual(other.poll(limit=1)["data"]["cursor"], first)
        self.assertEqual(self.inbox.poll()["data"]["events"], [])

    def test_foreign_or_diverging_store_does_not_consume_pending_work(self):
        pending = self.inbox.poll(limit=2)["data"]["cursor"]
        fork = self.prepare("fork", "different")
        other = Inbox(fork.session("lead"), self.state, "summary")
        with self.assertRaises(AxiomemError):
            other.poll()
        with self.assertRaises(AxiomemError):
            other.ack(pending)
        self.assertTrue(self.inbox.ack(pending))
        with self.assertRaises(AxiomemError):
            other.poll()
        self.assertEqual(self.inbox.poll()["data"]["events"], [])

    def test_foreign_files_and_bad_arguments_fail_closed(self):
        before = self.client.verify()
        foreign = self.root / "wrong-file"
        foreign.write_bytes(b"other application")
        for path in (self.client.db_path, foreign):
            with self.assertRaises(AxiomemError):
                Inbox(self.reader, path, "summary").poll()
        self.assertEqual(foreign.read_bytes(), b"other application")
        self.assertEqual(self.client.verify(), before)
        if os.name == "posix":
            link = self.root / "alias"
            link.symlink_to(self.state)
            with self.assertRaises(AxiomemError):
                Inbox(self.reader, link, "summary").poll()
        for label in ("", "../other", "tab\tid", "z"*64):
            with self.assertRaises(AxiomemError):
                Inbox(self.reader, self.state, label)
        for n in (0, True, -1, 101, 1.5):
            with self.assertRaises(AxiomemError):
                self.inbox.poll(limit=n)
        for token in ("", None, "1:a", "01:"+"a"*64):
            with self.assertRaises(AxiomemError):
                self.inbox.ack(token)
        self.assertFalse(self.state.exists())

    def test_ack_from_multiple_process_clients_advances_once(self):
        sessions = [self.stack.enter_context(self.client.connect("lead", read_only=True)) for _ in range(5)]
        workers = [Inbox(s, self.state, "summary") for s in sessions]
        barrier = Barrier(len(workers), timeout=10)

        def worker(box):
            barrier.wait()
            cursor = box.poll(limit=1)["data"]["cursor"]
            barrier.wait()
            return box.ack(cursor)

        with ThreadPoolExecutor(max_workers=len(workers)) as pool:
            self.assertEqual(sum(pool.map(worker, workers)), 1)
        self.assertEqual(self.inbox.poll()["data"]["from"], 1)

    def test_stalled_poller_cannot_rewind_another_process(self):
        other = Inbox(self.client.session("lead"), self.state, "summary")
        arrived, resume = Event(), Event()
        sync = self.reader.sync

        def stall(*args, **kwargs):
            page = sync(*args, **kwargs)
            arrived.set()
            self.assertTrue(resume.wait(10))
            return page

        with patch.object(self.reader, "sync", side_effect=stall), ThreadPoolExecutor(max_workers=1) as pool:
            pending = pool.submit(self.inbox.poll, limit=1)
            try:
                self.assertTrue(arrived.wait(10))
                self.assertTrue(other.ack(other.poll(limit=2)["data"]["cursor"]))
            finally:
                resume.set()
            with self.assertRaisesRegex(AxiomemError, "changed concurrently"):
                pending.result()
        self.assertEqual(self.inbox.poll()["data"]["events"], [])
