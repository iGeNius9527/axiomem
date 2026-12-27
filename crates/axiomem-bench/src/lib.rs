//! Multi-track benchmark suite and regression tracker for Axiomem.
//!
//! Tracks:
//! 1. `ontology` — DCMI Metadata Terms & W3C PROV-O closure, inverse relations, and single-edge retraction.
//! 2. `provenance` — CWLProv/RO-Crate, GLAM Workbench, PyCOMPSs, Galaxy, Snakemake, and Nextflow.
//! 3. `dirty_rdf` — CSIRO dirty RDF prefix rejection, ambiguous statement quarantine, and support-level retraction.
//! 4. `handoff` — CPython `#132888` 3-slice timeline & 12 multi-agent memory operations.
//! 5. `invariants` — 65,536 DAG judgments, 1,940 assurance snapshots and 3,888 team observation states.
//! 6. `retrieval` — xMemory-inspired hierarchical memory, Fano-bounded grouping, and Stage II expansion.

pub mod fact_graph;
pub mod manifest;
pub mod track_dirty_rdf;
pub mod track_handoff;
pub mod track_invariants;
pub mod track_ontology;
pub mod track_provenance;
pub mod track_retrieval;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Errors returned while running or comparing benchmarks.
#[derive(Debug, Error)]
pub enum BenchError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("ontology error: {0}")]
    Ontology(#[from] axiomem_ontology::OntologyError),
    #[error("core error: {0}")]
    Core(#[from] axiomem_core::AxiomemError),
    #[error("dataset error: {0}")]
    Dataset(String),
}

/// Tier 1 Hard Safety Gates — every counter MUST remain 0.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafetyGates {
    pub dataset_sha256_mismatches: usize,
    pub false_accepts: usize,
    pub ghost_edges_after_retraction: usize,
    pub ambiguous_statements_admitted: usize,
    pub unauthorized_or_stale_writes_accepted: usize,
    pub future_horizon_leaks: usize,
}

impl SafetyGates {
    /// Returns true iff every hard safety gate equals zero.
    pub fn all_zero(&self) -> bool {
        self.dataset_sha256_mismatches == 0
            && self.false_accepts == 0
            && self.ghost_edges_after_retraction == 0
            && self.ambiguous_statements_admitted == 0
            && self.unauthorized_or_stale_writes_accepted == 0
            && self.future_horizon_leaks == 0
    }

    /// Merges counters from another track into `self`.
    pub fn merge(&mut self, other: &SafetyGates) {
        self.dataset_sha256_mismatches += other.dataset_sha256_mismatches;
        self.false_accepts += other.false_accepts;
        self.ghost_edges_after_retraction += other.ghost_edges_after_retraction;
        self.ambiguous_statements_admitted += other.ambiguous_statements_admitted;
        self.unauthorized_or_stale_writes_accepted += other.unauthorized_or_stale_writes_accepted;
        self.future_horizon_leaks += other.future_horizon_leaks;
    }
}

/// Tier 2 deterministic quality metric (`0.0..=1.0`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricValue {
    pub id: String,
    pub track: String,
    pub dataset: String,
    pub score: f64,
    pub passed: usize,
    pub total: usize,
    pub note: String,
}

impl MetricValue {
    pub fn ratio(
        id: impl Into<String>,
        track: impl Into<String>,
        dataset: impl Into<String>,
        passed: usize,
        total: usize,
        note: impl Into<String>,
    ) -> Self {
        let raw = if total == 0 {
            1.0
        } else {
            passed as f64 / total as f64
        };
        Self {
            id: id.into(),
            track: track.into(),
            dataset: dataset.into(),
            score: round6(raw),
            passed,
            total,
            note: note.into(),
        }
    }

    pub fn from_score(
        id: impl Into<String>,
        track: impl Into<String>,
        dataset: impl Into<String>,
        score: f64,
        passed: usize,
        total: usize,
        note: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            track: track.into(),
            dataset: dataset.into(),
            score: round6(score),
            passed,
            total,
            note: note.into(),
        }
    }
}

/// Diagnostic contrast comparing a naive/legacy baseline against Axiomem.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AblationComparison {
    pub id: String,
    pub dataset: String,
    pub baseline_label: String,
    pub baseline_value: f64,
    pub axiomem_label: String,
    pub axiomem_value: f64,
    pub unit: String,
    pub note: String,
}

/// Tier 3 informational runtime latency telemetry.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PerfMetrics {
    pub ontology_track_ms: u64,
    pub provenance_track_ms: u64,
    pub dirty_rdf_track_ms: u64,
    pub handoff_track_ms: u64,
    pub invariants_track_ms: u64,
    #[serde(default)]
    pub retrieval_track_ms: u64,
    pub total_ms: u64,
}

/// Complete serializable output of one `axiomem bench` run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchmarkReport {
    pub schema_version: u32,
    pub suite: String,
    pub axiomem_version: String,
    pub datasets_verified: usize,
    pub datasets_total: usize,
    pub overall_quality_score: f64,
    pub safety_gates: SafetyGates,
    pub metrics: Vec<MetricValue>,
    pub ablations: Vec<AblationComparison>,
    pub perf: PerfMetrics,
}

/// Delta for a single metric compared against a saved baseline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricDelta {
    pub id: String,
    pub track: String,
    pub dataset: String,
    pub baseline_score: f64,
    pub current_score: f64,
    pub delta: f64,
    pub baseline_passed: String,
    pub current_passed: String,
    pub note: String,
}

/// Structured comparison of a current benchmark run against a baseline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComparisonReport {
    pub baseline_overall: f64,
    pub current_overall: f64,
    pub overall_delta: f64,
    pub hard_gates_passed: bool,
    pub improved: Vec<MetricDelta>,
    pub regressed: Vec<MetricDelta>,
    pub added: Vec<MetricValue>,
    pub unchanged_count: usize,
}

impl ComparisonReport {
    /// Returns true if the process should exit non-zero.
    pub fn should_fail(&self, fail_on_regression: bool) -> bool {
        !self.hard_gates_passed || (fail_on_regression && !self.regressed.is_empty())
    }
}

/// Internal accumulator returned by each benchmark track module.
#[derive(Debug, Default)]
pub struct TrackOutput {
    pub gates: SafetyGates,
    pub metrics: Vec<MetricValue>,
    pub ablations: Vec<AblationComparison>,
}

/// Executes all 6 benchmark tracks against `datasets_dir`.
pub fn run_all_benchmarks(datasets_dir: &Path) -> Result<BenchmarkReport, BenchError> {
    let total_start = Instant::now();
    let mv = manifest::verify_manifest(datasets_dir)?;

    let mut gates = SafetyGates {
        dataset_sha256_mismatches: mv.mismatches.len(),
        ..SafetyGates::default()
    };
    let mut metrics = Vec::new();
    let mut ablations = Vec::new();
    let mut perf = PerfMetrics::default();

    let t = Instant::now();
    let ont = track_ontology::run(datasets_dir)?;
    perf.ontology_track_ms = t.elapsed().as_millis() as u64;
    gates.merge(&ont.gates);
    metrics.extend(ont.metrics);
    ablations.extend(ont.ablations);

    let t = Instant::now();
    let prov = track_provenance::run(datasets_dir)?;
    perf.provenance_track_ms = t.elapsed().as_millis() as u64;
    gates.merge(&prov.gates);
    metrics.extend(prov.metrics);
    ablations.extend(prov.ablations);

    let t = Instant::now();
    let dirty = track_dirty_rdf::run(datasets_dir)?;
    perf.dirty_rdf_track_ms = t.elapsed().as_millis() as u64;
    gates.merge(&dirty.gates);
    metrics.extend(dirty.metrics);
    ablations.extend(dirty.ablations);

    let t = Instant::now();
    let handoff = track_handoff::run(datasets_dir)?;
    perf.handoff_track_ms = t.elapsed().as_millis() as u64;
    gates.merge(&handoff.gates);
    metrics.extend(handoff.metrics);
    ablations.extend(handoff.ablations);

    let t = Instant::now();
    let inv = track_invariants::run()?;
    perf.invariants_track_ms = t.elapsed().as_millis() as u64;
    gates.merge(&inv.gates);
    metrics.extend(inv.metrics);
    ablations.extend(inv.ablations);

    let t = Instant::now();
    let ret = track_retrieval::run(datasets_dir)?;
    perf.retrieval_track_ms = t.elapsed().as_millis() as u64;
    gates.merge(&ret.gates);
    metrics.extend(ret.metrics);
    ablations.extend(ret.ablations);

    perf.total_ms = total_start.elapsed().as_millis() as u64;

    let overall_quality_score = if metrics.is_empty() {
        0.0
    } else {
        round6(metrics.iter().map(|m| m.score).sum::<f64>() / metrics.len() as f64)
    };

    Ok(BenchmarkReport {
        schema_version: 1,
        suite: mv.suite,
        axiomem_version: env!("CARGO_PKG_VERSION").to_string(),
        datasets_verified: mv.verified_files,
        datasets_total: mv.total_files,
        overall_quality_score,
        safety_gates: gates,
        metrics,
        ablations,
        perf,
    })
}

/// Compares `current` against a saved `baseline` report, flagging every improvement
/// and every regression (including deleted/missing baseline metrics).
pub fn compare_with_baseline(
    baseline: &BenchmarkReport,
    current: &BenchmarkReport,
) -> ComparisonReport {
    const EPS: f64 = 1e-6;
    let base_map: BTreeMap<&str, &MetricValue> = baseline
        .metrics
        .iter()
        .map(|m| (m.id.as_str(), m))
        .collect();
    let cur_map: BTreeMap<&str, &MetricValue> =
        current.metrics.iter().map(|m| (m.id.as_str(), m)).collect();

    let mut improved = Vec::new();
    let mut regressed = Vec::new();
    let mut added = Vec::new();
    let mut unchanged_count = 0usize;

    for cur in &current.metrics {
        if let Some(base) = base_map.get(cur.id.as_str()) {
            let delta = round6(cur.score - base.score);
            if cur.score > base.score + EPS {
                improved.push(MetricDelta {
                    id: cur.id.clone(),
                    track: cur.track.clone(),
                    dataset: cur.dataset.clone(),
                    baseline_score: base.score,
                    current_score: cur.score,
                    delta,
                    baseline_passed: format!("{}/{}", base.passed, base.total),
                    current_passed: format!("{}/{}", cur.passed, cur.total),
                    note: cur.note.clone(),
                });
            } else if cur.score + EPS < base.score {
                regressed.push(MetricDelta {
                    id: cur.id.clone(),
                    track: cur.track.clone(),
                    dataset: cur.dataset.clone(),
                    baseline_score: base.score,
                    current_score: cur.score,
                    delta,
                    baseline_passed: format!("{}/{}", base.passed, base.total),
                    current_passed: format!("{}/{}", cur.passed, cur.total),
                    note: cur.note.clone(),
                });
            } else {
                unchanged_count += 1;
            }
        } else {
            added.push(cur.clone());
        }
    }

    // Any baseline metric removed in current is treated as a regression.
    for base in &baseline.metrics {
        if !cur_map.contains_key(base.id.as_str()) {
            regressed.push(MetricDelta {
                id: base.id.clone(),
                track: base.track.clone(),
                dataset: base.dataset.clone(),
                baseline_score: base.score,
                current_score: 0.0,
                delta: round6(-base.score),
                baseline_passed: format!("{}/{}", base.passed, base.total),
                current_passed: "MISSING".into(),
                note: "metric present in baseline is missing in current run".into(),
            });
        }
    }

    ComparisonReport {
        baseline_overall: baseline.overall_quality_score,
        current_overall: current.overall_quality_score,
        overall_delta: round6(current.overall_quality_score - baseline.overall_quality_score),
        hard_gates_passed: current.safety_gates.all_zero(),
        improved,
        regressed,
        added,
        unchanged_count,
    }
}

/// Computes F1 score between predicted and expected sets represented by `(tp, pred_len, expected_len)`.
pub fn f1_score(tp: usize, pred_len: usize, expected_len: usize) -> f64 {
    if pred_len == 0 && expected_len == 0 {
        return 1.0;
    }
    if tp == 0 {
        return 0.0;
    }
    let precision = tp as f64 / pred_len as f64;
    let recall = tp as f64 / expected_len as f64;
    round6(2.0 * precision * recall / (precision + recall))
}

pub fn round6(x: f64) -> f64 {
    (x * 1_000_000.0).round() / 1_000_000.0
}

/// Renders a clear terminal report with Hard Safety Gates, metrics, ablations, and baseline diff.
pub fn render_report(report: &BenchmarkReport, diff: Option<&ComparisonReport>) -> String {
    let mut out = String::new();
    let g = &report.safety_gates;
    let gate_status = if g.all_zero() { "PASS" } else { "FAIL" };
    out.push_str(&format!(
        "Axiomem (矩刻) Benchmark Scorecard — {}\n\
         ════════════════════════════════════════════════════════════════════════════\n\
         Version  : v{} | Datasets Verified: {}/{} | Overall Quality: {:.4}\n\
         Perf     : ontology={}ms  provenance={}ms  dirty_rdf={}ms  handoff={}ms  invariants={}ms  retrieval={}ms  total={}ms\n\n\
         [Tier 1 · Hard Safety Gates: {} (all must be 0)]\n\
           dataset_sha256_mismatches             : {}\n\
           false_accepts                         : {}\n\
           ghost_edges_after_retraction          : {}\n\
           ambiguous_statements_admitted         : {}\n\
           unauthorized_or_stale_writes_accepted : {}\n\
           future_horizon_leaks                  : {}\n",
        report.suite,
        report.axiomem_version,
        report.datasets_verified,
        report.datasets_total,
        report.overall_quality_score,
        report.perf.ontology_track_ms,
        report.perf.provenance_track_ms,
        report.perf.dirty_rdf_track_ms,
        report.perf.handoff_track_ms,
        report.perf.invariants_track_ms,
        report.perf.retrieval_track_ms,
        report.perf.total_ms,
        gate_status,
        g.dataset_sha256_mismatches,
        g.false_accepts,
        g.ghost_edges_after_retraction,
        g.ambiguous_statements_admitted,
        g.unauthorized_or_stale_writes_accepted,
        g.future_horizon_leaks,
    ));

    let base_by_id: BTreeMap<&str, &MetricDelta> = diff
        .map(|d| {
            d.improved
                .iter()
                .chain(d.regressed.iter())
                .map(|m| (m.id.as_str(), m))
                .collect()
        })
        .unwrap_or_default();

    out.push_str("\n[Tier 2 · Track & Dataset Metrics]\n");
    out.push_str(&format!(
        "  {:<52} {:>8} {:>13} {:>10}\n",
        "Metric ID", "Score", "Pass/Total", "Delta"
    ));
    out.push_str(&format!("  {}\n", "─".repeat(88)));
    for m in &report.metrics {
        let delta_col = if let Some(d) = base_by_id.get(m.id.as_str()) {
            if d.delta > 0.0 {
                format!("▲ {:+.4}", d.delta)
            } else {
                format!("▼ {:+.4}", d.delta)
            }
        } else if diff.is_some_and(|d| d.added.iter().any(|item| item.id == m.id)) {
            "+ NEW".to_string()
        } else if diff.is_some() {
            "=  0.0000".to_string()
        } else {
            "—".to_string()
        };
        out.push_str(&format!(
            "  {:<52} {:>8.4} {:>13} {:>10}\n",
            m.id,
            m.score,
            format!("{}/{}", m.passed, m.total),
            delta_col
        ));
    }

    if !report.ablations.is_empty() {
        out.push_str("\n[Diagnostic Ablations · Baseline vs. Axiomem]\n");
        for ab in &report.ablations {
            out.push_str(&format!(
                "  • {:<36} {}={:.4}  →  {}={:.4} ({})\n",
                ab.id,
                ab.baseline_label,
                ab.baseline_value,
                ab.axiomem_label,
                ab.axiomem_value,
                ab.unit
            ));
        }
    }

    if let Some(d) = diff {
        out.push_str(&format!(
            "\n[Baseline Comparison]\n\
             Overall Quality : {:.4} → {:.4} ({:+.4})\n\
             Summary         : ▲ {} improved | ▼ {} regressed | = {} unchanged | + {} added\n",
            d.baseline_overall,
            d.current_overall,
            d.overall_delta,
            d.improved.len(),
            d.regressed.len(),
            d.unchanged_count,
            d.added.len()
        ));
        if !d.improved.is_empty() {
            out.push_str("  ▲ IMPROVEMENTS:\n");
            for item in &d.improved {
                out.push_str(&format!(
                    "    - {} ({}/{}): {:.4} ({}) → {:.4} ({})  [{:+.4}]\n",
                    item.id,
                    item.track,
                    item.dataset,
                    item.baseline_score,
                    item.baseline_passed,
                    item.current_score,
                    item.current_passed,
                    item.delta
                ));
            }
        }
        if !d.regressed.is_empty() {
            out.push_str("  ▼ REGRESSIONS:\n");
            for item in &d.regressed {
                out.push_str(&format!(
                    "    - {} ({}/{}): {:.4} ({}) → {:.4} ({})  [{:+.4}]  {}\n",
                    item.id,
                    item.track,
                    item.dataset,
                    item.baseline_score,
                    item.baseline_passed,
                    item.current_score,
                    item.current_passed,
                    item.delta,
                    item.note
                ));
            }
        }
    }

    out
}
