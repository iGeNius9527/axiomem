#!/usr/bin/env python3
"""Offline evidence-availability test. No model score, external services or private logs."""

from __future__ import annotations

import argparse
from contextlib import ExitStack
from hashlib import sha256
import json
from pathlib import Path
import re
from tempfile import TemporaryDirectory

from agent_collaboration import AxiomemClient, Episode, TURNS, add_copy, check, compact


# Each oracle requires the *primary's* own line and observation together.
# Merely repeating the number in a later report or vote does not count.
ITEMS = [
    ("West sample count", "p46", "91/100"),
    ("West count verification", "p46", "91/100"),
    ("West lab sample verification", "p46", "91/100"),
    ("West duplicates", "p46", "91/100"),
    ("East count verification", "p35", "96/100"),
    ("East samples", "p35", "96/100"),
]
BUDGETS = (160, 300, 450)
MODES = ("tfidf", "dense", "hybrid")
BASELINES = ("history_recent", "history_overlap", "history_primary")


def all_events(session, head):
    events = []
    while len(events) < head:
        page = session.history(after=len(events), limit=100)
        check(page["head"] == head and page["data"]["events"], "incomplete history")
        events.extend(page["data"]["events"])
    check([e["seq"] for e in events] == list(range(1, head + 1)), "history pagination")
    return events


def history_lines(events, method, query):
    # Stronger control for this particular fixture: the host knows to look
    # only for primary observations and explicitly drops replaced ones. The
    # fixture contains no retirements or revocations.
    if method == "history_primary":
        replaced = {e["data"].get("replaces") for e in events if e["op"] == "attest"}
        events = [e for e in events if e["op"] == "attest" and e["id"] not in replaced]
    rows = [f"[#{e['seq']}] {e['id']}: {e['actor']} {e['op']} " + compact(e["data"])
            for e in reversed(events)]
    if method != "history_recent":
        terms = set(query.lower().split())
        rows.sort(key=lambda line: -len(terms.intersection(re.findall(r"[a-z0-9]+", line.lower()))))
    return rows


def fit(lines, budget):
    out = []
    remaining = budget * 4
    for line in lines:
        cost = len(line) + int(bool(out))
        if cost <= remaining:
            out.append(line)
            remaining -= cost
    return "\n".join(out)


def verify_archive(session, n):
    # Also test the complete history of the now invisible 94 and the misleading copies.
    old = session.audit("id:p72")["data"]["events"][0]
    check(old["status"] == "voided" and old["voided_by"] == "p46" and not old["usable_as_support"]
          and old["excerpt"]["text"] == "West 94/100", "old primary not retrievable")
    report = session.audit("id:b21")["data"]["events"][0]
    check(report["record"]["lost_witnesses"] == ["p72"]
          and not report["record"]["usable"], "unusable report lost its reason")
    copies = []
    after = 0
    while after is not None:
        page = session.audit(task="assay", operation="cite", after=after, limit=13)["data"]
        copies.extend(page["events"])
        after = page["next_after"]
    check(len(copies) == n + 1 and len({e["id"] for e in copies}) == n + 1
          and all(e["original"] == "p35" and e["root"] == "east_lab" and not e["usable_as_support"] for e in copies),
          "lost citations or invented a new source")
    if n:
        last_direct = f"copy{n-1:03d}"
        linked = session.audit(f"related:{last_direct}", operation="attest")["data"]["events"]
        check(len(linked) == 1 and linked[0]["id"] == "p35"
              and {"from": last_direct, "relation": "cites", "to": "p35"} in linked[0]["links"]
              and len(linked[0]["links"]) <= 16, "archive hid the requested edge in a busy primary")
        for target in (f"id:copy{n:03d}", f"[#{17+n}]"):
            data = session.search(target, task="brief", budget=160)["data"]
            text = data["rendered_context"]
            check(len(data["components"]) == 1 and "original=p35" in text and "99/100" in text,
                  "exact access to retellings")
    check(not session.search("id:p72", task="brief")["data"]["rendered_context"], "stale literal lookup")
    for mode in MODES:
        found = session.search("review verdict approve", task="brief", budget=160, embedder=mode)["data"]
        check(found["components"][0]["id"] in ("v39", "v50"), "vote query changed to a measurement")
    return len(copies)


def evaluate(session, n):
    events = all_events(session, 17 + n)
    metrics = {}
    for method in BASELINES + MODES:
        row = dict(cases=0, primary_with_value=0, obsolete_text=0, misleading_copy_text=0, over_budget=0)
        for query, primary, reading in ITEMS:
            lines = history_lines(events, method, query) if method in BASELINES else None
            for budget in BUDGETS:
                if lines is None:
                    data = session.search(query, task="brief", budget=budget, embedder=method)["data"]
                    context = data["rendered_context"]
                    check(data["resume"]["state"] == "DONE"
                          and data["resume"]["required_basis"] == {"a82": ["p35", "p46"]},
                          "retelling changed authorization or primary set")
                    check(data["query"] == query, "query altered")
                else:
                    context = fit(lines, budget)
                found = any(f"] {primary}: " in line and reading in line for line in context.splitlines())
                row["cases"] += 1
                row["primary_with_value"] += int(found)
                row["obsolete_text"] += int("94/100" in context)
                row["misleading_copy_text"] += int("99/100" in context or "West 99." in context)
                row["over_budget"] += int(len(context) > 4 * budget)
                if method in MODES:
                    check(found, f"{method} missed {primary}, {n} copies, {query}, budget {budget}")
        if method in MODES:
            check(row["obsolete_text"] == row["misleading_copy_text"] == 0, "unsafe context")
        check(row["over_budget"] == 0, "budget violation")
        metrics[method] = row
    return {"extra_copies": n, "events": len(events), "verified_copy_rows": verify_archive(session, n),
            "results": metrics}


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--binary", type=Path)
    ap.add_argument("--output", type=Path)
    ap.add_argument("--smoke", action="store_true", help="stop at 32 extra copies")
    args = ap.parse_args()
    levels = (0, 8, 32) if args.smoke else (0, 8, 32, 128, 512)
    rows = []
    with TemporaryDirectory(prefix="axiomem-pressure-") as folder, ExitStack() as stack:
        client = AxiomemClient(Path(folder) / "copies.sqlite", args.binary)
        case = Episode(client, stack, "team")
        case.prepare()
        for turn in TURNS:
            case.decide(turn, None, None)
        case.finish()
        session = case.sessions["beta"]
        for n in range(levels[-1] + 1):
            if n:
                # A direct citation and a growing chain carry the same misleading number.
                source = "p35" if n % 2 else ("c51" if n == 2 else f"copy{n-2:03d}")
                add_copy(session, n, 16 + n, source)
            if n in levels:
                rows.append(evaluate(session, n))
        check(client.verify()["event_count"] == 17 + levels[-1], "wrong final head")
    totals = {method: {key: sum(r["results"][method][key] for r in rows) for key in rows[0]["results"][method]}
              for method in BASELINES + MODES}
    output = {"protocol": "axiomem-evidence-pressure/1", "budgets": BUDGETS, "queries": ITEMS,
              "binary_sha256": sha256(Path(client.binary).read_bytes()).hexdigest(),
              "levels": rows, "totals": totals}
    print(json.dumps(totals))
    if args.output:
        args.output.write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
