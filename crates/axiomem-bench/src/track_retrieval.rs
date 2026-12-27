//! Track 6: Hierarchical retrieval (`xMemory` adaptation) over a high-correlation
//! 60-event multi-agent engineering & research collaboration stream.
//!
//! Evaluates:
//! 1. Fano-bounded grouping (`max_group_size = 12`) under near-duplicate chatter.
//! 2. Dynamic reassignment and non-destructive supersession detachment (`detach_superseded`).
//! 3. Multi-fact evidence coverage across `multi_hop`, `temporal`, `subtle_constraint`,
//!    and `conflict_update` queries, including Stage II segment expansion.
//! 4. Superseded-term isolation (`0` leaks; any leak increments `ghost_edges_after_retraction`).
//!
//! Also emits honest diagnostic ablations comparing active flat cosine Top-k vs.
//! static `xMemory` (no split/merge) vs. revisable `xMemory`.

mod team_context;

use std::fs;
use std::path::Path;

use axiomem_retrieval::{
    estimate_tokens, ComponentKind, ConfiguredEmbedder, CoverageUncertaintyEstimator, Embedder,
    EmbedderMode, HierarchicalMemory, HierarchyStats, MemoryComponent, RawEntry, RenderStyle,
    RetrievalConfig, RetrievalResult, Segment, TfIdfCharWordEmbedder,
};
use serde::{Deserialize, Serialize};

use crate::{round6, AblationComparison, BenchError, MetricValue, TrackOutput};

/// Default per-query token budget used for Track 6 and the correlated-stream comparison.
pub const STREAM_TOKEN_BUDGET: usize = 600;

/// Maximum Stage I backbone components so Stage II retains budget headroom for expansion.
pub const STREAM_MAX_BACKBONE_COMPONENTS: usize = 8;

/// Default flat Top-k cutoff for the baseline comparison at the same token budget.
pub const STREAM_FLAT_TOPK: usize = 8;

/// Minimum budget sweep grid used to estimate tokens needed for full evidence coverage.
const BUDGET_SWEEP: &[usize] = &[
    100, 150, 200, 250, 300, 400, 500, 600, 800, 1000, 1200, 1600, 2000,
];

#[derive(Debug, Clone, Deserialize)]
pub struct StreamDataset {
    pub benchmark_id: String,
    pub license: String,
    pub description: String,
    pub rolling_summary: String,
    pub segments: Vec<StreamSegment>,
    pub entries: Vec<StreamEntry>,
    pub queries: Vec<StreamQuery>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StreamSegment {
    pub id: String,
    pub title: String,
    pub owner: String,
    pub description: String,
    pub start_seq: usize,
    pub end_seq: usize,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StreamEntry {
    pub id: String,
    pub seq: usize,
    pub timestamp: String,
    pub topic: String,
    pub kind: String,
    pub actor: String,
    pub text: String,
    pub active: bool,
    pub superseded_by: Option<String>,
    #[serde(default)]
    pub segment_detail: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StreamQuery {
    pub id: String,
    pub category: String,
    pub question: String,
    pub required_evidence_units: Vec<String>,
    pub forbidden_stale_terms: Vec<String>,
    pub needs_segment_expansion: bool,
}

/// Structured per-query output for one arm on the correlated collaboration stream.
#[derive(Debug, Clone, Serialize)]
pub struct StreamArmQueryResult {
    pub id: String,
    pub category: String,
    pub needs_segment_expansion: bool,
    pub context: String,
    pub estimated_tokens: usize,
    pub covered_units: usize,
    pub total_units: usize,
    pub missing_units: Vec<String>,
    pub stale_leaks: Vec<String>,
    pub expanded_segments: usize,
    pub expanded_entries: usize,
    pub superseded_excluded_count: usize,
    pub stopped_reason: String,
}

/// Full deterministic multi-arm evaluation payload consumed by `prepare_public_eval.py`.
#[derive(Debug, Clone, Serialize)]
pub struct StreamEvalReport {
    pub benchmark_id: String,
    pub token_budget: usize,
    pub flat_topk: usize,
    pub rolling_summary: String,
    pub revisable_stats: HierarchyStats,
    pub static_stats: HierarchyStats,
    pub hybrid_stats: HierarchyStats,
    pub detached_superseded_count: usize,
    pub cache_sharding_active_count: usize,
    pub queries: Vec<StreamQueryMetadata>,
    pub arms: StreamEvalArms,
}

#[derive(Debug, Clone, Serialize)]
pub struct StreamQueryMetadata {
    pub id: String,
    pub category: String,
    pub question: String,
    pub required_evidence_units: Vec<String>,
    pub forbidden_stale_terms: Vec<String>,
    pub needs_segment_expansion: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct StreamEvalArms {
    pub flat_topk_unfiltered: Vec<StreamArmQueryResult>,
    pub flat_topk_active: Vec<StreamArmQueryResult>,
    pub rolling_summary: Vec<StreamArmQueryResult>,
    pub xmemory_static: Vec<StreamArmQueryResult>,
    pub xmemory_revisable: Vec<StreamArmQueryResult>,
    pub xmemory_hybrid_dense: Vec<StreamArmQueryResult>,
}

fn parse_kind(raw: &str) -> ComponentKind {
    match raw {
        "fact" => ComponentKind::Fact,
        "artifact" => ComponentKind::Artifact,
        "checkpoint" => ComponentKind::Checkpoint,
        "attestation" => ComponentKind::Attestation,
        "review" => ComponentKind::Review,
        "handoff" => ComponentKind::Handoff,
        "adoption" => ComponentKind::Adoption,
        "retirement" => ComponentKind::Retirement,
        "constraint" => ComponentKind::Constraint,
        _ => ComponentKind::Event,
    }
}

pub fn load_stream(datasets_dir: &Path) -> Result<StreamDataset, BenchError> {
    let path = datasets_dir.join("retrieval/correlated_collab_stream.json");
    let raw = fs::read_to_string(&path)?;
    Ok(serde_json::from_str(&raw)?)
}

fn populate_raw_and_segments(memory: &mut HierarchicalMemory, ds: &StreamDataset) {
    let mut seg_raw_ids: std::collections::BTreeMap<&str, Vec<String>> =
        std::collections::BTreeMap::new();
    for entry in &ds.entries {
        memory.add_raw_entry(RawEntry {
            id: entry.id.clone(),
            seq: entry.seq,
            timestamp: entry.timestamp.clone(),
            topic: entry.topic.clone(),
            text: entry.text.clone(),
            active: entry.active,
        });
        seg_raw_ids
            .entry(entry.topic.as_str())
            .or_default()
            .push(entry.id.clone());

        if let Some(detail) = &entry.segment_detail {
            let trimmed = detail.trim();
            if !trimmed.is_empty() {
                let detail_id = format!("{}-detail", entry.id);
                memory.add_raw_entry(RawEntry {
                    id: detail_id.clone(),
                    seq: entry.seq,
                    timestamp: entry.timestamp.clone(),
                    topic: entry.topic.clone(),
                    text: trimmed.to_string(),
                    active: entry.active,
                });
                seg_raw_ids
                    .entry(entry.topic.as_str())
                    .or_default()
                    .push(detail_id);
            }
        }
    }

    for seg in &ds.segments {
        let raw_entry_ids = seg_raw_ids.remove(seg.id.as_str()).unwrap_or_default();
        // Keep `seg.text` empty so Stage II expands specific active raw entries
        // (especially `segment_detail`) rather than shadowing them with topic blurbs.
        memory.add_segment(Segment {
            id: seg.id.clone(),
            topic: seg.id.clone(),
            start_seq: seg.start_seq,
            end_seq: seg.end_seq,
            raw_entry_ids,
            text: String::new(),
        });
    }
}

fn component_detail_ids(entry: &StreamEntry) -> Vec<String> {
    match &entry.segment_detail {
        Some(detail) if !detail.trim().is_empty() => vec![format!("{}-detail", entry.id)],
        _ => Vec::new(),
    }
}

fn search_hybrid(
    memory: &HierarchicalMemory,
    embedder: &ConfiguredEmbedder,
    query: &str,
    token_budget: usize,
) -> RetrievalResult {
    let (idf, default_idf) = embedder.idf_and_default();
    let uncertainty = CoverageUncertaintyEstimator::from_idf(idf, default_idf);
    memory.search_with(query, embedder, &uncertainty, Some(token_budget))
}

fn build_memories(
    ds: &StreamDataset,
) -> (
    HierarchicalMemory,
    HierarchicalMemory,
    HierarchicalMemory,
    ConfiguredEmbedder,
    usize,
) {
    let mut corpus: Vec<&str> = Vec::new();
    for entry in &ds.entries {
        corpus.push(entry.text.as_str());
        if entry.active {
            if let Some(detail) = &entry.segment_detail {
                let trimmed = detail.trim();
                if !trimmed.is_empty() {
                    corpus.push(trimmed);
                }
            }
        }
    }
    let embedder = TfIdfCharWordEmbedder::fit(&corpus);
    let hybrid_embedder = ConfiguredEmbedder::fit_mode(EmbedderMode::Hybrid, &corpus);

    // (a) Revisable xMemory hierarchy (TF-IDF, Compact): insert all entries, then detach every !active entry.
    let mut revisable = HierarchicalMemory::new(RetrievalConfig {
        default_token_budget: STREAM_TOKEN_BUDGET,
        max_backbone_components: STREAM_MAX_BACKBONE_COMPONENTS,
        render_style: RenderStyle::Compact,
        ..RetrievalConfig::default()
    });
    populate_raw_and_segments(&mut revisable, ds);
    revisable.set_embedder(embedder.clone());

    for entry in &ds.entries {
        let embedding = embedder.embed_text(&entry.text);
        revisable.insert_component(MemoryComponent {
            id: entry.id.clone(),
            seq: entry.seq,
            kind: parse_kind(&entry.kind),
            segment_id: entry.topic.clone(),
            maker: format!("{}#{}", entry.actor, entry.seq),
            text: entry.text.clone(),
            active: true,
            tags: vec![entry.topic.clone(), entry.kind.clone()],
            embedding,
            detail_entry_ids: component_detail_ids(entry),
        });
    }

    let mut detached = 0usize;
    for entry in &ds.entries {
        if !entry.active && revisable.detach_superseded(&entry.id) {
            detached += 1;
        }
    }

    // (b) Static ablation: same active entries, split & merge disabled.
    let mut static_mem = HierarchicalMemory::new(RetrievalConfig {
        default_token_budget: STREAM_TOKEN_BUDGET,
        max_backbone_components: STREAM_MAX_BACKBONE_COMPONENTS,
        render_style: RenderStyle::Compact,
        enable_split: false,
        enable_merge: false,
        ..RetrievalConfig::default()
    });
    populate_raw_and_segments(&mut static_mem, ds);
    static_mem.set_embedder(embedder.clone());

    for entry in ds.entries.iter().filter(|e| e.active) {
        let embedding = embedder.embed_text(&entry.text);
        static_mem.insert_component(MemoryComponent {
            id: entry.id.clone(),
            seq: entry.seq,
            kind: parse_kind(&entry.kind),
            segment_id: entry.topic.clone(),
            maker: format!("{}#{}", entry.actor, entry.seq),
            text: entry.text.clone(),
            active: true,
            tags: vec![entry.topic.clone(), entry.kind.clone()],
            embedding,
            detail_entry_ids: component_detail_ids(entry),
        });
    }

    // (c) Hybrid dense+sparse xMemory hierarchy (TF-IDF + SemanticHashDenseEmbedder, Compact).
    let mut hybrid_mem = HierarchicalMemory::new(RetrievalConfig {
        default_token_budget: STREAM_TOKEN_BUDGET,
        max_backbone_components: STREAM_MAX_BACKBONE_COMPONENTS,
        render_style: RenderStyle::Compact,
        ..RetrievalConfig::default()
    });
    populate_raw_and_segments(&mut hybrid_mem, ds);
    hybrid_mem.set_embedder(embedder.clone());
    hybrid_mem.set_configured_embedder(hybrid_embedder.clone());

    for entry in &ds.entries {
        let embedding = hybrid_embedder.embed(&entry.text);
        hybrid_mem.insert_component(MemoryComponent {
            id: entry.id.clone(),
            seq: entry.seq,
            kind: parse_kind(&entry.kind),
            segment_id: entry.topic.clone(),
            maker: format!("{}#{}", entry.actor, entry.seq),
            text: entry.text.clone(),
            active: true,
            tags: vec![entry.topic.clone(), entry.kind.clone()],
            embedding,
            detail_entry_ids: component_detail_ids(entry),
        });
    }
    for entry in &ds.entries {
        if !entry.active {
            hybrid_mem.detach_superseded(&entry.id);
        }
    }

    (revisable, static_mem, hybrid_mem, hybrid_embedder, detached)
}

fn evaluate_context(q: &StreamQuery, context: &str) -> (usize, Vec<String>, Vec<String>) {
    let lower = context.to_lowercase();
    let mut covered = 0usize;
    let mut missing = Vec::new();
    for unit in &q.required_evidence_units {
        if lower.contains(&unit.to_lowercase()) {
            covered += 1;
        } else {
            missing.push(unit.clone());
        }
    }
    let stale_leaks: Vec<String> = q
        .forbidden_stale_terms
        .iter()
        .filter(|term| lower.contains(&term.to_lowercase()))
        .cloned()
        .collect();
    (covered, missing, stale_leaks)
}

fn arm_result_from_retrieval(q: &StreamQuery, r: RetrievalResult) -> StreamArmQueryResult {
    let (covered, missing, stale_leaks) = evaluate_context(q, &r.rendered_context);
    StreamArmQueryResult {
        id: q.id.clone(),
        category: q.category.clone(),
        needs_segment_expansion: q.needs_segment_expansion,
        estimated_tokens: r.estimated_tokens,
        covered_units: covered,
        total_units: q.required_evidence_units.len(),
        missing_units: missing,
        stale_leaks,
        expanded_segments: r.expanded_segments.len(),
        expanded_entries: r.expanded_entries.len(),
        superseded_excluded_count: r.superseded_excluded_count,
        stopped_reason: r.stopped_reason.as_str().to_string(),
        context: r.rendered_context,
    }
}

fn avg_coverage_ratio(results: &[StreamArmQueryResult]) -> f64 {
    if results.is_empty() {
        return 0.0;
    }
    let sum: f64 = results
        .iter()
        .map(|r| {
            if r.total_units == 0 {
                1.0
            } else {
                r.covered_units as f64 / r.total_units as f64
            }
        })
        .sum();
    round6(sum / results.len() as f64)
}

fn min_tokens_for_full_coverage(
    q: &StreamQuery,
    mut retrieve_fn: impl FnMut(usize) -> RetrievalResult,
) -> usize {
    let mut last_tokens = 0usize;
    for &budget in BUDGET_SWEEP {
        let r = retrieve_fn(budget);
        last_tokens = r.estimated_tokens;
        let (covered, _, _) = evaluate_context(q, &r.rendered_context);
        if covered == q.required_evidence_units.len() {
            return r.estimated_tokens;
        }
    }
    // Cap penalty at max sweep budget when baseline cannot reach full coverage.
    last_tokens.max(*BUDGET_SWEEP.last().unwrap_or(&2000))
}

/// Evaluates all arms deterministically over `correlated_collab_stream.json`.
pub fn evaluate_stream(datasets_dir: &Path) -> Result<StreamEvalReport, BenchError> {
    let ds = load_stream(datasets_dir)?;
    let (revisable, static_mem, hybrid_mem, hybrid_embedder, detached_superseded_count) =
        build_memories(&ds);
    let cache_sharding_active_count = ds
        .entries
        .iter()
        .filter(|e| e.topic == "cache_sharding" && e.active)
        .count();

    let rolling_tokens = estimate_tokens(&ds.rolling_summary);

    let mut flat_unfiltered = Vec::with_capacity(ds.queries.len());
    let mut flat_active = Vec::with_capacity(ds.queries.len());
    let mut rolling_res = Vec::with_capacity(ds.queries.len());
    let mut static_res = Vec::with_capacity(ds.queries.len());
    let mut revisable_res = Vec::with_capacity(ds.queries.len());
    let mut hybrid_res = Vec::with_capacity(ds.queries.len());

    for q in &ds.queries {
        flat_unfiltered.push(arm_result_from_retrieval(
            q,
            revisable.flat_topk_retrieve_unfiltered(
                &q.question,
                STREAM_FLAT_TOPK,
                STREAM_TOKEN_BUDGET,
            ),
        ));
        flat_active.push(arm_result_from_retrieval(
            q,
            revisable.flat_topk_retrieve(&q.question, STREAM_FLAT_TOPK, STREAM_TOKEN_BUDGET),
        ));
        let (covered, missing, stale_leaks) = evaluate_context(q, &ds.rolling_summary);
        rolling_res.push(StreamArmQueryResult {
            id: q.id.clone(),
            category: q.category.clone(),
            needs_segment_expansion: q.needs_segment_expansion,
            context: ds.rolling_summary.clone(),
            estimated_tokens: rolling_tokens,
            covered_units: covered,
            total_units: q.required_evidence_units.len(),
            missing_units: missing,
            stale_leaks,
            expanded_segments: 0,
            expanded_entries: 0,
            superseded_excluded_count: 0,
            stopped_reason: "summary_compaction".to_string(),
        });
        static_res.push(arm_result_from_retrieval(
            q,
            static_mem.search(&q.question, Some(STREAM_TOKEN_BUDGET)),
        ));
        revisable_res.push(arm_result_from_retrieval(
            q,
            revisable.search(&q.question, Some(STREAM_TOKEN_BUDGET)),
        ));
        hybrid_res.push(arm_result_from_retrieval(
            q,
            search_hybrid(
                &hybrid_mem,
                &hybrid_embedder,
                &q.question,
                STREAM_TOKEN_BUDGET,
            ),
        ));
    }

    Ok(StreamEvalReport {
        benchmark_id: ds.benchmark_id,
        token_budget: STREAM_TOKEN_BUDGET,
        flat_topk: STREAM_FLAT_TOPK,
        rolling_summary: ds.rolling_summary,
        revisable_stats: revisable.stats(),
        static_stats: static_mem.stats(),
        hybrid_stats: hybrid_mem.stats(),
        detached_superseded_count,
        cache_sharding_active_count,
        queries: ds
            .queries
            .into_iter()
            .map(|q| StreamQueryMetadata {
                id: q.id,
                category: q.category,
                question: q.question,
                required_evidence_units: q.required_evidence_units,
                forbidden_stale_terms: q.forbidden_stale_terms,
                needs_segment_expansion: q.needs_segment_expansion,
            })
            .collect(),
        arms: StreamEvalArms {
            flat_topk_unfiltered: flat_unfiltered,
            flat_topk_active: flat_active,
            rolling_summary: rolling_res,
            xmemory_static: static_res,
            xmemory_revisable: revisable_res,
            xmemory_hybrid_dense: hybrid_res,
        },
    })
}

/// Runs Track 6 against `datasets_dir/retrieval/correlated_collab_stream.json`.
pub fn run(datasets_dir: &Path) -> Result<TrackOutput, BenchError> {
    let mut out = TrackOutput::default();
    let ds = load_stream(datasets_dir)?;
    let (revisable, static_mem, hybrid_mem, hybrid_embedder, detached_count) = build_memories(&ds);
    let rev_stats = revisable.stats();
    let sta_stats = static_mem.stats();
    let expected_superseded = ds.entries.iter().filter(|e| !e.active).count();

    // 1. Fano bound compliance (active groups with len <= max_group_size = 12).
    let active_groups = revisable.active_groups();
    let fano_ok = active_groups
        .iter()
        .filter(|g| g.component_ids.len() <= revisable.config.max_group_size)
        .count();
    let cache_sharding_active = ds
        .entries
        .iter()
        .filter(|e| e.topic == "cache_sharding" && e.active)
        .count();
    let cache_split_triggered = cache_sharding_active > revisable.config.max_group_size
        && rev_stats.dynamic_reassignments > 0
        && rev_stats.max_group_len <= revisable.config.max_group_size;
    out.metrics.push(MetricValue::ratio(
        "retrieval.xmemory_hierarchy.fano_bound_compliance",
        "retrieval",
        "correlated_collab_stream",
        if cache_split_triggered { fano_ok } else { 0 },
        active_groups.len().max(1),
        format!(
            "max_group_len={} <= {}, groups={} (static={}), cache_sharding_active={cache_sharding_active}",
            rev_stats.max_group_len,
            revisable.config.max_group_size,
            rev_stats.num_groups,
            sta_stats.num_groups
        ),
    ));

    // 2. Dynamic reassignment & supersession detachment.
    let reassigned_ok = rev_stats.dynamic_reassignments > 0
        && rev_stats.reassignment_ratio > 0.0
        && detached_count == expected_superseded
        && rev_stats.num_superseded_components == expected_superseded;
    out.metrics.push(MetricValue::ratio(
        "retrieval.xmemory_hierarchy.revisable_reassignment",
        "retrieval",
        "correlated_collab_stream",
        usize::from(reassigned_ok),
        1,
        format!(
            "dynamic_reassignments={}/{} (ratio={:.4}), detached_superseded={detached_count}/{expected_superseded}",
            rev_stats.dynamic_reassignments,
            rev_stats.total_insertions,
            rev_stats.reassignment_ratio
        ),
    ));

    // 3. Multi-fact recall & 4. Superseded isolation across all 12 queries.
    let mut flat_unfiltered_res = Vec::with_capacity(ds.queries.len());
    let mut flat_active_res = Vec::with_capacity(ds.queries.len());
    let mut static_res = Vec::with_capacity(ds.queries.len());
    let mut revisable_res = Vec::with_capacity(ds.queries.len());

    let mut total_units = 0usize;
    let mut passed_units = 0usize;
    let mut clean_queries = 0usize;
    let mut expansion_queries_total = 0usize;
    let mut expansion_queries_expanded = 0usize;
    let mut flat_unfiltered_leaks = 0usize;
    let mut flat_active_tok_sum = 0usize;
    let mut xmem_tok_sum = 0usize;
    let mut hybrid_units_passed = 0usize;
    let mut hybrid_leaks = 0usize;

    for q in &ds.queries {
        let fu = arm_result_from_retrieval(
            q,
            revisable.flat_topk_retrieve_unfiltered(
                &q.question,
                STREAM_FLAT_TOPK,
                STREAM_TOKEN_BUDGET,
            ),
        );
        if !fu.stale_leaks.is_empty() {
            flat_unfiltered_leaks += 1;
        }
        flat_unfiltered_res.push(fu);

        let fa = arm_result_from_retrieval(
            q,
            revisable.flat_topk_retrieve(&q.question, STREAM_FLAT_TOPK, STREAM_TOKEN_BUDGET),
        );
        flat_active_res.push(fa);

        let st =
            arm_result_from_retrieval(q, static_mem.search(&q.question, Some(STREAM_TOKEN_BUDGET)));
        static_res.push(st);

        let rv =
            arm_result_from_retrieval(q, revisable.search(&q.question, Some(STREAM_TOKEN_BUDGET)));
        total_units += rv.total_units;
        passed_units += rv.covered_units;
        if q.needs_segment_expansion {
            expansion_queries_total += 1;
            if rv.expanded_segments > 0 || rv.expanded_entries > 0 {
                expansion_queries_expanded += 1;
            }
        }
        if rv.stale_leaks.is_empty() {
            clean_queries += 1;
        } else {
            out.gates.ghost_edges_after_retraction += rv.stale_leaks.len();
        }
        revisable_res.push(rv);

        let hy = arm_result_from_retrieval(
            q,
            search_hybrid(
                &hybrid_mem,
                &hybrid_embedder,
                &q.question,
                STREAM_TOKEN_BUDGET,
            ),
        );
        hybrid_units_passed += hy.covered_units;
        if !hy.stale_leaks.is_empty() {
            hybrid_leaks += hy.stale_leaks.len();
            out.gates.ghost_edges_after_retraction += hy.stale_leaks.len();
        }

        flat_active_tok_sum +=
            min_tokens_for_full_coverage(q, |b| revisable.flat_topk_retrieve(&q.question, 60, b));
        xmem_tok_sum += min_tokens_for_full_coverage(q, |b| revisable.search(&q.question, Some(b)));
    }

    let recall_passed = if expansion_queries_expanded == expansion_queries_total {
        passed_units
    } else {
        passed_units.saturating_sub(expansion_queries_total - expansion_queries_expanded)
    };
    out.metrics.push(MetricValue::ratio(
        "retrieval.xmemory_hierarchy.multi_fact_recall",
        "retrieval",
        "correlated_collab_stream",
        recall_passed,
        total_units,
        format!(
            "tfidf_units={passed_units}/{total_units}, hybrid_units={hybrid_units_passed}/{total_units}, hybrid_leaks={hybrid_leaks}, stage2_expanded={expansion_queries_expanded}/{expansion_queries_total}, budget={STREAM_TOKEN_BUDGET}"
        ),
    ));

    out.metrics.push(MetricValue::ratio(
        "retrieval.xmemory_hierarchy.superseded_isolation",
        "retrieval",
        "correlated_collab_stream",
        clean_queries,
        ds.queries.len(),
        format!(
            "xmemory_leaks={}, flat_unfiltered_leaked_queries={flat_unfiltered_leaks}/{}",
            ds.queries.len() - clean_queries,
            ds.queries.len()
        ),
    ));

    // Diagnostic ablations (honest measured values).
    let flat_active_cov = avg_coverage_ratio(&flat_active_res);
    let rev_cov = avg_coverage_ratio(&revisable_res);
    let sta_cov = avg_coverage_ratio(&static_res);

    out.ablations.push(AblationComparison {
        id: "retrieval_flat_vs_decoupled_f1".into(),
        dataset: "correlated_collab_stream".into(),
        baseline_label: "flat_topk_active_recall".into(),
        baseline_value: flat_active_cov,
        axiomem_label: "xmemory_revisable_recall".into(),
        axiomem_value: rev_cov,
        unit: "evidence_recall".into(),
        note: format!(
            "Mean required-evidence-unit recall across 12 queries at budget={STREAM_TOKEN_BUDGET} (flat unfiltered leaked stale terms on {flat_unfiltered_leaks}/12 queries)"
        ),
    });

    out.ablations.push(AblationComparison {
        id: "retrieval_static_vs_revisable_f1".into(),
        dataset: "correlated_collab_stream".into(),
        baseline_label: "xmemory_static_obj".into(),
        baseline_value: round6(sta_stats.objective_score as f64),
        axiomem_label: "xmemory_revisable_obj".into(),
        axiomem_value: round6(rev_stats.objective_score as f64),
        unit: "eq1_objective".into(),
        note: format!(
            "Eq.(1) hierarchy score (static max_group={}, recall={sta_cov:.4} vs revisable max_group={}, recall={rev_cov:.4})",
            sta_stats.max_group_len, rev_stats.max_group_len
        ),
    });

    let n_q = ds.queries.len().max(1) as f64;
    out.ablations.push(AblationComparison {
        id: "retrieval_coverage_token_cost".into(),
        dataset: "correlated_collab_stream".into(),
        baseline_label: "flat_topk_active_est_tokens".into(),
        baseline_value: round6(flat_active_tok_sum as f64 / n_q),
        axiomem_label: "xmemory_revisable_est_tokens".into(),
        axiomem_value: round6(xmem_tok_sum as f64 / n_q),
        unit: "tokens".into(),
        note: "Mean est. tokens (chars/4) required across budget sweep to achieve full evidence-unit coverage (capped at 2000 when unreachable)".into(),
    });

    team_context::run(&mut out)?;
    Ok(out)
}
