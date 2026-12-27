"""Opt-in, one-turn CLI clients for the synthetic collaboration benchmark.

Only synthetic prompts. The direct tool exercise can also opt into one
temporary Axiomem MCP server. Provider auth stays with the installed CLI.
"""

from __future__ import annotations

import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile


class Unavailable(RuntimeError):
    """A client failure is not scored as a wrong model answer."""


SUPPORTED = ("opencode", "codex", "kimi", "zcode")
NO_TOOLS = "Bash,Read,Write,Edit,Glob,Grep,Agent,WebSearch,WebFetch,Task,Skill,ToolSearch,NotebookEdit,Computer,TodoWrite"


def _command(client, prompt, folder, mcp=None):
    env = dict(os.environ)
    if mcp and client not in ("opencode", "codex"):
        raise Unavailable("MCP trial not supported for this client")
    allowed = ["axiomem_query"] if mcp else []
    if mcp and "--read-only" not in mcp:
        allowed.append("axiomem_insert")
    if client == "codex":
        settings = []
        if mcp:
            settings = ["-c", "mcp_servers.memorybench.command=" + json.dumps(mcp[0]),
                        "-c", "mcp_servers.memorybench.args=" + json.dumps(mcp[1:]),
                        "-c", "mcp_servers.memorybench.required=true",
                        "-c", "mcp_servers.memorybench.enabled_tools=" + json.dumps(allowed)]
            # Non-interactive exec cannot prompt for each call. Scope consent
            # to this ephemeral server's synthetic read and (if needed) insert.
            for tool in allowed:
                settings.extend(["-c", f'mcp_servers.memorybench.tools.{tool}.approval_mode="approve"'])
        return [
            "codex", "exec", *settings, "--ephemeral", "--skip-git-repo-check", "--ignore-user-config",
            "--no-read-memories", "--no-subagents", "--web-search", "disabled",
            "--sandbox", "read-only", "--effort", "low", "--json", "-",
        ], env, prompt
    if client == "opencode":
        # Disable inherited MCP servers by name. Never copy provider configuration.
        disabled = {}
        config = Path(env.get("XDG_CONFIG_HOME", Path.home() / ".config")) / "opencode"
        for name in ("config.json", "opencode.json"):
            path = config / name
            if not path.is_file():
                continue
            try:
                servers = json.loads(path.read_text(encoding="utf-8")).get("mcp", {})
            except (OSError, ValueError, AttributeError) as exc:
                raise Unavailable("cannot isolate OpenCode configuration") from exc
            disabled.update({key: {"enabled": False} for key in servers})
        permission = {"*": "deny"}
        if mcp:
            disabled["memorybench"] = {"type": "local", "command": mcp, "enabled": True}
            permission.update({"memorybench_" + name: "allow" for name in allowed})
        env.update(
            OPENCODE_DISABLE_CLAUDE_CODE="1", OPENCODE_DISABLE_EXTERNAL_SKILLS="1",
            OPENCODE_DISABLE_AUTOUPDATE="1", OPENCODE_DISABLE_PROJECT_CONFIG="1",
            OPENCODE_CONFIG_CONTENT=json.dumps({
                "permission": permission, "share": "disabled", "snapshot": False,
                "mcp": disabled, "plugin": [],
            }),
        )
        return ["opencode", "run", "--standalone", "--archived", "--format", "json", prompt], env, None
    if client == "kimi":
        (folder / "empty").mkdir()
        profile = folder / "reader.md"
        profile.write_text(
            "---\nname: memory-evaluator\ndescription: Synthetic evaluation only.\ntools: []\n---\n"
            "Never call tools. Answer the supplied benchmark item in JSON.\n", encoding="utf-8",
        )
        return ["kimi", "--skills-dir", str(folder / "empty"), "--agent-file", str(profile), "-p", prompt], env, None
    if client == "zcode":
        resources = Path("/Applications/ZCode.app/Contents/Resources")
        command = ["zcode"]
        if not shutil.which("zcode") and (resources / "glm/zcode.cjs").is_file():
            command = ["node", str(resources / "glm/zcode.cjs")]
            env["ZCODE_BUILTIN_PROVIDER_CONFIG_FILE"] = str(resources / "config/provider/zcode-builtin.json")
        return command + [
            "--mode", "guarded", "--no-color", "--disallowed-tools", NO_TOOLS, "-p", prompt,
        ], env, None
    raise Unavailable("unknown client")


def _final_text(client, out, allow_mcp=False):
    if client not in ("codex", "opencode"):
        return out.strip()
    texts = []
    for line in out.splitlines():
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            continue
        kind = event.get("type")
        item = event.get("item", {})
        if kind in ("error", "turn.failed"):
            raise Unavailable("provider or client error")
        if allow_mcp:
            allowed = ("axiomem_query", "axiomem_insert")
            codex_call = (item.get("type") == "mcp_tool_call" and item.get("server") == "memorybench"
                          and item.get("tool") in allowed)
            opencode_call = (kind in ("tool_use", "tool_call") and event.get("part", {}).get("tool") in
                             {"memorybench_" + tool for tool in allowed})
            if codex_call or opencode_call:
                # Only grade the reply *after* the last tool, never earlier
                # progress messages, arguments, or an intermediate diagnosis.
                texts.clear()
                continue
        if kind in ("tool_use", "tool_call") or item.get("type") in ("command_execution", "mcp_tool_call", "file_change"):
            raise Unavailable("unexpected external tool use")
        if client == "codex" and kind == "item.completed" and item.get("type") == "agent_message":
            texts.append(item["text"])
        if client == "opencode" and kind == "text":
            texts.append(event["part"]["text"])
    if not texts:
        raise Unavailable("no final response")
    # Codex may emit user-visible progress before the final answer when
    # calling tools. Only the last message is the requested structured reply.
    if client == "codex" and allow_mcp:
        return texts[-1].strip()
    return "".join(texts).strip()


def ask(client: str, prompt: str, timeout: int = 100, *, mcp=None) -> str:
    """Single fresh session. No implicit retries, raw logs or shell interpolation."""
    with tempfile.TemporaryDirectory(prefix="axiomem-synthetic-") as tmp:
        command, env, stdin = _command(client, prompt, Path(tmp), mcp)
        try:
            process = subprocess.Popen(
                command, cwd=tmp, env=env, text=True, encoding="utf-8",
                stdin=subprocess.PIPE if stdin else subprocess.DEVNULL,
                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, start_new_session=True,
            )
        except OSError as exc:
            raise Unavailable("client could not start") from exc
        try:
            output, _ = process.communicate(input=stdin, timeout=timeout)
        except subprocess.TimeoutExpired as exc:
            if os.name == "posix":
                try:
                    os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            else:
                process.kill()
            process.communicate()
            raise Unavailable("timeout") from exc
        if process.returncode:
            raise Unavailable("client exited without a successful response")
        return _final_text(client, output, allow_mcp=bool(mcp))
