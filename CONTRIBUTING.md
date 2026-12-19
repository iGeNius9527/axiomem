# Contributing to Axiomem (矩刻)

Thank you for contributing to Axiomem!

## Core Engineering Principles

1. **Ontology-first semantics**: Derive task usability, blockers, and conflict flags from declarative rules in `ontologies/*.ontology.json` — never scatter hidden ad-hoc state overrides across SDK or CLI layers.
2. **Preserve history**: Never mutate or delete past events in SQLite. Corrections belong in explicit `amend` events (`amend_attest`, `withdraw`, `revoke`, `retire`, `reopen`).
3. **Never weaken invariants**: Every change to rules or projection logic must keep the exhaustive invariant tests (`65,536` DAG checks + `1,940` domain assurance snapshots) at zero discrepancies.
4. **Honest boundaries**: Keep runtime trust boundaries explicit in docs and code (host-bound actor identity, single-team SQLite file).

## Local Development Workflow

```bash
# Format, lint, and test Rust workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release

# Test zero-dependency Python SDK (Python 3.9+)
PYTHONPATH=sdks/python/src python3 -B -m unittest discover -s sdks/python/tests -v
```

## Commit Message Convention

We follow [Conventional Commits](https://www.conventionalcommits.org/):

- `feat:` — new capability or public API
- `fix:` — bug fix or invariant correction
- `docs:` — documentation updates (keep English & Chinese READMEs aligned)
- `test:` — tests or exhaustive model checks
- `refactor:` — internal cleanup with unchanged behavior
- `ci:` — GitHub Actions or build workflow changes

## Repository Hygiene

Never commit `.sqlite`, `.db`, `target/`, `__pycache__/`, `.DS_Store`, API keys, or private conversation logs.
