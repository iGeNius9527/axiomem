#!/usr/bin/env python3
"""Offline checks for shared-state replay, independent MCP writers and archive latency."""

from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from math import ceil
import json
from hashlib import sha256
from pathlib import Path
import platform
import random
import sys
from tempfile import TemporaryDirectory
from threading import Barrier
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "sdks/python/src"))
from axiomem import AxiomemClient, AxiomemError, digest_content  # noqa: E402

CASES = {"workflow": "yu", "research": "next", "release": "next"}


def require(ok, label):
    if not ok:
        raise RuntimeError(f"team benchmark failed: {label}")


def elapsed(start):
    return (perf_counter_ns() - start) / 1e6


def stats(times):
    ordered = sorted(times)
    return {
        "n": len(times), "p50_ms": round(ordered[ceil(len(times) * .5) - 1], 4),
        "p95_ms": round(ordered[ceil(len(times) * .95) - 1], 4), "max_ms": round(ordered[-1], 4),
    }


def replay(folder, binary):
    counts = dict(events=0, actor_pages=0, task_decisions=0, derived_impacts=0, archive_checks=0,
                  horizon_pairs=0, separate_actors=0, multi_event_pages=0, replayed_events=0)
    for scenario, reader in CASES.items():
        client = AxiomemClient(folder / f"{scenario}.sqlite", binary)
        client.demo(scenario)
        verified = client.verify()
        with client.connect(reader) as observer:
            roster = observer.contract()["data"]["roster"]
            events = observer.history(limit=100)["data"]["events"]
            counts["events"] += len(events)
            tasks = [item["id"] for item in observer.board()["data"]["tasks"]]
            # A verified prefix marker also permits a historical catch-up
            # test on a sealed fixture without touching SQLite internals.
            empty = observer.audit("id:missing", at=0, known=0)["data"]["at_hash"]
            origin = f"0:{empty}"
            for end in range(len(events)+1):
                for known in range(end, len(events)+1):
                    counts["horizon_pairs"] += 1
                    expected = events[end-1] if end else events[0]
                    item = observer.audit("id:" + expected["id"], at=end, known=known)
                    hits = item["data"]["events"]
                    if not end:
                        require(not hits, "empty history")
                        continue
                    require(len(hits) == 1, "exact ID")
                    hit = hits[0]
                    require(hit["seq"] == end and hit["author"] == expected["actor"]
                            and hit["event_hash"] == item["data"]["at_hash"], "author, sequence and digest")
                    prefix_ids = {e["id"] for e in events[:end]}
                    require(all({edge["from"], edge["to"]} <= prefix_ids for edge in hit["links"]),
                            "future link in historical result")
                    for field in ("withdrawn_by", "voided_by", "obsolete_by"):
                        if field in hit:
                            require(hit[field] in {e["id"] for e in events[:known]}, "unknown correction")
                    counts["archive_checks"] += 1
            for width in (2, 7, 30):
                cursor, sequence = origin, []
                while True:
                    page = observer.sync(cursor, limit=width)["data"]
                    counts["multi_event_pages"] += 1
                    sequence.extend(e["id"] for e in page["events"])
                    cursor = page["cursor"]
                    if not page["has_more"]:
                        break
                require(sequence == [e["id"] for e in events], "no dropped or duplicated events")
        for actor in roster:
            counts["separate_actors"] += 1
            with client.connect(actor) as session:
                cursor, previous = origin, {}
                for end, event in enumerate(events, 1):
                    packet = session.sync(cursor, limit=1)
                    page = packet["data"]
                    cursor = page["cursor"]
                    require(packet["at"] == end == packet["known"] and page["events"][0]["id"] == event["id"],
                            "sync end does not match raw event")
                    require(page["write_expected"] == (end if end == len(events) else None), "unsafe write cursor")
                    counts["actor_pages"] += 1
                    for change in page["changes"]:
                        key = change["task"]
                        require(change["before"] == previous.get(key), "non-contiguous task diff")
                        previous[key] = change["now"]
                        if change["impact"] == "derived":
                            counts["derived_impacts"] += 1
                    for task in tasks:
                        view = session.resume(task, at=end, known=end, brief=True)["data"]
                        state = previous[task]
                        require(all(view[k] == state[k] for k in ("owner", "next_action", "state"))
                                and view.get("required_inputs", {}) == state.get("required_inputs", {})
                                and view.get("record", {}).get("id") == state["record"],
                                f"{scenario} #{end} {task} for {actor}")
                        counts["task_decisions"] += 1
                require(cursor == session.sync()["data"]["cursor"], "live checkpoint")
                require(session.sync(cursor)["data"]["changes"] == [], "empty delta")
        require(verified == client.verify(), "read-only replay changed the store")
        report = client.verify(anchor=cursor, replay=True)
        require(report["anchored_at"] == report["replayed_events"] == len(events), "semantic audit")
        counts["replayed_events"] += report["replayed_events"]
    return counts


def race(folder, binary, workers, rounds):
    actors = [f"worker{i}" for i in range(workers)]
    client = AxiomemClient(folder / "race.sqlite", binary)
    client.init("Shared work", {"lead": "lead", "reviewer": "reviewer", **{w: "worker" for w in actors}},
                delegations={w: "lead" for w in actors})
    with ExitStack() as stack:
        sessions = {a: stack.enter_context(client.connect(a)) for a in actors}
        lead = stack.enter_context(client.connect("lead"))
        reader = stack.enter_context(client.connect("reviewer"))
        lead.insert_plan("plan", 0, [{"id": w, "goal": w, "criteria": "checkpoint", "requires": []} for w in actors])
        for seq, worker in enumerate(actors, 1):
            lead.assign_task("own-" + worker, seq, worker, worker, "worker branch")
        cursor = reader.sync()["data"]["cursor"]
        rejected = retries = 0
        latencies = []
        # All writers observe the same head before the barrier is released.
        barrier = Barrier(workers, timeout=30)

        def submit(index):
            worker, turn = index
            writer = sessions[worker]
            event = f"{worker}-r{turn}"
            stale = 0
            observed = writer.sync()["head"]
            barrier.wait()
            start = perf_counter_ns()
            while True:
                try:
                    receipt = writer.insert_checkpoint(event, observed, worker, {}, "work", "next", event)
                    break
                except AxiomemError as err:
                    if "stale head" not in str(err) or stale >= workers:
                        raise
                    stale += 1
                    decision = writer.resume(worker, brief=True)
                    require(decision["data"]["next_action"] == "work", "unsafe automatic retry")
                    observed = decision["head"]
            retry = writer.insert_checkpoint(event, observed, worker, {}, "work", "next", event)
            require(retry["seq"] == receipt["seq"] and retry["duplicate"] and not receipt["duplicate"],
                    "wrong duplicate acknowledgement")
            return event, stale, elapsed(start)

        with ThreadPoolExecutor(max_workers=workers) as pool:
            for turn in range(rounds):
                rows = list(pool.map(submit, [(w, turn) for w in actors]))
                require(sum(stale == 0 for _, stale, _ in rows) == 1, "multiple winners at the same head")
                page = reader.sync(cursor)["data"]
                cursor = page["cursor"]
                require(sorted(e["id"] for e in page["events"]) == sorted(event for event, _, _ in rows),
                        "missing checkpoint or double write")
                rejected += sum(stale for _, stale, _ in rows)
                retries += len(rows)
                latencies.extend(ms for _, _, ms in rows)
        expected = 1 + workers + workers*rounds
        require(client.verify(anchor=cursor, replay=True)["event_count"] == expected, "wrong event count after races")
        seen, after = [], 0
        while after is not None:
            page = reader.audit(principal="lead", operation="checkpoint", after=after, limit=20)["data"]
            seen.extend(event["id"] for event in page["events"])
            after = page["next_after"]
        require(sorted(seen) == sorted(f"{w}-r{turn}" for w in actors for turn in range(rounds)),
                "principal history did not cover each delegated write exactly once")
        return {"worker_processes": workers, "rounds": rounds, "new_events": workers * rounds,
                "stale_rejections": rejected, "recovered_writers": (workers-1)*rounds,
                "exact_retries": retries, "principal_checkpoint_hits": len(seen), "lost_or_duplicate_events": 0,
                "write_with_contention_and_idempotent_retry": stats(latencies)}


def lineage(folder, binary):
    """One measurement, two branches, a merge, a relay and two optional adoptions."""
    graph = {"raw": [], "design": ["raw"], "cost": ["raw"], "merge": ["design", "cost"],
             "digest": ["merge"], "brief": ["digest"], "release": ["brief"], "kb": [], "other": []}
    participants = {"lead": "lead", "lee": "worker", "mei": "worker", "qa": "reviewer",
                    "east": "reviewer", "west": "reviewer", "writer": "worker", "analyst": "worker",
                    "publisher": "worker"}
    agents = {"writer": "lead", "analyst": "lee", "publisher": "mei"}
    slots = {name: {"actors": [name], "root": name + "_log"} for name in ("east", "west")}
    policy = {"raw": {"kind": "research", "signers": ["qa"], "slots": slots}}
    client = AxiomemClient(folder / "lineage.sqlite", binary)
    client.init("Calibration", participants, policy, delegations=agents,
                fact_schema={"raw": {name: {"latency_ms": "integer"} for name in slots}})
    with ExitStack() as stack:
        s = {a: stack.enter_context(client.connect(a)) for a in participants}
        lead, editor = s["lead"], s["qa"]
        lead.insert_plan("plan", 0, [{"id": t, "goal": "Publish " + t, "criteria": "verified", "requires": deps}
                                     for t, deps in graph.items()])
        owners = {task: list(agents)[i % len(agents)] for i, task in enumerate(graph)}
        for head, (task, actor) in enumerate(owners.items(), 1):
            lead.assign_task("own-" + task, head, task, actor, "responsibility")
        text = "Two stations checked the calibration"
        digest = digest_content(text)
        s["writer"].insert_artifact("measurement", 1 + len(graph), "raw", {}, "calibration", text)
        affected = [task for task in graph if task not in ("raw", "other")]
        refusals = 0
        expected = {}
        for generation, value in (("v1", 120), ("v2", 95)):
            expected[generation] = ({"measurement": [a + generation for a in slots]},
                                    {"measurement": {"latency_ms": value}})
            basis, claims = expected[generation]
            for name in slots:
                actor = s[name]
                args = (name + generation, actor.sync()["head"], "raw", "measurement", digest, name,
                        "support", "station log")
                if generation == "v1":
                    actor.insert_evidence(*args, facts=claims["measurement"])
                else:
                    actor.amend_evidence(*args, name + "v1", facts=claims["measurement"])
                    if name == "east":
                        delta = lead.sync(anchor)["data"]
                        indirect = {r["task"] for r in delta["changes"] if r["impact"] == "derived"}
                        require(indirect == set(affected) | {"other"}, "lost indirect adoption notice")
                        require(editor.resume("raw", brief=True)["data"]["state"] == "CONFLICT", "missing dispute")
                        stale = [t for t in affected if editor.record(t + "v1")["data"]["stale"]]
                        require(stale == affected, "unaffected downstream claim after correction")
                        require(editor.record("otherv1")["data"]["usable"], "unused adoption invalidated product")
            editor.insert_review("sign" + generation, editor.sync()["head"], "raw", "measurement", "approve", "agreed")

            for task in list(graph)[1:]:
                actor = s[owners[task]]
                if task == "other" and generation == "v2":
                    continue
                if task in ("kb", "other"):
                    actor.adopt_finding("take" + task + generation, actor.sync()["head"], task, "release",
                                        "release" + generation, "reuse measurement")
                packet = actor.resume(task, brief=True)
                view = packet["data"]
                inputs = {dep: ("measurement" if dep == "raw" else dep + generation) for dep in graph[task]}
                require(view.get("required_inputs", {}) == inputs, "wrong immediate dependencies")
                use = ["release" + generation] if task == "kb" else []
                if task == "kb":
                    link = next(a for a in view["adoptions"] if a["status"] == "active")
                    require(link["basis"] == basis and link["claims"] == claims, "adopted origin missing")
                if inputs:
                    require(view["required_basis"] == basis and view["required_claims"] == claims,
                            "shared origin lost or double counted")
                event = task + generation
                current = (event, packet["head"], task, inputs, "calibrated", f"latency_ms={value}")
                if task == "other":
                    actor.insert_artifact(event, packet["head"], task, {}, "unrelated", "separate finding")
                else:
                    # Pinning the correct artifact alone, fabricating a different reading, or
                    # carrying a previous set of IDs must fail even at the current live head.
                    invalid = [({}, claims), (basis, {"measurement": {"latency_ms": 999}})]
                    if generation == "v2":
                        invalid.append((expected["v1"][0], claims))
                    for wrong_basis, wrong_values in invalid:
                        try:
                            actor.insert_artifact(*current, adoptions=use, basis=wrong_basis, claims=wrong_values)
                        except AxiomemError as exc:
                            require("mismatch" in str(exc), "wrong denial")
                            refusals += 1
                        else:
                            raise RuntimeError("admitted an ungrounded report")
                    actor.insert_artifact(*current, adoptions=use, basis=basis, claims=claims)
                    record = editor.record(event)["data"]
                    require(record["basis"] == basis and record["claims"] == claims, "stored commitment changed")
                    require(any(step["fact"] == ["supportedClaim", event, "measurement", "latency_ms", str(value)]
                                for step in record["claim_proof"]), "missing transitive proof")
                editor.insert_review("ok" + event, packet["head"] + 1, task, event, "approve", "checked")
                require(actor.record(event)["data"]["usable"], "missing published record")
            if generation == "v1":
                prefix = lead.sync()
                old_head, anchor = prefix["head"], prefix["data"]["cursor"]
        final = lead.sync()
        for at, known, value, suffix, grounded in (
            (old_head, old_head, 120, "v1", True), (old_head, final["head"], 120, "v1", False),
            (final["head"], final["head"], 120, "v1", False), (final["head"], final["head"], 95, "v2", True),
        ):
            hits = lead.audit(f"fact:latency_ms={value}", at=at, known=known)["data"]["events"]
            require({r["id"] for r in hits} == {t + suffix for t in affected + list(slots)}, "wrong measurement set")
            require(all(len(r["excerpt"]["matches"]) == 1 and r["excerpt"]["matches"][0]["grounded"] == grounded
                        for r in hits), "incorrect typed archive grounding")
        report = client.verify(anchor=anchor, replay=True, record="kbv2", content="latency_ms=95")
        require(report["record"]["usable"] and report["replayed_events"] == final["head"], "final verification")
        return {"tasks": len(graph), "agent_roles": len(agents), "people": len(participants)-len(agents),
                "replayed_events": report["replayed_events"], "stale_reports": len(stale),
                "restored_reports": len(affected), "rejected_commits": refusals, "unconsumed_adoption_preserved": True,
                "typed_archive_checks": 4 * (len(affected) + len(slots))}


def history_db(path, binary, count):
    """Use only public write APIs and the same format 1 data for both binaries."""
    client = AxiomemClient(path, binary)
    client.init("Archive workload", {"lead": "lead", "worker": "worker", "reviewer": "reviewer"})
    with client.connect("lead") as lead, client.connect("worker") as writer:
        lead.insert_plan("plan", 0, [{"id": "bench", "goal": "Record", "criteria": "sample", "requires": []}])
        lead.assign_task("own", 1, "bench", "worker", "start")
        for i in range(count):
            writer.insert_checkpoint(f"cp{i}", i+2, "bench", {}, "progress", "next",
                                     "测量站记录 " + "north south " * 12 + f"样本{i:08d}")
    return client


def measure(query, requests, validate):
    times = []
    for i in requests:
        start = perf_counter_ns()
        value = query(i)
        times.append(elapsed(start))
        validate(value, i)
    return stats(times)


def latency(folder, binary, previous, count, samples, cold):
    db = folder / "history.sqlite"
    start = perf_counter_ns()
    client = history_db(db, binary, count)
    build_ms = elapsed(start)
    verified = client.verify()
    require(verified["event_count"] == count + 2, "history setup")
    rng = random.Random(373)
    requests = [rng.randrange(count) for _ in range(samples)]
    ids = {i: f"cp{i}" for i in set(requests)}
    hashes = {i: digest_content("测量站记录 " + "north south " * 12 + f"样本{i:08d}") for i in ids}

    def record(value, i):
        require(value["data"]["sha256"] == hashes[i] and value["data"]["id"] == ids[i],
                "wrong record response")

    def audit(value, i):
        events = value["data"]["events"]
        require(len(events) == 1 and events[0]["seq"] == i+3 and events[0]["record"]["sha256"] == hashes[i]
                and events[0]["status"] == ("active" if i == count-1 else "superseded"),
                "wrong archive response")

    results = {"checkpoints": count, "verified_events": verified["event_count"],
               "fixture_setup_ms": round(build_ms, 2), "seed": 373}

    def records(target):
        require(target.verify() == verified, "binaries disagree on the history being queried")
        one_shot = target.session("reviewer")
        cold_ms = measure(lambda i: one_shot.record(ids[i]), requests[:cold], record)
        with target.connect("reviewer") as session:
            record(session.record(ids[requests[0]]), requests[0])
            warm_ms = measure(lambda i: session.record(ids[i]), requests, record)
            # Compare the same unscoped API and current event ID. The older
            # compact response does not include rendered context.
            def search(i):
                return session.search(f"测量站记录 样本{count-1:08d} query{i}", budget=200)

            def validate_search(value, _):
                found = value["data"]["components"]
                require(any(row["id"] == f"cp{count-1}" for row in found), "active checkpoint missing")
                require(all(not row["id"].startswith("cp") or row["id"] == f"cp{count-1}"
                            for row in found), "superseded checkpoint")

            start = perf_counter_ns()
            validate_search(search(0), 0)
            build_index_ms = elapsed(start)
            search_ms = measure(search, requests, validate_search)
        return {"record_cli": cold_ms, "record_resident": warm_ms,
                "search_first_after_record_ms": round(build_index_ms, 4), "search_resident": search_ms}

    if previous:
        results["previous"] = records(AxiomemClient(db, previous))
    results["current"] = records(client)
    def query(i):
        return "id:" + ids[i]

    cli = client.session("reviewer")
    results["current"]["audit_cli"] = measure(lambda i: cli.audit(query(i)), requests[:cold], audit)
    start = perf_counter_ns()
    with client.connect("reviewer") as session:
        connect_ms = elapsed(start)
        start = perf_counter_ns()
        response = session.audit(query(requests[0]))
        first_ms = elapsed(start)
        audit(response, requests[0])
        results["current"].update({
            "connect_and_verify_ms": round(connect_ms, 4),
            "first_audit_and_index_ms": round(first_ms, 4),
            "audit_id_resident": measure(lambda i: session.audit(query(i)), requests, audit),
            "audit_mark_resident": measure(lambda i: session.audit(f"[#{i+3}]"), requests, audit),
            "audit_text_resident": measure(lambda i: session.audit(f"样本{i:08d}", task="bench"), requests, audit),
        })
        cursor = session.sync()["data"]["cursor"]

        def unchanged(page, _):
            require(page["data"]["cursor"] == cursor and not page["data"]["changes"], "spurious update")

        results["current"]["sync_no_changes"] = measure(lambda _: session.sync(cursor), requests, unchanged)
    start = perf_counter_ns()
    check = client.verify(anchor=cursor, replay=True, record="cp0",
                          content="测量站记录 " + "north south " * 12 + "样本00000000")
    results["current"]["verify_full_replay_and_old_file_ms"] = round(elapsed(start), 3)
    require(check["anchored_at"] == check["replayed_events"] == count + 2 and
            check["record"]["matches"] and not check["record"]["usable"], "content verification")
    require(client.verify() == verified, "latency probes changed the store")
    return results


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--binary", type=Path)
    ap.add_argument("--previous", type=Path, help="earlier local binary for the identical record lookup")
    ap.add_argument("--checkpoints", type=int, default=512)
    ap.add_argument("--samples", type=int, default=200)
    ap.add_argument("--cold", type=int, default=15)
    ap.add_argument("--workers", type=int, default=6)
    ap.add_argument("--rounds", type=int, default=8)
    ap.add_argument("--output", type=Path)
    args = ap.parse_args()
    if not (2 <= args.workers <= 30 and args.rounds > 0 and args.checkpoints >= 2
            and 0 < args.cold <= args.samples):
        ap.error("need 2..30 workers, positive rounds, at least two checkpoints, and 0 < cold <= samples")
    report = {"protocol": "axiomem-team-memory/2", "system": platform.system(), "arch": platform.machine(),
              "binary_sha256": sha256(Path(AxiomemClient(":memory:", args.binary).binary).read_bytes()).hexdigest()}
    if args.previous:
        report["previous_sha256"] = sha256(args.previous.read_bytes()).hexdigest()
    with TemporaryDirectory(prefix="axiomem-memory-") as tmp:
        folder = Path(tmp)
        report["replay"] = replay(folder, args.binary)
        print(json.dumps(report["replay"]), flush=True)
        report["lineage"] = lineage(folder, args.binary)
        print(json.dumps(report["lineage"]), flush=True)
        report["race"] = race(folder, args.binary, args.workers, args.rounds)
        print(json.dumps(report["race"]), flush=True)
        report["latency"] = latency(folder, args.binary, args.previous, args.checkpoints, args.samples, args.cold)
        print(json.dumps(report["latency"]), flush=True)
    if args.output:
        args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
