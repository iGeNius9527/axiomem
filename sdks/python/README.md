# Axiomem Python SDK (`axiomem`)

Zero-dependency Python 3.9+ SDK for connecting any AI agent (OpenAI, Anthropic, DeepSeek, Qwen, LangGraph, custom loops, etc.) to a local **Axiomem (矩刻)** Rust + SQLite ontological memory store.

## Prerequisites

Build the `axiomem` Rust binary once:

```bash
cargo build --release
```

The SDK automatically locates `axiomem` via:
1. Explicit `binary_path=...` argument
2. `AXIOMEM_BIN` environment variable
3. `axiomem` on `PATH`
4. Repo-relative `target/release/axiomem` or `target/debug/axiomem`

## Quickstart

```python
from axiomem import AxiomemClient, ToolDispatcher, openai_tools

client = AxiomemClient("project.sqlite")
client.init(
    title="Model Handoff Demo",
    roster={"lead": "lead", "agent_a": "worker", "agent_b": "worker", "reviewer": "reviewer"},
)

lead = client.session("lead")
r = lead.insert_plan("p1", 0, [{"id": "spec", "goal": "Write API spec", "criteria": "Reviewed", "requires": []}])
lead.assign_task("a1", r["head"], "spec", "agent_a", "Initial owner")

# Expose Axiomem to any OpenAI-compatible agent loop
tools = openai_tools()
dispatcher = ToolDispatcher(client.session("agent_a"))
# result = dispatcher.dispatch(tool_call.name, tool_call.arguments)

# Human causal trace (read-only)
print(client.trace(format="full"))
```

## License

MIT — see the repository root `LICENSE`.
