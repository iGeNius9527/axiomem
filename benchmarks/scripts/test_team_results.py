"""Regression tests for the public, redacted benchmark receipts. No live clients."""

import contextlib
import copy
import io
import json
from pathlib import Path
import unittest

import check_team_results as grader
from direct_mcp import valid_sequence


def read(name):
    base = Path(__file__).resolve().parents[1] / "results" / "team_memory"
    return json.loads((base / (name + ".json")).read_text(encoding="utf-8"), object_pairs_hook=grader.unique)


class GradingTests(unittest.TestCase):
    def setUp(self):
        self.enter = contextlib.ExitStack()
        self.addCleanup(self.enter.close)
        self.enter.enter_context(contextlib.redirect_stdout(io.StringIO()))

    def test_release_gate_rejects_reduced_workload_even_with_perfect_scores(self):
        reference = read("suite")
        fresh = copy.deepcopy(reference)
        fresh["perf"] = {}
        fresh["metrics"].reverse()
        grader.check_current(fresh, reference)
        for change in ("remove", "duplicate", "shrink", "rename", "gate", "score"):
            report = copy.deepcopy(fresh)
            cases = report["metrics"]
            item = next(m for m in cases if m["id"] == "retrieval.team_context.budget_compliance")
            if change == "remove":
                cases.remove(item)
            elif change == "duplicate":
                cases.append(item)
            elif change == "shrink":
                item["passed"] = item["total"] = 1
            elif change == "rename":
                item["dataset"] = "other"
            elif change == "gate":
                report["safety_gates"]["future_horizon_leaks"] = 1
            else:
                item["passed"] -= 1
            with self.subTest(change=change), self.assertRaises(ValueError):
                grader.check_current(report, reference)

    def test_duplicate_keys_are_not_silent_overwrites(self):
        with self.assertRaisesRegex(ValueError, "duplicate"):
            json.loads('{"nested":{"passed":false,"passed":true}}', object_pairs_hook=grader.unique)

    def test_reading_late_or_without_a_current_snapshot_does_not_count(self):
        # Construct a synthetic transcript with the same sequence as the
        # archived successful handoff, varying one observation at a time.
        calls = [
            {"tool": "axiomem_query", "kind": k, "ok": True, "head": 13, "at": 13, "known": 13}
            for k in ("sync", "audit", "search", "record")
        ] + [{"tool": "axiomem_insert", "operation": "submit", "ok": True}]
        self.assertTrue(valid_sequence(calls, "correct", 13))
        self.assertFalse(valid_sequence(calls[:-2]+calls[-2:][::-1], "correct", 13))
        self.assertFalse(valid_sequence(calls[:-1], "correct", 13))
        self.assertFalse(valid_sequence(calls[:1]*7+calls, "correct", 13))
        for item, field, value in [(0, "ok", False), (1, "ok", False), (2, "head", 14),
                                   (3, "at", 12), (3, "known", 12), (4, "operation", "review")]:
            probe = copy.deepcopy(calls)
            probe[item][field] = value
            with self.subTest(item=item, field=field):
                self.assertFalse(valid_sequence(probe, "correct", 13))
        self.assertTrue(valid_sequence(calls[:2], "diagnose", 13))
        self.assertFalse(valid_sequence(calls, "diagnose", 13))

    def test_archived_order_and_field_receipts(self):
        original = read("mcp-05")
        self.assertEqual(grader.direct(original), 1)
        self.assertEqual(grader.direct(read("mcp-02")), 1)  # failed reads followed by a successful read
        self.assertEqual(grader.direct(read("mcp-01")), 0)
        for key in ("late_read", "failed_sync", "failed_read", "event", "diagnosis", "client", "tool"):
            report = copy.deepcopy(original)
            step = report["steps"][2]
            calls = step["calls"]
            if key == "late_read":
                calls[-2:] = calls[-2:][::-1]
            elif key == "failed_sync":
                calls[0]["ok"] = False
            elif key == "failed_read":
                calls[-2]["ok"] = False
            elif key == "event":
                calls[-1]["seq"] += 1
            elif key == "diagnosis":
                report["steps"][0]["checks"]["fields_correct"] = ["state"] * 4
            elif key == "client":
                step["client"] = "fixture"
            elif key == "tool":
                calls[-1]["tool"] = "axiomem_update"
            with self.subTest(change=key), self.assertRaises(ValueError):
                grader.direct(report)

    def test_zero_is_a_real_measurement_and_new_receipts_bind_the_horizon(self):
        original = read("mcp-06")
        self.assertEqual(original["values"], [58, 0])
        self.assertEqual(grader.direct(original), 1)
        for row in original["steps"]:
            self.assertTrue(valid_sequence(row["calls"], row["step"], row["head_before"]))
        for index, field, value in [(0, "head", 0), (1, "at", 12), (2, "known", 12), (-1, "duplicate", True)]:
            report = copy.deepcopy(original)
            report["steps"][2]["calls"][index][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                grader.direct(report)

    def test_paired_scores_cannot_hide_an_edited_answer_or_scripted_write(self):
        original = read("paired")
        self.assertEqual(len(grader.paired(original)), 2)
        for key in ("incomplete", "order", "fallback", "invented_guard", "extra_retry", "length", "score"):
            report = copy.deepcopy(original)
            arm = report["arms"][0]
            turn = arm["decisions"][1]
            if key == "incomplete":
                turn["attempts"][0]["fields_correct"].pop()
            elif key == "order":
                for group in report["arms"]:
                    group["decisions"][0:2] = group["decisions"][0:2][::-1]
            elif key == "fallback":
                # Preserve aggregate counts but move the scripted write to a read-only turn.
                arm["decisions"][10]["host_continuation"] = False
                arm["decisions"][7]["host_continuation"] = True
            elif key == "invented_guard":
                arm["guard_checks"][0] = "other"
            elif key == "extra_retry":
                turn["attempts"].append(turn["attempts"][0])
            elif key == "length":
                turn["prompt_chars"] += 1
                arm["first_prompt_chars"] += 1
            elif key == "score":
                arm["first_correct"] += 1
            with self.subTest(change=key), self.assertRaises(ValueError):
                grader.paired(report)


if __name__ == "__main__":
    unittest.main()
