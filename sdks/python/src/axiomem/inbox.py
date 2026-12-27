"""Durable at-least-once delivery of contiguous sync pages for a trusted host."""

from __future__ import annotations

import argparse
from contextlib import closing, contextmanager
import json
import os
from pathlib import Path
import re
import sqlite3
import stat
from typing import Any, Dict, Iterator, Optional, Tuple

from .client import AgentSession, AxiomemClient, AxiomemError


# Separate host state only. Never migrate or add a table to a team database.
_APPLICATION = 0x41584931  # AXI1
_CREATE = """CREATE TABLE inbox (
    actor TEXT NOT NULL, consumer TEXT NOT NULL,
    confirmed TEXT NOT NULL, pending TEXT,
    PRIMARY KEY (actor, consumer)
) WITHOUT ROWID"""


def _seq(cursor: str) -> int:
    if not isinstance(cursor, str) or not re.fullmatch(r"(0|[1-9][0-9]{0,19}):[0-9a-f]{64}", cursor):
        raise AxiomemError("invalid inbox cursor")
    return int(cursor.split(":", 1)[0])


@contextmanager
def _state(path: Path) -> Iterator[sqlite3.Connection]:
    """Short local transaction. Do not hold this lock during engine or user I/O."""
    try:
        descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    except FileExistsError:
        if not stat.S_ISREG(path.lstat().st_mode):
            raise AxiomemError("inbox state must be a regular file in a private directory")
    else:
        os.close(descriptor)
    try:
        with closing(sqlite3.connect(str(path), timeout=5)) as conn, conn:
            conn.execute("BEGIN IMMEDIATE")
            app = conn.execute("PRAGMA application_id").fetchone()[0]
            if app == 0 and path.stat().st_size == 0:
                conn.execute(_CREATE)
                conn.execute(f"PRAGMA application_id = {_APPLICATION}")
            elif app != _APPLICATION:
                raise AxiomemError("choose a separate inbox state file, never the team database")
            yield conn
    except sqlite3.Error as exc:
        raise AxiomemError(f"inbox state unavailable: {exc}") from exc


class Inbox:
    """One independent delivery position per (actor, consumer) in a private state file.

    Call poll(), process the page idempotently, then ack(data["cursor"]).
    A process restart before ack re-delivers that range, even at a different limit.
    The host selects the consumer and state file. Do not expose them as model arguments.
    """

    def __init__(self, session: AgentSession, state_file: Path, consumer: str):
        if not isinstance(consumer, str) or not re.fullmatch(r"[A-Za-z][A-Za-z0-9_.-]{0,62}", consumer):
            raise AxiomemError("invalid inbox consumer identifier")
        self._session = session
        self._state_file = Path(state_file).absolute()
        self._key = (session.actor, consumer)

    def _position(self, conn: sqlite3.Connection) -> Optional[Tuple[str, Optional[str]]]:
        return conn.execute("SELECT confirmed, pending FROM inbox WHERE actor=? AND consumer=?", self._key).fetchone()

    def poll(self, *, limit: int = 30) -> Dict[str, Any]:
        """Return a normal sync envelope, starting at genesis for a new consumer."""
        if type(limit) is not int or not 1 <= limit <= 100:
            raise AxiomemError("inbox limit must be an integer between 1 and 100")
        with _state(self._state_file) as conn:
            position = self._position(conn)
        if position is None:
            root = self._session.audit(operation="plan", at=0, known=0)["data"]["at_hash"]
            confirmed, pending = "0:" + root, None
        else:
            confirmed, pending = position
        start = _seq(confirmed)
        size = limit if pending is None else _seq(pending) - start
        if not 1 <= size <= 100:
            raise AxiomemError("invalid pending inbox range")
        page = self._session.sync(confirmed, limit=size)
        data = page["data"]
        end = min(start + size, page["head"])
        cursor = data["cursor"]
        if (page["actor"] != self._key[0] or data["from"] != start
                or page["at"] != end or page["known"] != end or _seq(cursor) != end
                or [e["seq"] for e in data["events"]] != list(range(start + 1, end + 1))
                or (pending is not None and pending != cursor)):
            raise AxiomemError("inbox page diverged from the saved range")
        proposed = (confirmed, cursor if end > start else None)
        # Another poller may have reserved this exact range. A late poller
        # must never overwrite a different pending range or regress an ack.
        with _state(self._state_file) as conn:
            actual = self._position(conn)
            if actual != proposed:
                if actual != position:
                    raise AxiomemError("inbox position changed concurrently, poll again")
                conn.execute("INSERT OR REPLACE INTO inbox VALUES (?,?,?,?)", (*self._key, *proposed))
        return page

    def ack(self, cursor: str) -> bool:
        """Confirm exactly one delivered page. Retrying the latest ack returns False."""
        _seq(cursor)
        with _state(self._state_file) as conn:
            position = self._position(conn)
        if position is None or cursor not in position:
            raise AxiomemError("cursor is neither pending nor the latest confirmation")
        # An ack may come from another process. Re-check the log prefix on
        # that process's bound session before accepting the confirmation.
        self._session.sync(cursor, limit=1)
        with _state(self._state_file) as conn:
            actual = self._position(conn)
            if actual and actual[0] == cursor:
                return False
            if actual != position or position[1] != cursor:
                raise AxiomemError("inbox position changed concurrently, poll again")
            conn.execute("UPDATE inbox SET confirmed=?, pending=NULL WHERE actor=? AND consumer=?",
                         (cursor, *self._key))
        return True


def main() -> None:
    parser = argparse.ArgumentParser(description="Read or acknowledge one page of verified team changes.")
    parser.add_argument("db", type=Path)
    parser.add_argument("actor")
    parser.add_argument("--state", type=Path, required=True, help="Separate private SQLite file for this team")
    parser.add_argument("--consumer", required=True, help="Host-assigned subscription name")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--limit", type=int, default=30, help="New page size, from 1 to 100")
    mode.add_argument("--ack", metavar="SEQ:HASH", help="Confirm only after processing the page")
    args = parser.parse_args()
    try:
        with AxiomemClient(args.db).connect(args.actor, read_only=True) as session:
            inbox = Inbox(session, args.state, args.consumer)
            if args.ack is None:
                reply = inbox.poll(limit=args.limit)
            else:
                reply = {"actor": args.actor, "cursor": args.ack, "advanced": inbox.ack(args.ack)}
            print(json.dumps(reply, ensure_ascii=False, separators=(",", ":")))
    except (OSError, AxiomemError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
