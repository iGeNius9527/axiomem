"""Synchronous transport for a single local, actor-bound Axiomem MCP process."""

from __future__ import annotations

import json
import subprocess
from pathlib import Path
from threading import Lock
from typing import Any, Dict, Mapping, Optional

from .client import AxiomemError


class StdioTransport:
    def __init__(self, binary: str, db: Path, actor: str, *, read_only: bool,
                 call_log_dir: Optional[Path]) -> None:
        self._lock = Lock()
        self._sequence = 0
        self._closed = False
        argv = [binary, "mcp", "--db", str(db), "--actor", actor]
        if read_only:
            argv.append("--read-only")
        if call_log_dir is not None:
            argv.extend(["--call-log-dir", str(call_log_dir)])
        self._proc = subprocess.Popen(
            argv,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            text=True, encoding="utf-8",
        )
        try:
            self._request("initialize", {
                "protocolVersion": "2024-11-05", "capabilities": {},
                "clientInfo": {"name": "axiomem-python", "version": "1"},
            })
            self._send({"jsonrpc": "2.0", "method": "notifications/initialized"})
        except BaseException:
            self.close()
            raise

    def _send(self, message: dict) -> None:
        try:
            self._proc.stdin.write(json.dumps(message, ensure_ascii=False, allow_nan=False) + "\n")
            self._proc.stdin.flush()
        except (BrokenPipeError, OSError, ValueError) as exc:
            raise AxiomemError(f"cannot send local MCP request: {exc}") from exc

    def _request(self, method: str, params: Mapping[str, Any]) -> dict:
        # Only one request in flight. A connection failure is never retried:
        # the caller must resolve any uncertain write by its stable event ID.
        with self._lock:
            if self._closed:
                raise AxiomemError("the Axiomem session is closed")
            self._sequence += 1
            self._send({"jsonrpc": "2.0", "id": self._sequence, "method": method, "params": params})
            line = self._proc.stdout.readline()
            if not line:
                raise AxiomemError(self._proc.stderr.read().strip() or "local MCP server exited")
            try:
                message = json.loads(line)
            except json.JSONDecodeError as exc:
                raise AxiomemError("invalid JSON from local MCP server") from exc
            if message.get("id") != self._sequence:
                raise AxiomemError("unexpected response ID from local MCP server")
            if "error" in message:
                raise AxiomemError(message["error"]["message"])
            return message["result"]

    def call(self, tool: str, arguments: Mapping[str, Any]) -> Dict[str, Any]:
        result = self._request("tools/call", {"name": tool, "arguments": arguments})
        if result["isError"]:
            raise AxiomemError(result["content"][0]["text"])
        return result["structuredContent"]

    def close(self) -> None:
        with self._lock:
            if self._closed:
                return
            self._closed = True
            try:
                self._proc.stdin.close()
            except BrokenPipeError:
                pass
            try:
                self._proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self._proc.kill()
                self._proc.wait()
            finally:
                self._proc.stdout.close()
                self._proc.stderr.close()
