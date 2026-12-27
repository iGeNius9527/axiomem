#!/usr/bin/env python3
"""Offline, exhaustive replay of the three built-in demos through the Python SDK and CLI."""

from __future__ import annotations

import argparse
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "sdks/python/src"))

from axiomem import AxiomemClient  # noqa: E402

# These probes deliberately include words from superseded records.
CASES = [
    ("workflow", "yu", "replay sample interview session-level 60% players"),
    ("research", "next", "sampleA cohort labC corrected evidence"),
    ("release", "next", "integration 1/8 checklist unit rounding"),
]
BUDGETS = (1, 43, 80, 150, 250, 8000)
MODES = ("tfidf", "hybrid", "dense")


def check(ok: bool, where: str, detail: str) -> None:
    if not ok:
        raise AssertionError(f"{where}: {detail}")


def decision(data: dict) -> tuple:
    # The brief omits an empty required_inputs map.
    return data["state"], data["owner"], data["next_action"], data.get("required_inputs", {})


def check_evidence(data: dict, name: str, task: str, at: int, known: int, budget: int, where: str) -> None:
    text = data["rendered_context"]
    actual = (len(text) + 3) // 4
    check(actual == data["estimated_tokens"] <= budget, where, f"rendered size {actual}, budget {budget}")
    check(not data["expanded_segments"], where, "team evidence must cite individual events")
    ids = set()
    for item in data["components"] + data["expanded_entries"]:
        key, seq = item["id"], item["seq"]
        check(key not in ids, where, f"duplicate citation {key}")
        ids.add(key)
        if seq > at:
            # The sole late pointer in these demos. No future narrative is admissible.
            allowed = (name, task, key, seq) == ("research", "claim", "removeA", 21)
            check(allowed and seq <= known, where, f"future event {key} at {seq}")
            check("withdrawn from study" not in text, where, "late retirement reason")

    forbidden = set()
    if name == "workflow" and (at >= 17 or known >= 18):
        forbidden.update(("rate1", "report1", "check3", "check4"))
    if name == "research":
        if at < 17:
            check("corrected swapped" not in text, where, "future correction text")
        if known >= 17:
            forbidden.add("contrary")
        if known >= 21:
            forbidden.update(("first", "alias", "copy1", "copy2"))
    if name == "release" and at >= 22:
        forbidden.update(("v2", "u2", "i2", "edge2", "spec", "unsign", "pull", "confirm"))
    check(ids.isdisjoint(forbidden), where, f"obsolete citations {sorted(ids & forbidden)}")


def run(binary: Path, previous: Path) -> None:
    pairs = searches = empty = 0
    with TemporaryDirectory(prefix="axiomem-replay-") as tmp:
        for name, actor, question in CASES:
            db = Path(tmp) / f"{name}.sqlite"
            baseline = AxiomemClient(db, previous)
            baseline.demo(name)
            before = baseline.verify()
            current = AxiomemClient(db, binary)
            check(before["valid"] and current.verify() == before, name, "initial verification mismatch")
            reader, reference = current.session(actor), baseline.session(actor)
            board = reference.board()
            head = board["head"]
            # All tasks in these fixtures are declared by the first plan.
            tasks = [item["id"] for item in board["data"]["tasks"]]
            for at in range(head + 1):
                for known in range(at, head + 1):
                    pairs += 1
                    when = f"{name}@{at}/{known}"
                    if at == 0:
                        result = reader.search(question, at=at, known=known)["data"]
                        check(not result["rendered_context"] and not result["components"], when, "nonempty prefix")
                        empty += 1
                        continue
                    for index, task in enumerate(tasks):
                        budget = BUDGETS[(at + 2 * known + index) % len(BUDGETS)]
                        mode = MODES[(at + known + index) % len(MODES)]
                        verbose = bool((at + index) % 2)
                        where = f"{when} {task} {mode} verbose={verbose} budget={budget}"
                        packet = reader.search(
                            question, task=task, at=at, known=known, budget=budget,
                            embedder=mode, verbose_context=verbose,
                        )
                        horizons = packet["head"], packet["at"], packet["known"]
                        check(horizons == (head, at, known), where, f"wrong horizons {horizons}")
                        data = packet["data"]
                        brief = reader.resume(task, at=at, known=known, brief=True)["data"]
                        full = reference.resume(task, at=at, known=known)["data"]
                        check(data["resume"] == brief, where, "search disagrees with brief")
                        check(decision(brief) == decision(full), where, f"{decision(brief)} vs {decision(full)}")
                        check_evidence(data, name, task, at, known, budget, where)
                        searches += 1
            check(current.verify() == before == baseline.verify(), name, "event chain changed during replay")
            print(f"OK {name} ({head} events, {len(tasks)} tasks)", flush=True)
    print(f"Verified {pairs} horizon pairs, {searches} scoped searches and {empty} empty prefixes.")


if __name__ == "__main__":
    exe = "axiomem.exe" if os.name == "nt" else "axiomem"
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=os.getenv("AXIOMEM_BIN", ROOT / "target/release" / exe))
    parser.add_argument("--previous", type=Path, help="Use an earlier local CLI to create the demos and read full decisions")
    args = parser.parse_args()
    run(args.binary.resolve(), (args.previous or args.binary).resolve())
