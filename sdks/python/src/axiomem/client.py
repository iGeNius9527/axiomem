"""Client and host-bound AgentSession backed by the `axiomem` Rust CLI."""

from __future__ import annotations

from contextlib import contextmanager
import hashlib
import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path
from typing import TYPE_CHECKING, Any, Dict, Iterator, List, Mapping, Optional, Sequence, Union

if TYPE_CHECKING:
    from ._stdio import StdioTransport


class AxiomemError(RuntimeError):
    """Raised when the Axiomem engine rejects an operation or fails integrity checks."""


def digest_content(content: str) -> str:
    """Computes the SHA-256 hex Maker's Mark for UTF-8 artifact content."""
    return hashlib.sha256(content.encode("utf-8")).hexdigest()


def _resolve_binary(binary_path: Optional[Union[str, Path]] = None) -> str:
    if binary_path is not None:
        p = Path(binary_path)
        if not p.is_file():
            raise AxiomemError(f"axiomem binary not found at: {p}")
        return str(p)

    env_bin = os.environ.get("AXIOMEM_BIN")
    if env_bin:
        p = Path(env_bin)
        if not p.is_file():
            raise AxiomemError(f"AXIOMEM_BIN points to missing binary: {p}")
        return str(p)

    on_path = shutil.which("axiomem")
    if on_path:
        return on_path

    # Repo-relative fallback when running from source checkout
    repo_root = Path(__file__).resolve().parents[4]
    for candidate in (
        repo_root / "target" / "release" / "axiomem",
        repo_root / "target" / "debug" / "axiomem",
        repo_root / "target" / "release" / "axiomem.exe",
        repo_root / "target" / "debug" / "axiomem.exe",
    ):
        if candidate.is_file():
            return str(candidate)

    raise AxiomemError(
        "Could not find the `axiomem` binary. Build it with `cargo build --release` "
        "or pass `binary_path=` / set `AXIOMEM_BIN`."
    )


def _run_cli(binary: str, args: Sequence[str], *, parse_json: bool = True, stdin_text: Optional[str] = None) -> Any:
    proc = subprocess.run(
        [binary, *args],
        input=stdin_text,
        text=True,
        capture_output=True,
        encoding="utf-8",
    )
    if proc.returncode != 0:
        err_text = (proc.stderr or proc.stdout).strip()
        try:
            payload = json.loads(err_text)
            if isinstance(payload, dict) and "error" in payload:
                raise AxiomemError(str(payload["error"]))
        except json.JSONDecodeError:
            pass
        raise AxiomemError(err_text or f"axiomem exited with code {proc.returncode}")
    if not parse_json:
        return proc.stdout
    return json.loads(proc.stdout)


class AxiomemClient:
    """Factory handle targeting a local Axiomem SQLite store."""

    def __init__(self, db_path: Union[str, Path], binary_path: Optional[Union[str, Path]] = None) -> None:
        self.db_path = Path(db_path)
        self.binary = _resolve_binary(binary_path)

    def init(
        self,
        title: str,
        roster: Mapping[str, str],
        policies: Optional[Mapping[str, Any]] = None,
        *,
        delegations: Optional[Mapping[str, str]] = None,
        fact_schema: Optional[Mapping[str, Any]] = None,
    ) -> Dict[str, Any]:
        """Creates a new append-only SQLite store."""
        cfg: Dict[str, Any] = {"title": title, "roster": dict(roster)}
        if policies is not None:
            cfg["policies"] = dict(policies)
        if delegations is not None:
            cfg["delegations"] = dict(delegations)
        if fact_schema is not None:
            if delegations is None:
                raise AxiomemError("fact_schema requires explicit team delegations")
            cfg["fact_schema"] = dict(fact_schema)
        with tempfile.NamedTemporaryFile("w", suffix=".json", encoding="utf-8", delete=False) as tmp:
            json.dump(cfg, tmp, ensure_ascii=False)
            tmp_path = Path(tmp.name)
        try:
            args = ["init", str(self.db_path), str(tmp_path)]
            if delegations is not None:
                # Older binaries must fail before silently dropping identity controls.
                args.append("--require-team")
            return _run_cli(self.binary, args)
        finally:
            tmp_path.unlink(missing_ok=True)

    def demo(self, scenario: str = "research", stop: Optional[int] = None) -> Dict[str, Any]:
        """Generates a synthetic demo database ('workflow', 'release', or 'research')."""
        args = ["demo", str(self.db_path), "--scenario", scenario]
        if stop is not None:
            args.extend(["--stop", str(stop)])
        return _run_cli(self.binary, args)

    def verify(
        self, *, anchor: Optional[str] = None, replay: bool = False,
        record: Optional[str] = None, content: Optional[str] = None,
    ) -> Dict[str, Any]:
        """Verify the chain, optionally checking a trusted cursor, every write and exact content."""
        if (record is None) != (content is None):
            raise AxiomemError("record and content must be supplied together")
        args = ["verify", str(self.db_path)]
        if anchor is not None:
            args.extend(["--anchor", anchor])
        if replay:
            args.append("--replay")
        if record is not None:
            args.extend(["--record", record, "--file", "-"])
        return _run_cli(self.binary, args, stdin_text=content)

    def trace(
        self,
        *,
        task: Optional[str] = None,
        record: Optional[str] = None,
        at: Optional[int] = None,
        known: Optional[int] = None,
        format: str = "full",
    ) -> Any:
        """Read-only human causal trace (returns formatted text, or dict when format='json')."""
        args = ["trace", str(self.db_path), "--format", format]
        if task is not None:
            args.extend(["--task", task])
        if record is not None:
            args.extend(["--record", record])
        if at is not None:
            args.extend(["--at", str(at)])
        if known is not None:
            args.extend(["--known", str(known)])
        return _run_cli(self.binary, args, parse_json=(format == "json"))

    def session(self, actor: str) -> "AgentSession":
        """Returns a host-bound AgentSession locked to `actor`."""
        return AgentSession(self, actor)

    @contextmanager
    def connect(
        self, actor: str, *, read_only: bool = False, call_log_dir: Optional[Union[str, Path]] = None,
    ) -> Iterator["AgentSession"]:
        """Keep an actor-bound MCP process. Logging is opt-in and records only metadata."""
        from ._stdio import StdioTransport
        transport = StdioTransport(self.binary, self.db_path, actor, read_only=read_only,
                                   call_log_dir=Path(call_log_dir) if call_log_dir is not None else None)
        try:
            yield AgentSession(self, actor, transport)
        finally:
            transport.close()


class AgentSession:
    """Actor-bound session exposing Query, Insert, Update/Handoff, and Amend verbs."""

    def __init__(self, client: AxiomemClient, actor: str, transport: Optional[StdioTransport] = None) -> None:
        self._client = client
        self._actor = actor
        self._transport = transport

    @property
    def actor(self) -> str:
        return self._actor

    def _verb(self, verb: str, event_id: str, expected: int, op: str, data: Mapping[str, Any]) -> Dict[str, Any]:
        if verb == "write" and op == "amend_attest":
            raise AxiomemError("write_raw takes stored operation 'attest' with replaces")
        if self._transport is not None:
            if verb == "write":
                from .tools import raw_tools
                if op == "attest" and data.get("replaces") is not None:
                    op = "amend_attest"
                verb = next((tool["name"].removeprefix("axiomem_") for tool in raw_tools()[1:]
                             if op in tool["schema"]["properties"]["operation"]["enum"]), "")
                if not verb:
                    raise AxiomemError("unknown operation")
            return self._transport.call(f"axiomem_{verb}", {
                "event_id": event_id, "expected": expected, "operation": op, "data": dict(data),
            })
        payload = json.dumps(dict(data), ensure_ascii=False)
        return _run_cli(
            self._client.binary,
            [verb, str(self._client.db_path), self.actor, event_id, str(expected), op, "-"],
            stdin_text=payload,
        )

    def write_raw(self, event_id: str, expected: int, op: str, data: Mapping[str, Any]) -> Dict[str, Any]:
        """Low-level unified write accepting any valid operation."""
        return self._verb("write", event_id, expected, op, data)

    # ─── Queries ───────────────────────────────────────────────────────────

    def query(
        self,
        kind: str,
        target: Optional[str] = None,
        *,
        at: Optional[int] = None,
        known: Optional[int] = None,
        after: int = 0,
        limit: int = 30,
        brief: bool = False,
        budget: Optional[int] = None,
        embedder: Optional[str] = None,
        verbose_context: bool = False,
        task: Optional[str] = None,
        author: Optional[str] = None,
        principal: Optional[str] = None,
        operation: Optional[str] = None,
    ) -> Dict[str, Any]:
        if task is not None and kind not in ("search", "audit"):
            raise AxiomemError("field 'task' is only supported for search and audit")
        if (author is not None or principal is not None or operation is not None) and kind != "audit":
            raise AxiomemError("author, principal and operation filters require audit")
        if self._transport is not None:
            arguments = {
                "kind": kind, "target": target, "at": at, "known": known, "after": after,
                "limit": limit, "brief": brief, "budget": budget, "embedder": embedder,
                "verbose_context": verbose_context, "task": task, "author": author, "principal": principal, "operation": operation,
            }
            return self._transport.call("axiomem_query", {k: v for k, v in arguments.items() if v is not None})
        if kind == "search":
            if not isinstance(target, str):
                raise AxiomemError("missing search query in 'target' for kind='search'")
            return self.search(
                target,
                task=task,
                budget=250 if budget is None else budget,
                at=at,
                known=known,
                embedder="tfidf" if embedder is None else embedder,
                verbose_context=verbose_context,
            )
        if kind == "resume_brief":
            kind, brief = "resume", True
        args = ["query", str(self._client.db_path), self.actor, kind]
        for option, value in (("--task", task), ("--author", author), ("--principal", principal), ("--operation", operation)):
            if value is not None:
                args.extend([option, value])
        if at is not None:
            args.extend(["--at", str(at)])
        if known is not None:
            args.extend(["--known", str(known)])
        if brief:
            args.append("--brief")
        args.extend(["--after", str(after), "--limit", str(limit)])
        if target is not None:
            args.extend(["--", target])
        return _run_cli(self._client.binary, args)

    def audit(
        self, target: Optional[str] = None, *, task: Optional[str] = None, author: Optional[str] = None,
        principal: Optional[str] = None, operation: Optional[str] = None,
        at: Optional[int] = None, known: Optional[int] = None,
        after: int = 0, limit: int = 30,
    ) -> Dict[str, Any]:
        """Find verified history by id:..., [#seq], related:..., text, or intersecting filters."""
        return self.query("audit", target, task=task, author=author, principal=principal, operation=operation,
                          at=at, known=known, after=after, limit=limit)

    def sync(self, cursor: Optional[str] = None, *, limit: int = 30) -> Dict[str, Any]:
        """Return the current snapshot or one contiguous page since a saved data.cursor."""
        return self.query("sync", cursor, limit=limit)

    def contract(self) -> Dict[str, Any]:
        return self.query("contract")

    def board(self) -> Dict[str, Any]:
        return self.query("board")

    def search(
        self,
        query: str,
        *,
        task: Optional[str] = None,
        budget: int = 250,
        at: Optional[int] = None,
        known: Optional[int] = None,
        embedder: str = "tfidf",
        verbose_context: bool = False,
    ) -> Dict[str, Any]:
        """Search active evidence. With task, data.resume describes the same snapshot.

        Supply words or an exact active citation such as 'id:fix' or '[#17]'.
        The budget covers data.rendered_context only, using ceil(characters / 4).
        """
        if not isinstance(query, str) or not query.strip():
            raise AxiomemError("search query must be a non-empty string")
        if isinstance(budget, bool) or not isinstance(budget, int) or not 1 <= budget <= 8000:
            raise AxiomemError("search budget must be an integer between 1 and 8000")
        if self._transport is not None:
            return self.query("search", query, task=task, budget=budget, at=at, known=known,
                              embedder=embedder, verbose_context=verbose_context)
        args = [
            "search",
            str(self._client.db_path),
            self.actor,
            "--budget",
            str(budget),
            "--embedder",
            str(embedder),
        ]
        if task is not None:
            if not isinstance(task, str) or not task.strip():
                raise AxiomemError("field 'task' must be a task ID")
            args.extend(["--task", task])
        if verbose_context:
            args.append("--verbose-context")
        if at is not None:
            args.extend(["--at", str(at)])
        if known is not None:
            args.extend(["--known", str(known)])
        # A model's question may begin with a dash. Treat it as one positional value.
        args.extend(["--compact", "--", query])
        return _run_cli(self._client.binary, args)

    def resume(
        self,
        task: str,
        *,
        at: Optional[int] = None,
        known: Optional[int] = None,
        brief: bool = False,
    ) -> Dict[str, Any]:
        return self.query("resume", task, at=at, known=known, brief=brief)

    def record(self, record_id: str, *, at: Optional[int] = None, known: Optional[int] = None) -> Dict[str, Any]:
        return self.query("record", record_id, at=at, known=known)

    def history(self, task: Optional[str] = None, *, after: int = 0, limit: int = 30) -> Dict[str, Any]:
        return self.query("history", task, after=after, limit=limit)

    def trace(
        self,
        task: Optional[str] = None,
        *,
        at: Optional[int] = None,
        known: Optional[int] = None,
        format: str = "full",
    ) -> Any:
        return self._client.trace(task=task, at=at, known=known, format=format)

    # ─── INSERT verbs ──────────────────────────────────────────────────────

    def insert_plan(self, event_id: str, expected: int, tasks: List[Dict[str, Any]]) -> Dict[str, Any]:
        return self._verb("insert", event_id, expected, "plan", {"tasks": tasks})

    def insert_checkpoint(
        self,
        event_id: str,
        expected: int,
        task: str,
        inputs: Mapping[str, str],
        progress: str,
        next_step: str,
        content: str,
        *,
        adoptions: Optional[Sequence[str]] = None,
        basis: Optional[Mapping[str, Sequence[str]]] = None,
        claims: Optional[Mapping[str, Mapping[str, Any]]] = None,
    ) -> Dict[str, Any]:
        data: Dict[str, Any] = {
            "task": task,
            "inputs": dict(inputs),
            "progress": progress,
            "next_step": next_step,
            "content": content,
        }
        if basis is not None:
            data["basis"] = dict(basis)
        if claims is not None:
            data["claims"] = {key: dict(row) for key, row in claims.items()}
        if adoptions:
            data["adoptions"] = list(adoptions)
        return self._verb("insert", event_id, expected, "checkpoint", data)

    def insert_artifact(
        self,
        event_id: str,
        expected: int,
        task: str,
        inputs: Mapping[str, str],
        summary: str,
        content: str,
        *,
        adoptions: Optional[Sequence[str]] = None,
        basis: Optional[Mapping[str, Sequence[str]]] = None,
        claims: Optional[Mapping[str, Mapping[str, Any]]] = None,
    ) -> Dict[str, Any]:
        data: Dict[str, Any] = {
            "task": task,
            "inputs": dict(inputs),
            "summary": summary,
            "content": content,
        }
        if basis is not None:
            data["basis"] = dict(basis)
        if claims is not None:
            data["claims"] = {key: dict(row) for key, row in claims.items()}
        if adoptions:
            data["adoptions"] = list(adoptions)
        return self._verb("insert", event_id, expected, "submit", data)

    def insert_evidence(
        self,
        event_id: str,
        expected: int,
        task: str,
        artifact: str,
        content_sha256: str,
        slot: str,
        result: str,
        evidence: str,
        *,
        facts: Optional[Mapping[str, Any]] = None,
    ) -> Dict[str, Any]:
        return self._verb(
            "insert",
            event_id,
            expected,
            "attest",
            {
                "task": task,
                "artifact": artifact,
                "sha256": content_sha256,
                "slot": slot,
                "result": result,
                "evidence": evidence,
                "replaces": None,
                **({"facts": dict(facts)} if facts is not None else {}),
            },
        )

    def insert_citation(
        self,
        event_id: str,
        expected: int,
        task: str,
        source: str,
        note: str,
    ) -> Dict[str, Any]:
        return self._verb("insert", event_id, expected, "cite", {"task": task, "source": source, "note": note})

    def insert_review(
        self,
        event_id: str,
        expected: int,
        task: str,
        artifact: str,
        verdict: str,
        reason: str,
    ) -> Dict[str, Any]:
        return self._verb(
            "insert",
            event_id,
            expected,
            "review",
            {"task": task, "artifact": artifact, "verdict": verdict, "reason": reason},
        )

    # ─── UPDATE / HANDOFF verbs ────────────────────────────────────────────

    def assign_task(self, event_id: str, expected: int, task: str, to: str, reason: str) -> Dict[str, Any]:
        return self._verb("update", event_id, expected, "assign", {"task": task, "to": to, "reason": reason})

    def takeover_task(self, event_id: str, expected: int, task: str, to: str, reason: str) -> Dict[str, Any]:
        return self._verb("update", event_id, expected, "takeover", {"task": task, "to": to, "reason": reason})

    def offer_handoff(
        self,
        event_id: str,
        expected: int,
        task: str,
        to: str,
        checkpoint: str,
        reason: str,
    ) -> Dict[str, Any]:
        return self._verb(
            "update",
            event_id,
            expected,
            "offer",
            {"task": task, "to": to, "checkpoint": checkpoint, "reason": reason},
        )

    def accept_handoff(self, event_id: str, expected: int, task: str, offer: str) -> Dict[str, Any]:
        return self._verb("update", event_id, expected, "accept", {"task": task, "offer": offer})

    def cancel_handoff(self, event_id: str, expected: int, task: str, offer: str, reason: str) -> Dict[str, Any]:
        return self._verb(
            "update",
            event_id,
            expected,
            "cancel",
            {"task": task, "offer": offer, "reason": reason},
        )

    def adopt_finding(
        self,
        event_id: str,
        expected: int,
        task: str,
        source_task: str,
        finding: str,
        purpose: str,
    ) -> Dict[str, Any]:
        return self._verb(
            "update",
            event_id,
            expected,
            "adopt",
            {
                "task": task,
                "source_task": source_task,
                "finding": finding,
                "purpose": purpose,
            },
        )

    # ─── AMEND / RETRACT verbs ─────────────────────────────────────────────

    def amend_evidence(
        self,
        event_id: str,
        expected: int,
        task: str,
        artifact: str,
        content_sha256: str,
        slot: str,
        result: str,
        evidence: str,
        replaces: str,
        *,
        facts: Optional[Mapping[str, Any]] = None,
    ) -> Dict[str, Any]:
        return self._verb(
            "amend",
            event_id,
            expected,
            "amend_attest",
            {
                "task": task,
                "artifact": artifact,
                "sha256": content_sha256,
                "slot": slot,
                "result": result,
                "evidence": evidence,
                "replaces": replaces,
                **({"facts": dict(facts)} if facts is not None else {}),
            },
        )

    def withdraw_review(self, event_id: str, expected: int, task: str, review: str, reason: str) -> Dict[str, Any]:
        return self._verb(
            "amend",
            event_id,
            expected,
            "withdraw",
            {"task": task, "review": review, "reason": reason},
        )

    def revoke_evidence(self, event_id: str, expected: int, task: str, evidence: str, reason: str) -> Dict[str, Any]:
        return self._verb(
            "amend",
            event_id,
            expected,
            "revoke",
            {"task": task, "evidence": evidence, "reason": reason},
        )

    def retire_source(self, event_id: str, expected: int, task: str, root: str, reason: str) -> Dict[str, Any]:
        return self._verb(
            "amend",
            event_id,
            expected,
            "retire",
            {"task": task, "root": root, "reason": reason},
        )

    def reopen_task(self, event_id: str, expected: int, task: str, reason: str) -> Dict[str, Any]:
        return self._verb("amend", event_id, expected, "reopen", {"task": task, "reason": reason})
