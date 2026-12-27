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
    roster={"lead": "lead", "mei": "worker", "agent_a": "worker", "agent_b": "worker", "reviewer": "reviewer"},
    delegations={"agent_a": "lead", "agent_b": "mei"},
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

## Read a handoff with evidence

Use the current checkout's binary and Python package together. Run the [complete example](../../examples/python_agent_handoff.py) from the repository root with `PYTHONPATH=sdks/python/src AXIOMEM_BIN=target/release/axiomem python3 examples/python_agent_handoff.py`.

```python
from tempfile import TemporaryDirectory
from pathlib import Path
from axiomem import AxiomemClient

with TemporaryDirectory() as tmp:
    client = AxiomemClient(Path(tmp) / "demo.sqlite")
    client.demo("research")
    agent = client.session("next")
    packet = agent.search("labC corrected swapped columns", task="report", at=18, known=18)
    decision = packet["data"]["resume"]
    assert decision["next_action"] == "revalidate"
    assert decision["changes"][0]["changed_by"] == "fix"
    print(packet["data"]["rendered_context"])
    claim = agent.record("hyp", at=packet["at"], known=packet["known"])
    print(claim["data"]["assurance"]["primary"])
```

`task` limits text search to the task, usable direct inputs and active adopted findings with their evidence. Omit it for team-wide search. The default `budget=250` (range 1 to 8000) covers only `rendered_context`, estimated as `ceil(len(text) / 4)`. The decision survives an empty search. Use a fresh current read before writing and pass its `head` as `expected`.

## One session per participant

`client.session(actor)` starts a CLI process for each request. For repeated reads, `client.connect(actor)` keeps one local MCP process and its verified snapshot until the context exits. Bind the actor in trusted host code. Do not let model arguments choose accounts or database paths.

Use the `project.sqlite` created in Quickstart. Run this snippet from the same directory.

```python
from axiomem import AxiomemClient

client = AxiomemClient("project.sqlite")
with client.connect("agent_a") as worker, client.connect("reviewer", read_only=True) as observer:
    cursor = observer.sync()["data"]["cursor"]
    view = worker.resume("spec", brief=True)
    worker.insert_checkpoint("cp", view["head"], "spec", {}, "drafted", "verify", "API notes")
    page = observer.sync(cursor, limit=10)["data"]
    assert page["write_expected"] is None
    assert page["events"][0]["id"] == "cp"
    row = observer.audit("id:cp", principal="lead")["data"]["events"][0]
    assert row["identity"]["principal"] == "lead" and row["author"] == "agent_a"
    assert row["record"]["usable"] is False
    receipt = client.verify(anchor=cursor, replay=True, record="cp", content="API notes")
    assert receipt["record"]["matches"]
```

Store the new cursor after processing each page. Continue while `has_more` is true. Only writable sessions on the final page receive a numeric `write_expected`. A stale write requires a new decision. If the response was lost, recover with the same stable event ID and identical action. `call_log_dir=path` optionally records per-process metadata in a private existing directory.

## Evidence and history

Use [the example configuration](../../examples/configs/explicit-team.json) and the matching binary for a new format 3 project. Set `delegations={}` for an all-human team. A field declared in `fact_schema` belongs to a specific task and evidence slot.

- Supply `facts=` on positive `insert_evidence` and `amend_evidence` calls for declared slots. Replacements explicitly name the prior attestation.
- Check `resume(..., brief=True)["data"]` and inspect the original evidence. On `insert_checkpoint` and `insert_artifact` pass `required_inputs` as `inputs`, `required_basis` as `basis` and, for typed projects, `required_claims` as `claims`. Merge the corresponding fields from active adoptions actually used. Each original measurement stays keyed by the observed record even across a merge.
- `session.audit("fact:b_after_pct=51", at=12, known=14)` finds matching observations and claims at work step 12 revised with corrections through step 14. An observation can lose `usable_as_support` even after its parent record regains `usable`. `record` reads checkpoints or submissions. For other event IDs use `audit("id:evB")` or `audit("related:evB")`.
- `verify` checks the chain. `anchor=` compares a separately saved prefix. `replay=True` checks historical permissions and rules. `record=` plus `content=` compares exact bytes and returns current usability separately. No layer validates natural-language meaning.

See [the runnable handoff](../../examples/python_agent_handoff.py) for the full correction, historical audit and rejection sequence. Pass `--db NEW_FILE` to retain the synthetic store for inspection.

## License

MIT — see the repository root `LICENSE`.
