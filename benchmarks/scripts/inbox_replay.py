#!/usr/bin/env python3
"""Replay an unacknowledged correction across independent human and agent subscriptions."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from team_memory_bench import AxiomemClient, ROOT, lineage, require
from axiomem.inbox import Inbox


ACTORS = ("lead", "lee", "mei", "qa", "east", "west", "writer", "analyst", "publisher")
CONSUMERS = ("review", "timeline")


def run(folder, binary, workers):
    # Use all 50 real engine events from the branch, merge and adoption test.
    scenario = lineage(folder, binary)
    client = AxiomemClient(folder / "lineage.sqlite", binary)
    state = folder / "delivery.sqlite"
    before = client.verify()
    history = client.session("lead").history(limit=100)["data"]["events"]
    ids = [e["id"] for e in history]
    prefix = ids.index("eastv2")
    size = len(ids)
    require(size == scenario["replayed_events"] and 0 < prefix < size - 1, "fixture shape")
    consumers = [(actor, name) for actor in ACTORS for name in CONSUMERS]
    env = dict(os.environ, AXIOMEM_BIN=str(Path(client.binary).resolve()), PYTHONPATH=str(ROOT / "sdks/python/src"))

    def bootstrap(pair):
        actor, name = pair
        with client.connect(actor, read_only=True) as session:
            box = Inbox(session, state, name)
            first = box.poll(limit=prefix)["data"]
            require(first["write_expected"] is None and first["has_more"], "read-only page")
            require([e["id"] for e in first["events"]] == ids[:prefix], "initial prefix")
            require(box.ack(first["cursor"]), "first confirmation")
            return first["cursor"]

    def interrupt(pair):
        actor, name = pair
        # The process exits with a durable pending range. No acknowledgement is sent.
        result = subprocess.run(
            [sys.executable, "-B", "-m", "axiomem.inbox", str(client.db_path), actor, "--consumer", name,
             "--state", str(state), "--limit", "1"], check=True, timeout=30, capture_output=True, env=env,
        )
        page = json.loads(result.stdout)["data"]
        require(page["from"] == prefix and [e["id"] for e in page["events"]] == ["eastv2"], "missing change")
        impact = {c["task"]: c["now"] for c in page["changes"] if c["impact"] == "derived"}
        require(set(impact) == {"design", "cost", "merge", "digest", "brief", "release", "kb", "other"},
                "incomplete indirect changes")
        require(impact["other"]["usable"] and sum(not v["usable"] for v in impact.values()) == 7,
                "wrong effect on adopted facts")
        return page

    def resume(job):
        index, (actor, name), interrupted = job
        with client.connect(actor, read_only=True) as session:
            box = Inbox(session, state, name)
            replayed = box.poll(limit=100)["data"]
            require(replayed == interrupted, "pending range changed after process restart")
            require(box.ack(replayed["cursor"]) and not box.ack(replayed["cursor"]), "ack retry")
            seen = [e["id"] for e in replayed["events"]]
            for _ in range(size):
                page = box.poll(limit=2 + index % 7)["data"]
                require(page["from"] == prefix + len(seen), "gap in confirmed cursor")
                seen.extend(e["id"] for e in page["events"])
                require(box.ack(page["cursor"]), "failed confirmation")
                if not page["has_more"]:
                    break
            require(seen == ids[prefix:], "missing or duplicated confirmed events")
            empty = box.poll()["data"]
            require(not empty["events"] and empty["cursor"] == f'{size}:{before["head_hash"]}', "wrong final cursor")
            return prefix + len(seen)

    with ThreadPoolExecutor(max_workers=workers) as pool:
        require(len(set(pool.map(bootstrap, consumers))) == 1, "initial cursors diverged")
        pending = list(pool.map(interrupt, consumers))
        confirmed = list(pool.map(resume, ((i, pair, p) for i, (pair, p) in enumerate(zip(consumers, pending)))))
    require(client.verify() == before, "reading the inbox modified team memory")
    return {
        "protocol": "axiomem-inbox/1", "binary_sha256": sha256(Path(client.binary).read_bytes()).hexdigest(),
        "mode": "offline_processes", "workers": workers, "people": scenario["people"],
        "agent_accounts": scenario["agent_roles"], "consumers_per_actor": len(CONSUMERS),
        "events": size, "correction_seq": prefix + 1, "confirmed_deliveries": sum(confirmed),
        "replayed_pages": len(pending), "idempotent_ack_retries": len(confirmed),
        "derived_notices": sum(c["impact"] == "derived" for p in pending for c in p["changes"]),
        "stale_reports_per_subscription": scenario["stale_reports"],
        "missing_or_duplicate_confirmations": 0, "team_store_unchanged": True,
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--binary", type=Path)
    ap.add_argument("--workers", type=int, default=6)
    ap.add_argument("--output", type=Path)
    args = ap.parse_args()
    if not 1 <= args.workers <= len(ACTORS)*len(CONSUMERS):
        ap.error("choose 1 to 18 workers")
    with TemporaryDirectory(prefix="axiomem-delivery-") as directory:
        report = run(Path(directory), args.binary, args.workers)
    print(json.dumps(report))
    if args.output:
        with args.output.open("x", encoding="utf-8") as output:
            json.dump(report, output, indent=2)
            output.write("\n")


if __name__ == "__main__":
    main()
