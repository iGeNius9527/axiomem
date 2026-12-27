#!/usr/bin/env python3
"""Check archived collaboration scores without executing clients or re-grading a model.

The archive omits raw answers. This checks counts, experimental pairing,
receipt metadata and the binding of the separate supplement to its source.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path


def require(ok, section):
    if not ok:
        raise ValueError(f"invalid team benchmark archive: {section}")


def paired(report):
    name = report["protocol"]
    require(len(report["arms"]) == 2 and {a["arm"] for a in report["arms"]} == {"team", "history"}, name)
    schedules, sizes, missing = [], {}, {}
    for arm in report["arms"]:
        key = arm["arm"]
        rows = arm["decisions"]
        require(len(rows) == len({r["name"] for r in rows}) == arm["turns"] == 12, key)
        require(len(arm["guard_checks"]) == len(set(arm["guard_checks"])) == 15, key)
        require(len(set(arm["state_checks"])) == (5 if name.endswith("/1") else 7), key)
        require(arm["events"] == 17 + report.get("extra_copies", 0) and arm["final_state"] == "DONE", key)
        schedules.append([(r["name"], r["head"], r["actor"], r["client"]) for r in rows])
        for r in rows:
            require(1 <= len(r["attempts"]) <= 2, "retry limit")
            last = r["attempts"][-1]
            require(not r["executed"] or last["result"] == "correct", "executed incorrect answer")
            require(not r["host_continuation"] or last["result"] != "correct", "unearned fallback")
            if last["result"] == "unavailable":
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
    rows = report["steps"]
    schedule = [("diagnose", "beta", 11, None), ("sign", "reader", 12, "review"),
                ("correct", "beta", 13, "submit"), ("approve", "reader", 14, "review")]
    require(1 <= len(rows) <= len(schedule), "direct step count")
    require(report["mode"] == "live_cli" and all(r["passed"] for r in rows[:-1]), "silent continuation")
    for row, (name, actor, head, op) in zip(rows, schedule):
        require((row["step"], row["actor"], row["head_before"]) == (name, actor, head), "direct order")
        calls = row["calls"]
        writes = [c for c in calls if c["tool"] != "axiomem_query" and c["ok"]]
        if not op:
            require(not writes and row["head_after"] == head, "read-only modified state")
        if row["passed"]:
            require(calls and calls[0].get("kind") == "sync" and len(calls) <= 10, "direct read order")
            require(row["head_after"] == head + bool(op) and len(writes) == bool(op), "direct write count")
            if op:
                require(writes[0]["operation"] == op and writes[0]["seq"] == head + 1, "write receipt")
    complete = len(rows) == 4 and rows[-1]["passed"]
    require(report["complete"] == complete, "wrong completion flag")
    if complete:
        require(report["verified_events"] == 15 and not report["old_usable"] and report["new_usable"], "replay")
        if report["protocol"].endswith("/3"):
            require(report["typed_archive_checks"] == 7, "typed provenance")
            check = rows[0]["checks"]
            require(check["exact_fields"] and check["unchanged"] and len(check["fields_correct"]) == 4,
                    "incorrect diagnosis")
    calls = [c for r in rows for c in r["calls"]]
    print(report["protocol"], report.get("values", [51, 49]), "complete", complete,
          "successful calls", sum(c["ok"] for c in calls), "/", len(calls),
          "seconds", round(sum(r["seconds"] for r in rows), 3))
    return int(complete)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--results", type=Path, default=Path(__file__).resolve().parents[1] / "results/team_memory")
    args = ap.parse_args()

    def load(name):
        return json.loads((args.results / (name + ".json")).read_text(encoding="utf-8"))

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
        original = missing.pop((row["arm"], row["name"]), None)
        require(original and all(row[k] == original[k] for k in ("actor", "client", "head", "prompt_chars")),
                "supplement does not match a missing turn")
        require(row["attempts"][-1]["result"] == "correct" and not row["host_continuation"], "supplement failed")
    require(not missing, "missing supplement")
    completed = sum(direct(load("mcp-%02d" % i)) for i in range(1, 6))
    print("Completed direct trials", completed, "/ 5 across protocol revisions")
    team, pressure, suite = (load(n) for n in ("team", "pressure", "suite"))
    require(team["binary_sha256"] == pressure["binary_sha256"] == fixture["binary_sha256"]
            == load("mcp-05")["binary_sha256"], "different current builds")
    require(not any(suite["safety_gates"].values()) and len(suite["safety_gates"]) == 6, "safety gates")
    require(len(suite["metrics"]) == 43 and all(m["passed"] == m["total"] and m["score"] == 1
                                              for m in suite["metrics"]), "suite")
    require([level["extra_copies"] for level in pressure["levels"]] == [0, 8, 32, 128, 512], "copy depths")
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
    print("OK: paired schedules, supplement, direct receipts, suite, pressure, contention and lineage")


if __name__ == "__main__":
    main()
