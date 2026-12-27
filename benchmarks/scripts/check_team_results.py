#!/usr/bin/env python3
"""Check archived collaboration scores without executing clients or re-grading a model.

The archive omits raw answers. This checks counts, experimental pairing,
receipt metadata and the binding of the separate supplement to its source.
"""
import argparse
from hashlib import sha256
import json
import math
from pathlib import Path


def require(ok, section):
    if not ok:
        raise ValueError(f"invalid team benchmark archive: {section}")


# Independent expectations for the published trials. Do not infer the
# required reads, voting roles or write schedule from their own scores.
DECISIONS = [
    ("assay_vote", "reader", 7), ("draft", "alpha", 8), ("outgoing", "alpha", 9),
    ("incoming", "beta", 10), ("first_report", "beta", 11), ("delegated_review", "echo", 12),
    ("report_vote", "lin", 12), ("change_alert", "beta", 14), ("past_check", "beta", 14),
    ("assay_recheck", "reader", 14), ("recover", "beta", 15), ("final_vote", "lin", 16),
]
GUARDS = {"wrong_digest", "copy_does_not_count", "provider_cannot_sign", "actor_override",
          "double_vote_by_alias", "missing_basis", "copy_as_primary", "frozen_writer", "wrong_recipient",
          "stale_head", "old_owner_after_transfer", "event_collision", "same_principal",
          "unapproved_new_basis", "current_head_obsolete_basis"}
CHECKS = {"exact_retry", "then_vs_revised", "active_context_excludes_old_count", "final_chain", "final_report"}
FIELDS = {"action", "ref", "basis", "reading"}


def unique(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), "duplicate JSON field")
    return obj


def decision(row):
    attempts = row["attempts"]
    require(1 <= len(attempts) <= 2, "retry limit")
    require(type(row["prompt_chars"]) is int and row["prompt_chars"] > 0, "prompt length")
    for index, attempt in enumerate(attempts):
        status = attempt["result"]
        require(status in ("correct", "unavailable", "invalid_json", "wrong_read", "host_intent",
                           "host_evidence", "engine_rejected"), "attempt status")
        require(math.isfinite(attempt["ms"]) and attempt["ms"] >= 0, "attempt duration")
        fields = attempt.get("fields_correct", [])
        require(len(fields) == len(set(fields)) and set(fields) <= FIELDS, "unknown or repeated field")
        require((set(fields) == FIELDS) == (status == "correct"), "field score")
        if status in ("unavailable", "invalid_json"):
            require(not fields, "unanswered fields")
        if "input_chars" in attempt:
            require(attempt["input_chars"] == row["prompt_chars"] if not index else
                    attempt["input_chars"] > row["prompt_chars"], "attempt length")
        if index + 1 < len(attempts):
            require(status not in ("correct", "unavailable"), "retry after terminal status")
    if attempts[-1]["result"] not in ("correct", "unavailable"):
        require(len(attempts) == 2, "missing retry")
    writing = row["name"] not in ("delegated_review", "change_alert", "past_check")
    passed = attempts[-1]["result"] == "correct"
    require(row["executed"] is (writing and passed), "write attribution")
    require(row["host_continuation"] is (writing and not passed), "fallback attribution")


def paired(report):
    name = report["protocol"]
    require(name in ("axiomem-collaboration/1", "axiomem-collaboration/2"), "pair protocol")
    clients = report["clients"]
    require((report["mode"] == "live_cli" and len(clients) == 2 and set(clients) == {"opencode", "codex"})
            or (report["mode"] == "deterministic_fixture" and not clients), "client attribution")
    require(report["harness_self_test"] == {"injected_errors": 5, "recovered": 4, "scripted_continuation": 1},
            "failure accounting")
    require(len(report["arms"]) == 2 and {a["arm"] for a in report["arms"]} == {"team", "history"}, name)
    schedules, sizes, missing = [], {}, {}
    for arm in report["arms"]:
        key = arm["arm"]
        rows = arm["decisions"]
        require(len(rows) == len({r["name"] for r in rows}) == arm["turns"] == 12, key)
        require(len(arm["guard_checks"]) == len(GUARDS) and set(arm["guard_checks"]) == GUARDS, "guard cases")
        expected = CHECKS if name.endswith("/1") else CHECKS | {"semantic_replay", "anchored_record"}
        require(len(arm["state_checks"]) == len(expected) and set(arm["state_checks"]) == expected, "state checks")
        require(arm["events"] == 17 + report.get("extra_copies", 0) and arm["final_state"] == "DONE", key)
        schedules.append([(r["name"], r["head"], r["actor"], r["client"]) for r in rows])
        for r, (turn, actor, head) in zip(rows, DECISIONS):
            client = clients[int(actor in ("reader", "beta"))] if clients else "fixture"
            adjusted = head + (report.get("extra_copies", 0) if head >= 14 else 0)
            require((r["name"], r["actor"], r["head"], r["client"]) == (turn, actor, adjusted, client),
                    "decision schedule")
            decision(r)
            if r["attempts"][-1]["result"] == "unavailable":
                missing[(key, r["name"])] = r
        attempts = [r["attempts"][0] for r in rows]
        sizes[key] = sum(r["prompt_chars"] for r in rows)
        counts = {
            "first_prompt_chars": sizes[key],
            "first_correct": sum(a["result"] == "correct" for a in attempts),
            "first_action_correct": sum("action" in a.get("fields_correct", []) for a in attempts),
            "after_retry_correct": sum(r["attempts"][-1]["result"] == "correct" for r in rows),
            "unavailable": sum(a["result"] == "unavailable" for r in rows for a in r["attempts"]),
            "participant_writes": sum(r["executed"] for r in rows),
            "host_continuations": sum(r["host_continuation"] for r in rows),
        }
        require(all(arm[k] == value for k, value in counts.items()), key + " counts")
        require(counts["participant_writes"] + counts["host_continuations"] == 9, "write attribution")
        print(name, key, json.dumps(counts, sort_keys=True))
    require(schedules[0] == schedules[1], "unpaired roles or history prefixes")
    print("First-prompt character reduction: {:.1%}".format(1 - sizes["team"] / sizes["history"]))
    return missing


def direct(report):
    protocol = report["protocol"]
    require(protocol in {f"axiomem-direct-mcp/{v}" for v in range(1, 5)}, "direct protocol")
    version = int(protocol[-1])
    rows = report["steps"]
    schedule = [("diagnose", "beta", 11, None), ("sign", "reader", 12, "review"),
                ("correct", "beta", 13, "submit"), ("approve", "reader", 14, "review")]
    require(1 <= len(rows) <= len(schedule), "direct step count")
    require(report["mode"] == "live_cli" and all(r["passed"] for r in rows[:-1]), "silent continuation")
    roles = {}
    required = {"diagnose": {"audit"}, "sign": {"record"}, "correct": {"record", "audit", "search"},
                "approve": {"record"}}
    if version >= 2:
        initial, final = report["values"]
        require(len({initial, final, 99}) == 3 and all(type(n) is int and 0 <= n <= 100
                for n in report["values"]), "direct measurements")
    for row, (name, actor, head, op) in zip(rows, schedule):
        require(type(row["passed"]) is bool and math.isfinite(row["seconds"]) and row["seconds"] >= 0,
                "direct result")
        require(row["client"] in ("opencode", "codex") and roles.setdefault(actor, row["client"]) == row["client"]
                and len(set(roles.values())) == len(roles), "direct participant assignment")
        require((row["step"], row["actor"], row["head_before"]) == (name, actor, head), "direct order")
        calls = row["calls"]
        writes = [c for c in calls if c["tool"] != "axiomem_query" and c["ok"]]
        if not op:
            require(not writes and row["head_after"] == head, "read-only modified state")
        if row["passed"]:
            require(not row["client_error"] and 1 <= len(calls) <= 10
                    and calls[0].get("kind") == "sync" and calls[0]["ok"] is True, "direct read order")
            require(row["head_after"] == head + bool(op) and len(writes) == bool(op), "direct write count")
            if version >= 4:
                require(all(calls[0].get(k) == head for k in ("head", "at", "known")), "initial snapshot")
            seen = set()
            attempted = False
            for call in calls:
                require(type(call["ok"]) is bool and type(call["elapsed_us"]) is int and call["elapsed_us"] >= 0,
                        "call receipt")
                if call["tool"] == "axiomem_query":
                    if not attempted and call["ok"]:
                        if version >= 4 and any(call[k] != head for k in ("head", "at", "known")):
                            continue
                        seen.add(call["kind"])
                else:
                    require(op and call["tool"] == "axiomem_insert" and call.get("operation") == op,
                            "unauthorized tool")
                    attempted = True
            require(required[name] | {"sync"} <= seen, "missing current reads before write")
            if op:
                require(writes[0]["seq"] == head + 1, "write receipt")
                if version >= 4:
                    require(writes[0]["head"] == head + 1 and writes[0]["duplicate"] is False, "fresh receipt")
            if version >= 3:
                require(row["checks"]["tool_sequence"] is True, "sequence verdict")
                if not op:
                    diagnosis = row["checks"]
                    require(diagnosis["exact_fields"] and diagnosis["unchanged"] and
                            sorted(diagnosis["fields_correct"]) == ["blocker", "field", "replaced", "state"],
                            "incorrect diagnosis")
    complete = len(rows) == 4 and rows[-1]["passed"]
    require(report["complete"] is complete, "wrong completion flag")
    if complete:
        require(report["verified_events"] == 15 and not report["old_usable"] and report["new_usable"], "replay")
        if version >= 3:
            require(report["typed_archive_checks"] == 7, "typed provenance")
    calls = [c for r in rows for c in r["calls"]]
    print(report["protocol"], report.get("values", [51, 49]), "complete", complete,
          "successful calls", sum(c["ok"] for c in calls), "/", len(calls),
          "seconds", round(sum(r["seconds"] for r in rows), 3))
    return int(complete)


def check_current(current, reference):
    """Run the release binary against every archived case count without comparing timings."""
    for field in ("schema_version", "suite", "datasets_total", "datasets_verified", "safety_gates"):
        require(current[field] == reference[field], "current " + field)
    metrics = {m["id"]: m for m in current["metrics"]}
    require(len(metrics) == len(current["metrics"]), "duplicate current metric")
    for prior in reference["metrics"]:
        name = prior["id"]
        require(name in metrics, "missing current metric " + name)
        now = metrics[name]
        require(now["track"] == prior["track"] and now["dataset"] == prior["dataset"], "moved case " + name)
        require(type(now["total"]) is int and type(now["passed"]) is int and now["total"] >= prior["total"]
                and now["passed"] == now["total"] and now["score"] == 1, "reduced coverage or score " + name)
    print("Verified current release against", len(reference["metrics"]), "archived metrics")


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--results", type=Path, default=Path(__file__).resolve().parents[1] / "results/team_memory")
    ap.add_argument("--current", type=Path, help="Fresh JSON from axiomem bench --output")
    args = ap.parse_args()

    def load(name):
        return json.loads((args.results / (name + ".json")).read_text(encoding="utf-8"), object_pairs_hook=unique)

    pilot, live, fixture, extra = (load(n) for n in ("pilot", "paired", "fixture", "supplement"))
    require(pilot["mode"] == live["mode"] == "live_cli" and fixture["mode"] == "deterministic_fixture",
            "live results mixed with fixture")
    require(not paired(pilot), "unexpected pilot omission")
    missing = paired(live)
    require(not paired(fixture), "incomplete offline fixture")
    def prompt(r):
        return r["name"], r["actor"], r["head"], r["prompt_chars"]

    for a, b in zip(live["arms"], fixture["arms"]):
        require(a["arm"] == b["arm"] and list(map(prompt, a["decisions"])) == list(map(prompt, b["decisions"])),
                "different scheduled decisions or prompt lengths in offline fixture")
    require(extra["source_sha256"] == sha256((args.results / "paired.json").read_bytes()).hexdigest(),
            "supplement belongs to a different run")
    for row in extra["decisions"]:
        decision(row)
        original = missing.pop((row["arm"], row["name"]), None)
        require(original and all(row[k] == original[k] for k in ("actor", "client", "head", "prompt_chars")),
                "supplement does not match a missing turn")
        require(row["attempts"][-1]["result"] == "correct" and not row["host_continuation"], "supplement failed")
    require(not missing, "missing supplement")
    versions = (1, 1, 2, 3, 3, 4)
    trials = [load("mcp-%02d" % i) for i in range(1, len(versions) + 1)]
    require(all(r["protocol"] == f"axiomem-direct-mcp/{v}" for r, v in zip(trials, versions)),
            "changed trial protocol")
    completed = sum(direct(r) for r in trials)
    print("Completed direct trials", completed, "/", len(trials), "across protocol revisions")
    team, pressure, suite = (load(n) for n in ("team", "pressure", "suite"))
    require(team["binary_sha256"] == pressure["binary_sha256"] == fixture["binary_sha256"]
            == trials[-2]["binary_sha256"] == trials[-1]["binary_sha256"], "different current builds")
    require(suite["datasets_total"] == suite["datasets_verified"] == 18, "suite datasets")
    require(set(suite["safety_gates"]) == {
        "ambiguous_statements_admitted", "dataset_sha256_mismatches", "false_accepts",
        "future_horizon_leaks", "ghost_edges_after_retraction", "unauthorized_or_stale_writes_accepted",
    } and all(v == 0 for v in suite["safety_gates"].values()), "safety gates")
    require(len(suite["metrics"]) == len({m["id"] for m in suite["metrics"]}) == 43
            and all(m["passed"] == m["total"] > 0 and m["score"] == 1 for m in suite["metrics"]), "suite")
    if args.current is not None:
        check_current(json.loads(args.current.read_text(encoding="utf-8"), object_pairs_hook=unique), suite)
    require([level["extra_copies"] for level in pressure["levels"]] == [0, 8, 32, 128, 512], "copy depths")
    require(set(pressure["totals"]) == {"tfidf", "dense", "hybrid", "history_recent", "history_overlap",
                                         "history_primary"}, "pressure methods")
    for method, totals in pressure["totals"].items():
        for metric, total in totals.items():
            require(total == sum(p["results"][method][metric] for p in pressure["levels"]), "pressure " + method)
        if method in ("tfidf", "dense", "hybrid"):
            require(totals["cases"] == totals["primary_with_value"] == 90 and not any(
                totals[k] for k in ("obsolete_text", "misleading_copy_text", "over_budget")), method)
    race, lineage = team["race"], team["lineage"]
    require(race["worker_processes"] * race["rounds"] == race["new_events"] == race["exact_retries"]
            == race["principal_checkpoint_hits"] and not race["lost_or_duplicate_events"], "worker accounting")
    require(lineage["stale_reports"] == lineage["restored_reports"] == 7
            and lineage["unconsumed_adoption_preserved"], "lineage")
    inbox = load("inbox")
    subscriptions = (inbox["people"] + inbox["agent_accounts"]) * inbox["consumers_per_actor"]
    require(inbox["protocol"] == "axiomem-inbox/1" and inbox["binary_sha256"] == team["binary_sha256"]
            and inbox["mode"] == "offline_processes" and inbox["team_store_unchanged"] is True, "inbox source")
    require(inbox["events"] == lineage["replayed_events"] and inbox["correction_seq"] == 33
            and inbox["people"] == lineage["people"] and inbox["agent_accounts"] == lineage["agent_roles"]
            and inbox["stale_reports_per_subscription"] == lineage["stale_reports"], "inbox scenario")
    require(subscriptions == inbox["replayed_pages"] == inbox["idempotent_ack_retries"] == 18
            and inbox["confirmed_deliveries"] == subscriptions * inbox["events"]
            and inbox["derived_notices"] == subscriptions * 8
            and inbox["missing_or_duplicate_confirmations"] == 0, "inbox delivery")
    print("OK: paired schedules, supplement, direct receipts, suite, pressure, contention, lineage and inbox")


if __name__ == "__main__":
    main()
