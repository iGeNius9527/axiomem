"""Cross-check the typed handoff through every valid (work, knowledge) pair."""

from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from axiomem import AxiomemClient


class HandoffTimelineTests(unittest.TestCase):
    def test_all_typed_horizons(self):
        root = Path(__file__).resolve().parents[3]
        with TemporaryDirectory() as directory:
            db = Path(directory) / "handoff.sqlite"
            subprocess.run([sys.executable, "-B", str(root / "examples/python_agent_handoff.py"),
                            "--db", str(db)], stdout=subprocess.DEVNULL, check=True)
            client = AxiomemClient(db)
            with client.connect("editor", read_only=True) as session:
                events = session.history(limit=100)["data"]["events"]
                self.assertEqual(len(events), 16)
                for at in range(17):
                    for known in range(at, 17):
                        with self.subTest(at=at, known=known):
                            self.check_horizon(session, events, at, known)

    def check_horizon(self, session, events, at, known):
        time = {"at": at, "known": known}
        # First approval at 7, correction at 13, re-approval at 14.
        # Knowledge can invalidate an old approval but cannot import a later one.
        expected = 51 if 7 <= at and known < 13 else (49 if at >= 14 else None)
        if at:
            basis = {} if expected is None else {"hyp1": ["evA", "evB" if expected == 51 else "evB_fix"]}
            for brief in (True, False):
                decision = session.resume("brief", brief=brief, **time)["data"]
                self.assertEqual(decision["required_claims"].get("hyp1", {}).get("b_after_pct"), expected)
                self.assertEqual(decision["required_basis"], basis)

        def lookup(query):
            return session.search(query, budget=300, **time)["data"]["rendered_context"]

        # A plan produces a constraint per task, not a component named after the plan.
        tasks = [lookup("id:task:" + task) for task in ("brief", "claim")]
        self.assertEqual([bool(t) for t in tasks], [bool(at)] * 2)
        self.assertCountEqual(lookup("[#1]").splitlines(), tasks if at else [])
        for event in events[1:]:
            seq, name = event["seq"], event["id"]
            rows = session.audit("id:" + name, **time)["data"]["events"]
            self.assertEqual(len(rows), int(seq <= at), name)
            mark = f"[#{seq}]"
            if rows:
                row = rows[0]
                self.assertEqual((row["seq"], row["author"]), (seq, event["actor"]))
                other = session.audit(mark, **time)["data"]["events"][0]
                self.assertEqual(row["event_hash"], other["event_hash"])
                if name in ("evB", "evB_fix"):
                    self.assertEqual(row["usable_as_support"], expected == (51 if name == "evB" else 49))
                if name == "evB":
                    self.assertEqual(row["status"] == "voided", known >= 13)
                if name in ("brief1", "brief2"):
                    valid = at == known == 12 if name == "brief1" else at == 16
                    self.assertEqual(row["record"]["usable"], valid)
            for query in ("id:" + name, mark):
                text = lookup(query)
                self.assertEqual(bool(text), bool(rows and rows[0]["status"] == "active"), query)
                if text:
                    self.assertTrue(text.startswith(f"{mark} {name}: "), text)

        for value, ids in [(51, {"evB", "cp1", "brief1"}), (49, {"evB_fix", "brief2"}), (99, set())]:
            hits = session.audit(f"fact:b_after_pct={value}", **time)["data"]["events"]
            self.assertEqual([r["id"] for r in hits], [e["id"] for e in events[:at] if e["id"] in ids])
            for row in hits:
                self.assertEqual(row["excerpt"]["matches"],
                                 [{"value": value, "source": "hyp1", "grounded": value == expected}])
