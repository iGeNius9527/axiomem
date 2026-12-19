"""Client and host-bound AgentSession backed by the `axiomem` Rust CLI."""

from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path
from typing import Any, Dict, List, Mapping, Optional, Sequence, Union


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
    ) -> Dict[str, Any]:
        """Creates a new append-only SQLite store."""
        cfg: Dict[str, Any] = {"title": title, "roster": dict(roster)}
        if policies is not None:
            cfg["policies"] = dict(policies)
        with tempfile.NamedTemporaryFile("w", suffix=".json", encoding="utf-8", delete=False) as tmp:
            json.dump(cfg, tmp, ensure_ascii=False)
            tmp_path = Path(tmp.name)
        try:
            return _run_cli(self.binary, ["init", str(self.db_path), str(tmp_path)])
        finally:
            tmp_path.unlink(missing_ok=True)

    def demo(self, scenario: str = "research", stop: Optional[int] = None) -> Dict[str, Any]:
        """Generates a synthetic demo database ('workflow', 'release', or 'research')."""
        args = ["demo", str(self.db_path), "--scenario", scenario]
        if stop is not None:
            args.extend(["--stop", str(stop)])
        return _run_cli(self.binary, args)

    def verify(self) -> Dict[str, Any]:
        """Verifies immutability triggers, ontology fingerprint, and SHA-256 hash chain."""
        return _run_cli(self.binary, ["verify", str(self.db_path)])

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


class AgentSession:
    """Actor-bound session exposing Query, Insert, Update/Handoff, and Amend verbs."""

    def __init__(self, client: AxiomemClient, actor: str) -> None:
        self._client = client
        self.actor = actor

    def _verb(self, verb: str, event_id: str, expected: int, op: str, data: Mapping[str, Any]) -> Dict[str, Any]:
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
    ) -> Dict[str, Any]:
        if kind == "search":
            if target is None:
                raise AxiomemError("missing search query in 'target' for kind='search'")
            return self.search(
                target,
                budget=250 if budget is None else int(budget),
                at=at,
                known=known,
                embedder="tfidf" if embedder is None else embedder,
                verbose_context=verbose_context,
            )
        if kind == "trace":
            report = self._client.trace(task=target, at=at, known=known, format="json")
            return {
                "actor": self.actor,
                "head": report["header"]["head"],
                "at": report["header"]["at"],
                "known": report["header"]["known"],
                "data": report,
            }
        args = ["query", str(self._client.db_path), self.actor, kind]
        if target is not None:
            args.append(target)
        if at is not None:
            args.extend(["--at", str(at)])
        if known is not None:
            args.extend(["--known", str(known)])
        if brief:
            args.append("--brief")
        args.extend(["--after", str(after), "--limit", str(limit)])
        return _run_cli(self._client.binary, args)

    def contract(self) -> Dict[str, Any]:
        return self.query("contract")

    def board(self) -> Dict[str, Any]:
        return self.query("board")

    def search(
        self,
        query: str,
        *,
        budget: int = 250,
        at: Optional[int] = None,
        known: Optional[int] = None,
        embedder: str = "tfidf",
        verbose_context: bool = False,
    ) -> Dict[str, Any]:
        """Runs zero-LLM two-stage hierarchical memory retrieval (xMemory)."""
        args = [
            "search",
            str(self._client.db_path),
            self.actor,
            query,
            "--budget",
            str(int(budget)),
            "--embedder",
            str(embedder),
        ]
        if verbose_context:
            args.append("--verbose-context")
        if at is not None:
            args.extend(["--at", str(at)])
        if known is not None:
            args.extend(["--known", str(known)])
        args.append("--compact")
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
    ) -> Dict[str, Any]:
        data: Dict[str, Any] = {
            "task": task,
            "inputs": dict(inputs),
            "progress": progress,
            "next_step": next_step,
            "content": content,
        }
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
    ) -> Dict[str, Any]:
        data: Dict[str, Any] = {
            "task": task,
            "inputs": dict(inputs),
            "summary": summary,
            "content": content,
        }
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
