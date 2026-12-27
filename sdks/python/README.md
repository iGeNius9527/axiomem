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

## Resume a subscription after a restart

Give every independent consumer a stable name and keep one host-owned state file per team. Using `project.sqlite` from Quickstart, the following subscriber processes one page at a time from the first event.

```python
from pathlib import Path
from axiomem import AxiomemClient
from axiomem.inbox import Inbox

client = AxiomemClient("project.sqlite")
with client.connect("reviewer", read_only=True) as observer:
    inbox = Inbox(observer, Path("delivery.sqlite"), "review-console")
    while True:
        page = inbox.poll(limit=10)["data"]
        if not page["events"]:
            break
        for event in page["events"]:
            print(event["seq"], event["id"], event["operation"])
        inbox.ack(page["cursor"])
        if not page["has_more"]:
            break
```

The state file stores account names, consumer names and cursors only. It never belongs in the team log. A new subscription starts at the beginning. `poll` binds the pending range before returning. An unconfirmed page comes back with the same events, changes and cursor even if a new limit is requested. The observed head and `has_more` can change. Confirm only after successful processing. An immediate duplicate confirmation returns `False`. An undelivered cursor or a divergent store is rejected.

Delivery is at least once. Deduplicate effects by store and event ID. Concurrent pollers sharing a name may see the same page. Re-poll on a position conflict. For each independent view of the same actor use a different consumer name. A page describes its own time horizon. Read current `resume` or `search` before taking any action.

The same private file works with `python3 -m axiomem.inbox DB ACTOR --state delivery.sqlite --consumer review-console`. Repeat with `--ack SEQ:HASH` to confirm the delivered page. The CLI always opens a read-only team session. Keep the state file in a trusted directory and outside model control.

## Inspect a private snapshot in a browser

Generate a standalone Chinese report using the same SDK and binary. From the repository root run

```bash
DB="$(mktemp -d)/demo.sqlite"
export PYTHONPATH=sdks/python/src AXIOMEM_BIN=target/release/axiomem
python3 examples/python_agent_handoff.py --db "$DB"
python3 -m axiomem.report "$DB" editor --replay --output "$DB.axiomem.html"
printf '%s\n' "$DB.axiomem.html"
```

Open the resulting file locally. Search `id:brief1`, `[#11]` or `fact:b_after_pct=51`. Compare what was usable before the correction with what remains usable after it. The file picker compares SHA-256 locally with the exact artifact named above it.

The exporter pins a read-only snapshot. `--known` defaults to the head, `--at` defaults to `known`. Pass `--anchor SEQ:HASH` for a previously saved cursor. `--replay` checks the entire store, including any events after a selected horizon. Omit it on large logs for faster exports. To generate a string, call `axiomem.report.generate_report(client, actor, at=12, known=14)`.

The unsigned snapshot is sensitive. It includes historical summaries, evidence, identifiers and digests. Record bodies are excluded. The output must be a new file. POSIX permissions are limited to the owner. Use `*.axiomem.html` to keep snapshots out of this repository by default.

## License

MIT — see the repository root `LICENSE`.
