//! Unlike the pre-labelled stream, exercise the TeamStore -> World -> index ->
//! tool JSON path. The oracle lists event IDs by hand from the demo scripts.
//! It must not call the eligibility helpers that are under test.

use std::collections::BTreeSet;

use axiomem_core::demo::{release_scenario, research_scenario, workflow_scenario};
use axiomem_core::TeamStore;
use axiomem_retrieval::{EmbedderMode, RenderStyle, RetrievalConfig, TeamMemoryIndex};
use tempfile::TempDir;

use crate::{BenchError, MetricValue, TrackOutput};

struct Case {
    task: &'static str,
    at: usize,
    known: usize,
    active: &'static [&'static str],
    query: &'static str,
    evidence: &'static str,
}

const WORKFLOW: &[Case] = &[
    Case {
        task: "metric",
        at: 11,
        known: 11,
        active: &["own-metric", "log1", "check1", "save1", "handoff1"],
        query: "Counted replay flags",
        evidence: "Counted 3 replay flags",
    },
    Case {
        task: "metric",
        at: 16,
        known: 16,
        active: &["accept1", "log1", "check1", "rate1", "check3"],
        query: "60% session-level arithmetic",
        evidence: "3 / 5 = 60%",
    },
    Case {
        task: "metric",
        at: 16,
        known: 20,
        active: &["accept1"],
        query: "Compute replay rate",
        evidence: "state=BLOCKED",
    },
    Case {
        task: "metric",
        at: 20,
        known: 20,
        active: &["accept1", "log2", "verify2"],
        query: "unique players replayed",
        evidence: "4 unique players",
    },
    Case {
        task: "metric",
        at: 22,
        known: 22,
        active: &["accept1", "log2", "verify2", "rate2", "verify3"],
        query: "50% across unique players",
        evidence: "2 / 4 = 50%",
    },
];

const RESEARCH: &[Case] = &[
    Case {
        task: "claim",
        at: 16,
        known: 16,
        active: &[
            "assign-claim",
            "hyp",
            "first",
            "alias",
            "copy1",
            "copy2",
            "replicate",
            "contrary",
        ],
        query: "labC refute",
        evidence: "result=refute",
    },
    Case {
        task: "claim",
        at: 16,
        known: 24,
        active: &["assign-claim", "hyp", "replicate", "removeA"],
        query: "sampleA retire",
        evidence: "retroactive retire",
    },
    Case {
        task: "report",
        at: 18,
        known: 18,
        active: &[
            "take",
            "hyp",
            "first",
            "alias",
            "copy1",
            "copy2",
            "replicate",
            "fix",
            "audit",
        ],
        query: "labC corrected swapped columns",
        evidence: "corrected swapped A/B columns",
    },
    Case {
        task: "report",
        at: 22,
        known: 22,
        active: &["take", "hyp", "replicate", "fix", "again"],
        query: "re-signed remaining cohorts",
        evidence: "remaining cohorts B and C",
    },
];

const RELEASE: &[Case] = &[
    Case {
        task: "ship",
        at: 20,
        known: 20,
        active: &["take"],
        query: "prepare release checklist",
        evidence: "state=BLOCKED",
    },
    Case {
        task: "ship",
        at: 26,
        known: 26,
        active: &["take", "v3", "u3", "i3", "ok3"],
        query: "v2 integration 1/8",
        evidence: "artifact=v3 slot=integration",
    },
    Case {
        task: "ship",
        at: 28,
        known: 28,
        active: &["take", "v3", "u3", "i3", "ok3", "sheet3", "list3"],
        query: "release checklist rounding 1/8",
        evidence: "1/8 = 13% verified",
    },
];

pub(super) fn run(out: &mut TrackOutput) -> Result<(), BenchError> {
    let dir = TempDir::new()?;
    let mut snapshots = 0;
    let mut exact = 0;
    let mut hits = 0;
    let mut budget_ok = 0;
    let mut searches = 0;
    let mut misses = Vec::new();
    let mut invalid_sets = Vec::new();
    let mut overflows = Vec::new();
    for (name, demo, actor, cases) in [
        ("workflow", workflow_scenario(), "yu", WORKFLOW),
        ("research", research_scenario(), "next", RESEARCH),
        ("release", release_scenario(), "next", RELEASE),
    ] {
        let db = dir.path().join(format!("{name}.sqlite"));
        demo.apply(&db, None)?;
        let store = TeamStore::open(db, actor)?;
        for case in cases {
            let (_, _, _, world) = store.project_world(Some(case.at), Some(case.known))?;
            let snapshot = format!("{name}/{}@{}/{}", case.task, case.at, case.known);
            let task_id = format!("task:{}", case.task);
            let expected: BTreeSet<_> = case
                .active
                .iter()
                .copied()
                .chain([task_id.as_str()])
                .collect();
            let mut lineage_ok = true;
            let mut ghost = false;
            let mut future = false;
            snapshots += 1;
            for mode in [
                EmbedderMode::TfIdf,
                EmbedderMode::Dense,
                EmbedderMode::Hybrid,
            ] {
                for style in [RenderStyle::Compact, RenderStyle::Verbose] {
                    let cfg = RetrievalConfig {
                        render_style: style,
                        ..Default::default()
                    };
                    let index = TeamMemoryIndex::for_task(&world, case.task, cfg, mode)?;
                    let eligible: BTreeSet<_> = index
                        .memory
                        .active_components()
                        .into_iter()
                        .map(|c| c.id.as_str())
                        .collect();
                    lineage_ok &= eligible == expected;
                    ghost |= !eligible.is_subset(&expected)
                        || index
                            .memory
                            .raw_entries
                            .values()
                            .any(|entry| entry.active && !expected.contains(entry.id.as_str()));
                    for budget in [1, 64, 250] {
                        let result = index.search(case.query, Some(budget));
                        let payload = result.to_compact_json();
                        let rendered = payload["rendered_context"].as_str();
                        searches += 1;
                        if rendered.is_some_and(|text| {
                            let actual = text.chars().count().div_ceil(4);
                            actual <= budget
                                && actual == result.estimated_tokens
                                && payload["estimated_tokens"] == actual
                                && text == result.rendered_context
                        }) {
                            budget_ok += 1;
                        } else {
                            overflows.push(format!("{snapshot} {mode}/{style}/{budget}"));
                        }
                        if budget == 250
                            && style == RenderStyle::Compact
                            && mode == EmbedderMode::TfIdf
                        {
                            if rendered.is_some_and(|text| text.contains(case.evidence)) {
                                hits += 1;
                            } else {
                                misses.push(snapshot.clone());
                            }
                        }
                        for (id, seq) in result
                            .selected_components
                            .iter()
                            .map(|c| (&c.id, c.seq))
                            .chain(result.expanded_entries.iter().map(|e| (&e.id, e.seq)))
                        {
                            ghost |= !expected.contains(id.as_str());
                            future |= seq > case.known
                                || (seq > case.at
                                    && !(id == "removeA" && expected.contains("removeA")));
                        }
                        if case.known > case.at {
                            future |= result.rendered_context.contains("corrected swapped")
                                || result.rendered_context.contains("withdrawn from study")
                                || result
                                    .rendered_context
                                    .contains("Deduplicated 4 unique players");
                        }
                    }
                }
            }
            if lineage_ok && !ghost && !future {
                exact += 1;
            } else {
                invalid_sets.push(snapshot);
            }
            out.gates.ghost_edges_after_retraction += usize::from(ghost);
            out.gates.future_horizon_leaks += usize::from(future);
        }
    }

    for (metric, passed, total, note) in [
        (
            "active_lineage", exact, snapshots,
            format!("Exact active sets after handoff, replacement, correction and reapproval. Mismatches: {invalid_sets:?}"),
        ),
        (
            "evidence_recall", hits, snapshots,
            format!("Required text in compact tool JSON with default TF-IDF and budget=250. Misses: {misses:?}"),
        ),
        (
            "budget_compliance", budget_ok, searches,
            format!("Rendered sizes match telemetry and fit 1, 64, 250 estimated tokens. Violations: {overflows:?}"),
        ),
    ] {
        out.metrics.push(MetricValue::ratio(
            format!("retrieval.team_context.{metric}"),
            "retrieval",
            "sqlite_team_scenarios",
            passed,
            total,
            note,
        ));
    }
    Ok(())
}
