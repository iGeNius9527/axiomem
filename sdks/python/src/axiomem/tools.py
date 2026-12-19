"""Universal LLM tool definitions (OpenAI / Anthropic) and dispatcher."""

from __future__ import annotations

import json
from typing import Any, Dict, List, Mapping, Union

from .client import AgentSession, AxiomemError

_RAW_TOOLS: List[Dict[str, Any]] = [
    {
        "name": "axiomem_query",
        "description": (
            "Read ontological memory state from the local Axiomem store. Start with "
            "kind='board' or kind='contract', use kind='search' for token-budgeted hierarchical "
            "retrieval across active records, and inspect a specific task with kind='resume' (brief=true)."
        ),
        "schema": {
            "type": "object",
            "properties": {
                "kind": {
                    "type": "string",
                    "enum": ["contract", "board", "resume", "resume_brief", "record", "history", "trace", "search"],
                },
                "target": {"type": "string"},
                "brief": {
                    "type": "boolean",
                    "description": "When true with kind='resume', returns the compact causal projection (~10x fewer tokens).",
                },
                "budget": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 8000,
                    "default": 250,
                    "description": "Token budget for kind='search' adaptive Stage II expansion.",
                },
                "embedder": {
                    "type": "string",
                    "enum": ["tfidf", "dense", "hybrid"],
                    "default": "tfidf",
                    "description": "Embedding backend for kind='search' (default 'tfidf').",
                },
                "verbose_context": {
                    "type": "boolean",
                    "default": False,
                    "description": "When true with kind='search', renders verbose Maker's Mark metadata instead of compact format.",
                },
                "at": {"type": "integer", "minimum": 0},
                "known": {"type": "integer", "minimum": 0},
                "after": {"type": "integer", "minimum": 0, "default": 0},
                "limit": {"type": "integer", "minimum": 1, "maximum": 100, "default": 30},
            },
            "required": ["kind"],
            "additionalProperties": False,
        },
    },
    {
        "name": "axiomem_insert",
        "description": (
            "Insert new accountable memory into Axiomem (plan, checkpoint, submit, attest, cite, review). "
            "Requires a unique stable event_id and the exact live head sequence as expected."
        ),
        "schema": {
            "type": "object",
            "properties": {
                "event_id": {"type": "string"},
                "expected": {"type": "integer", "minimum": 0},
                "operation": {
                    "type": "string",
                    "enum": ["plan", "checkpoint", "submit", "attest", "cite", "review"],
                },
                "data": {"type": "object"},
            },
            "required": ["event_id", "expected", "operation", "data"],
            "additionalProperties": False,
        },
    },
    {
        "name": "axiomem_update",
        "description": (
            "Update task ownership, handoff lifecycle, or scoped cross-task adoption links "
            "(assign, takeover, offer, accept, cancel, adopt)."
        ),
        "schema": {
            "type": "object",
            "properties": {
                "event_id": {"type": "string"},
                "expected": {"type": "integer", "minimum": 0},
                "operation": {
                    "type": "string",
                    "enum": ["assign", "takeover", "offer", "accept", "cancel", "adopt"],
                },
                "data": {"type": "object"},
            },
            "required": ["event_id", "expected", "operation", "data"],
            "additionalProperties": False,
        },
    },
    {
        "name": "axiomem_amend",
        "description": (
            "Amend or retract prior accountable memory without erasing history "
            "(amend_attest, withdraw, revoke, retire, reopen)."
        ),
        "schema": {
            "type": "object",
            "properties": {
                "event_id": {"type": "string"},
                "expected": {"type": "integer", "minimum": 0},
                "operation": {
                    "type": "string",
                    "enum": ["amend_attest", "withdraw", "revoke", "retire", "reopen"],
                },
                "data": {"type": "object"},
            },
            "required": ["event_id", "expected", "operation", "data"],
            "additionalProperties": False,
        },
    },
]


def raw_tools() -> List[Dict[str, Any]]:
    """Returns provider-neutral tool specifications."""
    return json.loads(json.dumps(_RAW_TOOLS))


def openai_tools() -> List[Dict[str, Any]]:
    """Returns tool definitions formatted for OpenAI / DeepSeek / Qwen / LiteLLM."""
    return [
        {
            "type": "function",
            "function": {
                "name": t["name"],
                "description": t["description"],
                "parameters": t["schema"],
            },
        }
        for t in raw_tools()
    ]


def anthropic_tools() -> List[Dict[str, Any]]:
    """Returns tool definitions formatted for Anthropic Claude."""
    return [
        {
            "name": t["name"],
            "description": t["description"],
            "input_schema": t["schema"],
        }
        for t in raw_tools()
    ]


class ToolDispatcher:
    """Executes LLM tool calls against a host-bound :class:`AgentSession`."""

    def __init__(self, session: AgentSession) -> None:
        self.session = session

    def dispatch(self, tool_name: str, arguments: Union[str, Mapping[str, Any]]) -> Dict[str, Any]:
        if isinstance(arguments, str):
            args = json.loads(arguments)
        else:
            args = dict(arguments)
        if not isinstance(args, dict):
            raise AxiomemError("tool arguments must decode to a JSON object")

        if tool_name == "axiomem_query":
            raw_budget = args.get("budget")
            return self.session.query(
                kind=args["kind"],
                target=args.get("target"),
                at=args.get("at"),
                known=args.get("known"),
                after=int(args.get("after", 0)),
                limit=int(args.get("limit", 30)),
                brief=bool(args.get("brief", False)),
                budget=None if raw_budget is None else int(raw_budget),
                embedder=args.get("embedder"),
                verbose_context=bool(args.get("verbose_context", False)),
            )

        if tool_name == "axiomem_insert":
            return self.session._verb(
                "insert",
                args["event_id"],
                int(args["expected"]),
                args["operation"],
                args["data"],
            )

        if tool_name == "axiomem_update":
            return self.session._verb(
                "update",
                args["event_id"],
                int(args["expected"]),
                args["operation"],
                args["data"],
            )

        if tool_name == "axiomem_amend":
            return self.session._verb(
                "amend",
                args["event_id"],
                int(args["expected"]),
                args["operation"],
                args["data"],
            )

        raise AxiomemError(f"unknown tool '{tool_name}'")
