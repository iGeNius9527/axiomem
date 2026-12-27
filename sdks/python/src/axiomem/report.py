"""Export a read-only, offline team history. All decisions come from the engine."""

from __future__ import annotations

import argparse
import base64
import hashlib
from importlib.resources import files
import json
import os
from pathlib import Path
from typing import Any, Dict, Iterator, Optional

from .client import AgentSession, AxiomemClient, AxiomemError


Row = Dict[str, Any]


def _scalar(value: Any) -> str:
    # JSON literal strings preserve i64 precision in a browser and distinguish 1 from "1".
    return json.dumps(value, ensure_ascii=False, allow_nan=False)


def _view(session: AgentSession, at: int, known: int) -> Row:
    horizon = {"at": at, "known": known}
    board = session.query("board", **horizon)["data"]
    hashes: Dict[str, str] = {}

    def audit(**options: str) -> Iterator[Row]:
        after = 0
        while True:
            result = session.audit(**options, **horizon, after=after, limit=100)
            page = result["data"]
            if (not page["integrity_verified"] or result["at"] != at or result["known"] != known
                    or any(hashes.setdefault(key, page[key]) != page[key] for key in ("at_hash", "known_hash"))):
                raise AxiomemError("inconsistent audit snapshot")
            yield from page["events"]
            cursor = page["next_after"]
            if cursor is None:
                break
            if not after < cursor <= at:
                raise AxiomemError("invalid audit cursor")
            after = cursor

    history = []
    while len(history) < at:
        page = session.query("history", **horizon, after=len(history), limit=100)["data"]["events"]
        if not page or len(history) + len(page) > at:
            raise AxiomemError("incomplete event history")
        history.extend(page)

    # Fetch per operation rather than spawning one process per event. Audit
    # excerpts may contain content, so export only explicitly selected fields.
    operations = {e["op"] for e in history} or {"plan"}
    rows = {e["seq"]: e for op in sorted(operations) for e in audit(operation=op)}
    if len(rows) != at:
        raise AxiomemError("audit does not cover the requested history")
    events = []
    fields = set()
    for seq, raw in enumerate(history, 1):
        item = rows.get(seq)
        if not item or (item["id"], item["operation"], item["author"], seq) != (
                raw["id"], raw["op"], raw["actor"], raw["seq"]):
            raise AxiomemError("event and audit history disagree")
        event = {k: item[k] for k in (
            "seq", "id", "time", "author", "identity", "role", "operation", "category", "status",
            "event_hash", "tasks", "links", "links_omitted", "record", "result", "slot", "root",
            "verdict", "to", "original", "usable_as_support", "voided_by", "withdrawn_by", "obsolete_by",
        ) if k in item}
        data = raw["data"]
        for key in ("summary", "progress", "reason", "note", "purpose", "evidence"):
            if data.get(key):
                text = data[key]
                event["summary"] = text[:280] + ("…" if len(text) > 280 else "")
                break
        event["replaces"] = data.get("replaces")
        event["basis"] = data.get("basis", {})
        claims = data.get("claims", {})
        if data.get("facts"):
            claims = {data["artifact"]: data["facts"]}
        event["values"] = [
            {"source": source, "field": field, "json": _scalar(value), "grounded": None}
            for source, measurements in claims.items() for field, value in measurements.items()
        ]
        fields.update(x["field"] for x in event["values"])
        events.append(event)

    # A stale submission can repeat a correct value. Only the ontology knows
    # whether that specific claim is grounded. Leave truncated matches unknown.
    for field in sorted(fields):
        for hit in audit(target="fact:" + field):
            matches = {v["source"]: v for v in hit["excerpt"]["matches"]}
            for value in events[hit["seq"] - 1]["values"]:
                match = matches.get(value["source"])
                if value["field"] == field and match and _scalar(match["value"]) == value["json"]:
                    value["grounded"] = match["grounded"]
    return {**horizon, **hashes, "tasks": board["tasks"], "events": events}


def collect_report(client: AxiomemClient, actor: str, *, at: Optional[int] = None,
                   known: Optional[int] = None, anchor: Optional[str] = None, replay: bool = False) -> Row:
    """Pin the supplied horizons to a verified prefix, even if another agent appends."""
    check = client.verify(anchor=anchor, replay=replay)
    head = check["event_count"]
    known = head if known is None else known
    at = known if at is None else at
    if type(at) is not int or type(known) is not int or not 0 <= at <= known <= head:
        raise AxiomemError("require 0 <= at <= known <= head")
    if (not check["valid"] or (replay and check.get("replayed_events") != head)
            or (anchor is not None and "anchored_at" not in check)):
        raise AxiomemError("engine did not confirm the requested verification")
    with client.connect(actor, read_only=True) as session:
        main = _view(session, at, known)
        views = [main]
        if at < known:
            views.append(_view(session, at, at))
        else:
            amend = next((e for e in reversed(main["events"]) if e["category"] == "AMEND"), None)
            if amend:
                before = amend["seq"] - 1
                views.extend((_view(session, before, before), _view(session, before, known)))
    # Confirm all exported roots against the final verified log. A normal
    # concurrent append is fine. A changed prefix must fail closed.
    roots = {head: check["head_hash"]}
    for view in views:
        for key in ("at", "known"):
            seq, digest = view[key], view[key + "_hash"]
            if roots.setdefault(seq, digest) != digest:
                raise AxiomemError("inconsistent history roots")
    for seq, digest in roots.items():
        if client.verify(anchor=f"{seq}:{digest}").get("anchored_at") != seq:
            raise AxiomemError("unconfirmed history prefix")
    return {"project": check["project"], "format": check["format"], "actor": actor,
            "anchored": anchor is not None, "replayed": replay, "views": views}


def generate_report(client: AxiomemClient, actor: str, **options: Any) -> str:
    """Return a self-contained Chinese HTML report, without record bodies or file paths."""
    data = collect_report(client, actor, **options)
    template = files("axiomem").joinpath("_report.html").read_text(encoding="utf-8")
    script = template.split("<script>", 1)[1].split("</script>", 1)[0]
    digest = base64.b64encode(hashlib.sha256(script.encode("utf-8")).digest()).decode("ascii")
    # Insert untrusted JSON last. It cannot close the non-executable data tag.
    payload = json.dumps(data, ensure_ascii=False, separators=(",", ":"))
    payload = payload.replace("&", "\\u0026").replace("<", "\\u003c").replace(">", "\\u003e")
    return template.replace("__SCRIPT_HASH__", digest).replace("__REPORT_JSON__", payload)


def write_report(output: Path, html: str) -> None:
    """Create a private new file. Never follow an existing file or symlink."""
    with open(output, "x", encoding="utf-8", newline="\n",
              opener=lambda path, flags: os.open(path, flags, 0o600)) as stream:
        stream.write(html)


def main() -> None:
    parser = argparse.ArgumentParser(description="Export a private, offline Chinese team history snapshot.")
    parser.add_argument("db", type=Path)
    parser.add_argument("actor")
    parser.add_argument("--output", required=True, type=Path, help="New HTML file, never overwritten")
    parser.add_argument("--at", type=int, help="Include work through this event (default: known)")
    parser.add_argument("--known", type=int, help="Consider corrections through this event (default: head)")
    parser.add_argument("--anchor", help="Previously trusted seq:hash cursor")
    parser.add_argument("--replay", action="store_true", help="Revalidate permissions for every write (slower)")
    args = parser.parse_args()
    try:
        html = generate_report(AxiomemClient(args.db), args.actor, at=args.at, known=args.known,
                               anchor=args.anchor, replay=args.replay)
        write_report(args.output, html)
    except (OSError, AxiomemError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
