//! Universal LLM tool schemas and category-safe dispatcher for Axiomem agents.

use std::str::FromStr;

use axiomem_core::{require, AxiomemError};
use axiomem_retrieval::{EmbedderMode, RenderStyle};
use serde_json::{json, Value};

use crate::AgentSession;

/// Returns JSON Schema definitions for the 4 universal Axiomem Agent tools.
///
/// The 4 tools cleanly separate reading (`axiomem_query`), adding new facts
/// (`axiomem_insert`), shifting responsibility or scoped adoption links
/// (`axiomem_update`), and revising/retracting prior claims (`axiomem_amend`).
pub fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "axiomem_query",
            "description": "Read ontological memory state from the local Axiomem store. Start with kind='board' or kind='contract', use kind='search' for token-budgeted hierarchical retrieval across active records, and inspect a specific task with kind='resume' (brief=true) before writing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": {
                        "type": "string",
                        "enum": ["contract", "board", "resume", "resume_brief", "record", "history", "trace", "search"],
                        "description": "Projection view to query."
                    },
                    "target": {
                        "type": "string",
                        "description": "Task ID (for resume/resume_brief/history/trace), record ID (for record), or query text (for search)."
                    },
                    "brief": {
                        "type": "boolean",
                        "description": "When true with kind='resume', returns the compact causal projection (~10x fewer tokens)."
                    },
                    "budget": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 8000,
                        "default": 250,
                        "description": "Token budget for kind='search' adaptive Stage II expansion."
                    },
                    "embedder": {
                        "type": "string",
                        "enum": ["tfidf", "dense", "hybrid"],
                        "default": "tfidf",
                        "description": "Embedding backend for kind='search' (default 'tfidf')."
                    },
                    "verbose_context": {
                        "type": "boolean",
                        "default": false,
                        "description": "When true with kind='search', renders verbose Maker's Mark metadata instead of compact format."
                    },
                    "at": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Optional work horizon logical event sequence number."
                    },
                    "known": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Optional correction horizon logical event sequence number (>= at)."
                    },
                    "after": {
                        "type": "integer",
                        "minimum": 0,
                        "default": 0,
                        "description": "Pagination offset for kind='history'."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "default": 30,
                        "description": "Page size for kind='history'."
                    }
                },
                "required": ["kind"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "axiomem_insert",
            "description": "Insert new accountable memory into Axiomem (plan, checkpoint, submit, attest, cite, review). Requires a unique stable event_id and the exact live head sequence as expected.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "event_id": {
                        "type": "string",
                        "description": "Unique stable ID starting with an ASCII letter (reuse only for idempotent retries)."
                    },
                    "expected": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Current head sequence number read from board/resume."
                    },
                    "operation": {
                        "type": "string",
                        "enum": ["plan", "checkpoint", "submit", "attest", "cite", "review"]
                    },
                    "data": {
                        "type": "object",
                        "description": "Operation-specific JSON payload. For attest, replaces must be null (use axiomem_amend to correct prior evidence)."
                    }
                },
                "required": ["event_id", "expected", "operation", "data"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "axiomem_update",
            "description": "Update task ownership, handoff lifecycle, or scoped cross-task adoption links (assign, takeover, offer, accept, cancel, adopt).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "event_id": { "type": "string" },
                    "expected": { "type": "integer", "minimum": 0 },
                    "operation": {
                        "type": "string",
                        "enum": ["assign", "takeover", "offer", "accept", "cancel", "adopt"]
                    },
                    "data": {
                        "type": "object",
                        "description": "Operation payload. adopt takes {task, source_task, finding, purpose}."
                    }
                },
                "required": ["event_id", "expected", "operation", "data"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "axiomem_amend",
            "description": "Amend or retract prior accountable memory without erasing history (amend_attest, withdraw, revoke, retire, reopen).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "event_id": { "type": "string" },
                    "expected": { "type": "integer", "minimum": 0 },
                    "operation": {
                        "type": "string",
                        "enum": ["amend_attest", "withdraw", "revoke", "retire", "reopen"]
                    },
                    "data": {
                        "type": "object",
                        "description": "Operation payload. amend_attest requires a non-null 'replaces' field pointing to your prior active evidence ID."
                    }
                },
                "required": ["event_id", "expected", "operation", "data"],
                "additionalProperties": false
            }
        }),
    ]
}

/// Validates and dispatches one LLM tool call against a host-bound [`AgentSession`].
pub fn dispatch_tool_call(
    session: &mut AgentSession,
    tool_name: &str,
    arguments: Value,
) -> Result<Value, AxiomemError> {
    let args = arguments
        .as_object()
        .ok_or_else(|| AxiomemError::Rejected("tool arguments must be a JSON object".into()))?;

    match tool_name {
        "axiomem_query" => {
            let raw_kind = args
                .get("kind")
                .and_then(Value::as_str)
                .ok_or_else(|| AxiomemError::Rejected("missing string field 'kind'".into()))?;
            let brief = args.get("brief").and_then(Value::as_bool).unwrap_or(false);
            let kind = if brief && raw_kind == "resume" {
                "resume_brief"
            } else {
                raw_kind
            };
            let target = args.get("target").and_then(Value::as_str);
            let at = parse_opt_usize(args, "at")?;
            let known = parse_opt_usize(args, "known")?;
            if kind == "search" {
                let q = target.ok_or_else(|| {
                    AxiomemError::Rejected(
                        "missing string field 'target' (search query) for kind='search'".into(),
                    )
                })?;
                let budget = parse_opt_usize(args, "budget")?;
                let embedder_mode = match args.get("embedder") {
                    None | Some(Value::Null) => EmbedderMode::TfIdf,
                    Some(v) => {
                        let raw = v.as_str().ok_or_else(|| {
                            AxiomemError::Rejected(
                                "field 'embedder' must be a string ('tfidf', 'dense', or 'hybrid')"
                                    .into(),
                            )
                        })?;
                        EmbedderMode::from_str(raw).map_err(AxiomemError::Rejected)?
                    }
                };
                let verbose_context = match args.get("verbose_context") {
                    None | Some(Value::Null) => false,
                    Some(v) => v.as_bool().ok_or_else(|| {
                        AxiomemError::Rejected("field 'verbose_context' must be a boolean".into())
                    })?,
                };
                let render_style = if verbose_context {
                    RenderStyle::Verbose
                } else {
                    RenderStyle::Compact
                };
                return session.search_with_options(
                    q,
                    budget,
                    at,
                    known,
                    embedder_mode,
                    render_style,
                );
            }
            let after = parse_opt_usize(args, "after")?.unwrap_or(0);
            let limit = parse_opt_usize(args, "limit")?.unwrap_or(30);
            session.query(kind, target, at, known, after, limit)
        }
        "axiomem_insert" | "axiomem_update" | "axiomem_amend" => {
            let event_id = args
                .get("event_id")
                .and_then(Value::as_str)
                .ok_or_else(|| AxiomemError::Rejected("missing string field 'event_id'".into()))?;
            let expected = parse_opt_usize(args, "expected")?
                .ok_or_else(|| AxiomemError::Rejected("missing integer field 'expected'".into()))?;
            let op_in = args
                .get("operation")
                .and_then(Value::as_str)
                .ok_or_else(|| AxiomemError::Rejected("missing string field 'operation'".into()))?;
            let data = args
                .get("data")
                .cloned()
                .ok_or_else(|| AxiomemError::Rejected("missing object field 'data'".into()))?;

            let mapped_op = match tool_name {
                "axiomem_insert" => {
                    require(
                        matches!(
                            op_in,
                            "plan" | "checkpoint" | "submit" | "attest" | "cite" | "review"
                        ),
                        format!("operation '{op_in}' is not valid for axiomem_insert"),
                    )?;
                    if op_in == "attest" {
                        let repl = data.get("replaces").unwrap_or(&Value::Null);
                        require(
                            repl.is_null(),
                            "use axiomem_amend with operation='amend_attest' to replace prior evidence",
                        )?;
                    }
                    op_in
                }
                "axiomem_update" => {
                    require(
                        matches!(
                            op_in,
                            "assign" | "takeover" | "offer" | "accept" | "cancel" | "adopt"
                        ),
                        format!("operation '{op_in}' is not valid for axiomem_update"),
                    )?;
                    op_in
                }
                "axiomem_amend" => {
                    require(
                        matches!(
                            op_in,
                            "amend_attest" | "attest" | "withdraw" | "revoke" | "retire" | "reopen"
                        ),
                        format!("operation '{op_in}' is not valid for axiomem_amend"),
                    )?;
                    if op_in == "amend_attest" || op_in == "attest" {
                        let repl = data.get("replaces").unwrap_or(&Value::Null);
                        require(
                            repl.is_string(),
                            "amend_attest requires a non-null string 'replaces' evidence ID",
                        )?;
                        "attest"
                    } else {
                        op_in
                    }
                }
                _ => unreachable!(),
            };

            let receipt = session.write_raw(event_id, expected, mapped_op, data)?;
            Ok(serde_json::to_value(receipt)?)
        }
        other => Err(AxiomemError::Rejected(format!("unknown tool '{other}'"))),
    }
}

fn parse_opt_usize(
    obj: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<usize>, AxiomemError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .map(Some)
            .ok_or_else(|| {
                AxiomemError::Rejected(format!("field '{key}' must be a non-negative integer"))
            }),
    }
}
