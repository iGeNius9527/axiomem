use std::path::PathBuf;

use axiomem_bench::{compare_with_baseline, render_report, run_all_benchmarks};

fn datasets_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../benchmarks/datasets")
}

#[test]
fn full_benchmark_suite_passes_all_hard_gates_and_pinpoints_regressions() {
    let dir = datasets_dir();
    let report = run_all_benchmarks(&dir).unwrap();

    assert_eq!(report.datasets_verified, 18);
    assert_eq!(report.datasets_total, 18);
    assert!(
        report.safety_gates.all_zero(),
        "expected all safety gates to be zero: {:?}",
        report.safety_gates
    );
    assert_eq!(report.metrics.len(), 43);
    let observations = report
        .metrics
        .iter()
        .find(|m| m.id == "invariants.team.qualified_observations")
        .unwrap();
    assert_eq!((observations.passed, observations.total), (3888, 3888));
    for (name, total) in [
        ("active_lineage", 12),
        ("evidence_recall", 12),
        ("budget_compliance", 216),
    ] {
        let metric = report
            .metrics
            .iter()
            .find(|m| m.id == format!("retrieval.team_context.{name}"))
            .unwrap();
        assert_eq!(
            (metric.passed, metric.total),
            (total, total),
            "{}",
            metric.note
        );
    }
    for m in &report.metrics {
        assert!(
            (m.score - 1.0).abs() < 1e-6,
            "expected metric {} to be 1.0, got {} ({}/{})",
            m.id,
            m.score,
            m.passed,
            m.total
        );
    }
    assert!(report.overall_quality_score >= 0.999);

    // Self-comparison shows 0 regressions, 0 improvements
    let self_diff = compare_with_baseline(&report, &report);
    assert!(self_diff.regressed.is_empty());
    assert!(self_diff.improved.is_empty());
    assert!(!self_diff.should_fail(true));

    // Added metrics have no prior score to compare with.
    let mut previous = report.clone();
    previous.metrics.retain(|m| {
        !matches!(
            m.dataset.as_str(),
            "sqlite_team_scenarios" | "team_observation_states"
        )
    });
    let added = compare_with_baseline(&previous, &report);
    assert_eq!(added.unchanged_count, 39);
    assert_eq!(added.added.len(), 4);
    let rendered = render_report(&report, Some(&added));
    assert_eq!(rendered.matches("+ NEW").count(), 4);
    assert!(rendered
        .lines()
        .filter(|line| line.contains("retrieval.team_context."))
        .all(|line| line.ends_with("+ NEW")));

    // Simulate a concrete regression in PyCOMPSs + an ambiguous statement admission
    let mut degraded = report.clone();
    degraded.safety_gates.ambiguous_statements_admitted = 1;
    let target = degraded
        .metrics
        .iter_mut()
        .find(|m| m.id == "provenance.pycompss_matrix.action_io_f1")
        .expect("pycompss metric must exist");
    target.score = 0.8;
    target.passed = 8;

    let diff = compare_with_baseline(&report, &degraded);
    assert!(!diff.hard_gates_passed);
    assert!(diff.should_fail(true));
    assert_eq!(diff.regressed.len(), 1);
    assert_eq!(
        diff.regressed[0].id,
        "provenance.pycompss_matrix.action_io_f1"
    );
    assert!((diff.regressed[0].delta - (-0.2)).abs() < 1e-6);

    // Rendered diff names the exact regressed metric
    let text = render_report(&degraded, Some(&diff));
    assert!(text.contains("▼ REGRESSIONS:"));
    assert!(text.contains("provenance.pycompss_matrix.action_io_f1"));

    // Simulate removing a baseline metric — must also be flagged as regression
    let mut dropped = report.clone();
    dropped
        .metrics
        .retain(|m| m.id != "ontology.w3c_prov_o.inverse_symmetry_f1");
    let drop_diff = compare_with_baseline(&report, &dropped);
    assert_eq!(drop_diff.regressed.len(), 1);
    assert_eq!(
        drop_diff.regressed[0].id,
        "ontology.w3c_prov_o.inverse_symmetry_f1"
    );
    assert_eq!(drop_diff.regressed[0].current_passed, "MISSING");
}
