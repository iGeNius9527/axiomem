//! Two-stage adaptive retrieval adapted from xMemory Eq. (4)–(5).
//!
//! - **Stage I (`select_backbone`)**: Retrieves candidate active groups/components,
//!   expands via group kNN links, and greedily selects complementary groups and
//!   active components maximizing Eq. (4) diversity-aware coverage plus normalized
//!   query relevance.
//! - **Stage II (`adaptive_expand`)**: Iteratively evaluates linked segments and
//!   active raw entries using a pluggable [`UncertaintyEstimator`], admitting
//!   evidence only while marginal uncertainty reduction exceeds
//!   `config.min_uncertainty_reduction` and total tokens stay within budget.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::embed::{build_idf, tokenize, Embedder, SparseVec};
use crate::hierarchy::{ComponentKind, HierarchicalMemory, HierarchyStats};

const GRAPH_EDGE_MIN_SIM: f32 = 0.15;

/// Deterministic character-based token estimate (`ceil(chars / 4)`).
pub fn estimate_tokens(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.chars().count().div_ceil(4)
    }
}

/// Pluggable estimator returning normalized residual uncertainty in `[0.0, 1.0]`.
///
/// Users can swap in log-probability, entropy, or LLM-judge estimators without
/// changing the hierarchical memory store or Stage II stopping loop.
pub trait UncertaintyEstimator: Send + Sync {
    fn uncertainty(&self, query: &str, context_texts: &[&str]) -> f32;
}

/// Pure-Rust deterministic uncertainty estimator based on IDF-weighted query
/// term and entity-token coverage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoverageUncertaintyEstimator {
    idf: BTreeMap<String, f32>,
    default_idf: f32,
}

impl Default for CoverageUncertaintyEstimator {
    fn default() -> Self {
        Self::new()
    }
}

impl CoverageUncertaintyEstimator {
    /// Creates an estimator with uniform (`1.0`) term weights.
    pub fn new() -> Self {
        Self {
            idf: BTreeMap::new(),
            default_idf: 1.0,
        }
    }

    /// Creates an estimator using an explicit IDF table.
    pub fn from_idf(idf: BTreeMap<String, f32>, default_idf: f32) -> Self {
        Self { idf, default_idf }
    }

    /// Fits term IDF weights directly over a corpus slice.
    pub fn from_corpus(texts: &[&str]) -> Self {
        if texts.is_empty() {
            return Self::new();
        }
        let idf = build_idf(texts);
        let default_idf = (texts.len() as f32 + 1.0).ln() + 1.0;
        Self { idf, default_idf }
    }

    fn term_weight(&self, term: &str) -> f32 {
        let base = self.idf.get(term).copied().unwrap_or(self.default_idf);
        let is_entity_like = term
            .chars()
            .any(|c| c.is_ascii_digit() || matches!(c, '_' | '/' | '-' | '#' | ':'));
        if is_entity_like {
            base * 1.25
        } else {
            base
        }
    }
}

impl UncertaintyEstimator for CoverageUncertaintyEstimator {
    fn uncertainty(&self, query: &str, context_texts: &[&str]) -> f32 {
        let query_terms: BTreeSet<String> = tokenize(query).into_iter().collect();
        if query_terms.is_empty() {
            return 0.0;
        }
        let mut covered: BTreeSet<String> = BTreeSet::new();
        for text in context_texts {
            for tok in tokenize(text) {
                covered.insert(tok);
            }
        }
        let mut total = 0.0f32;
        let mut uncovered = 0.0f32;
        for term in &query_terms {
            let w = self.term_weight(term);
            total += w;
            if !covered.contains(term) {
                uncovered += w;
            }
        }
        if total <= 0.0 {
            0.0
        } else {
            (uncovered / total).clamp(0.0, 1.0)
        }
    }
}

/// Reason why Stage II adaptive evidence expansion stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    NoCandidates,
    FullyCovered,
    UncertaintyBelowThreshold,
    TokenBudgetExhausted,
}

impl StopReason {
    pub fn as_str(self) -> &'static str {
        match self {
            StopReason::NoCandidates => "no_candidates",
            StopReason::FullyCovered => "fully_covered",
            StopReason::UncertaintyBelowThreshold => "uncertainty_below_threshold",
            StopReason::TokenBudgetExhausted => "token_budget_exhausted",
        }
    }
}

/// Selected semantic group summary from Stage I.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievedGroup {
    pub id: String,
    pub label: String,
    pub score: f32,
    pub member_count: usize,
}

/// Selected active component from Stage I (with `#seq` Maker's Mark pointer).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievedComponent {
    pub id: String,
    pub seq: usize,
    pub kind: ComponentKind,
    pub segment_id: String,
    pub maker: String,
    pub group_id: String,
    pub text: String,
    pub tags: Vec<String>,
    pub score: f32,
}

/// Stage II expanded segment excerpt admitted for positive uncertainty reduction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExpandedSegment {
    pub id: String,
    pub topic: String,
    pub start_seq: usize,
    pub end_seq: usize,
    pub text: String,
    pub delta_uncertainty: f32,
    pub estimated_tokens: usize,
}

/// Stage II expanded raw entry admitted for positive uncertainty reduction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExpandedEntry {
    pub id: String,
    pub seq: usize,
    pub topic: String,
    pub text: String,
    pub delta_uncertainty: f32,
    pub estimated_tokens: usize,
}

/// Full structured output returned by Stage I/II or flat baseline retrieval.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalResult {
    pub query: String,
    pub selected_groups: Vec<RetrievedGroup>,
    pub selected_components: Vec<RetrievedComponent>,
    pub expanded_segments: Vec<ExpandedSegment>,
    pub expanded_entries: Vec<ExpandedEntry>,
    pub rendered_context: String,
    pub estimated_tokens: usize,
    pub uncertainty_before: f32,
    pub uncertainty_after: f32,
    pub stopped_reason: StopReason,
    pub stats: HierarchyStats,
    pub superseded_excluded_count: usize,
}

impl RetrievalResult {
    /// Formats selected components and expanded evidence with `[#seq]` Maker's Marks.
    pub fn render_context(&self) -> String {
        let mut lines = Vec::new();
        for c in &self.selected_components {
            let tag_suffix = if c.tags.is_empty() {
                String::new()
            } else {
                format!(" tags=[{}]", c.tags.join(","))
            };
            lines.push(format!(
                "[#{}] ({}, id={}, by={}, seg={}{}) {}",
                c.seq, c.kind, c.id, c.maker, c.segment_id, tag_suffix, c.text
            ));
        }
        for s in &self.expanded_segments {
            lines.push(format!(
                "[seg {} #{}..#{}] {}",
                s.topic, s.start_seq, s.end_seq, s.text
            ));
        }
        for e in &self.expanded_entries {
            lines.push(format!("[raw #{} {}] {}", e.seq, e.topic, e.text));
        }
        lines.join("\n")
    }

    /// Produces a compact JSON view suitable for tool responses and telemetry.
    pub fn to_compact_json(&self) -> Value {
        json!({
            "query": self.query,
            "groups": self.selected_groups.iter().map(|g| json!({
                "id": g.id,
                "label": g.label,
                "score": g.score,
                "member_count": g.member_count,
            })).collect::<Vec<_>>(),
            "components": self.selected_components.iter().map(|c| json!({
                "id": c.id,
                "seq": c.seq,
                "kind": c.kind,
                "maker": c.maker,
                "segment_id": c.segment_id,
                "group_id": c.group_id,
                "score": c.score,
                "tags": c.tags,
            })).collect::<Vec<_>>(),
            "expanded_segments": self.expanded_segments.iter().map(|s| json!({
                "id": s.id,
                "topic": s.topic,
                "start_seq": s.start_seq,
                "end_seq": s.end_seq,
                "delta_uncertainty": s.delta_uncertainty,
                "estimated_tokens": s.estimated_tokens,
            })).collect::<Vec<_>>(),
            "expanded_entries": self.expanded_entries.iter().map(|e| json!({
                "id": e.id,
                "seq": e.seq,
                "topic": e.topic,
                "delta_uncertainty": e.delta_uncertainty,
                "estimated_tokens": e.estimated_tokens,
            })).collect::<Vec<_>>(),
            "estimated_tokens": self.estimated_tokens,
            "uncertainty_before": self.uncertainty_before,
            "uncertainty_after": self.uncertainty_after,
            "stopped_reason": self.stopped_reason,
            "superseded_excluded_count": self.superseded_excluded_count,
            "stats": {
                "num_groups": self.stats.num_groups,
                "num_active_components": self.stats.num_active_components,
                "num_superseded_components": self.stats.num_superseded_components,
                "max_group_len": self.stats.max_group_len,
                "avg_group_len": self.stats.avg_group_len,
                "sparsity_score": self.stats.sparsity_score,
                "sem_score": self.stats.sem_score,
                "objective_score": self.stats.objective_score,
                "reassignment_ratio": self.stats.reassignment_ratio,
            },
        })
    }
}

enum ExpansionCandidate {
    Segment {
        id: String,
        topic: String,
        start_seq: usize,
        end_seq: usize,
        text: String,
        tokens: usize,
    },
    Entry {
        id: String,
        seq: usize,
        topic: String,
        text: String,
        tokens: usize,
    },
}

impl ExpansionCandidate {
    fn id(&self) -> &str {
        match self {
            ExpansionCandidate::Segment { id, .. } | ExpansionCandidate::Entry { id, .. } => id,
        }
    }

    fn text(&self) -> &str {
        match self {
            ExpansionCandidate::Segment { text, .. } | ExpansionCandidate::Entry { text, .. } => {
                text
            }
        }
    }

    fn tokens(&self) -> usize {
        match self {
            ExpansionCandidate::Segment { tokens, .. }
            | ExpansionCandidate::Entry { tokens, .. } => *tokens,
        }
    }
}

impl HierarchicalMemory {
    /// Runs two-stage xMemory retrieval using the internal TF-IDF embedder and
    /// [`CoverageUncertaintyEstimator`].
    pub fn search(&self, query: &str, token_budget: Option<usize>) -> RetrievalResult {
        let embedder = self.embedder();
        let uncertainty =
            CoverageUncertaintyEstimator::from_idf(embedder.idf().clone(), embedder.default_idf());
        self.search_with(query, embedder, &uncertainty, token_budget)
    }

    /// Runs two-stage xMemory retrieval with pluggable embedder and uncertainty estimator.
    pub fn search_with(
        &self,
        query: &str,
        embedder: &dyn Embedder,
        uncertainty: &dyn UncertaintyEstimator,
        token_budget: Option<usize>,
    ) -> RetrievalResult {
        let budget = token_budget.unwrap_or(self.config.default_token_budget);
        let query_vec = embedder.embed(query);
        let superseded_excluded_count = self.count_matching_superseded(&query_vec);
        let (selected_groups, selected_components) = self.select_backbone(&query_vec);
        let (expanded_segments, expanded_entries, u_before, u_after, stopped_reason) =
            self.adaptive_expand(query, &selected_components, uncertainty, budget);

        let mut result = RetrievalResult {
            query: query.to_string(),
            selected_groups,
            selected_components,
            expanded_segments,
            expanded_entries,
            rendered_context: String::new(),
            estimated_tokens: 0,
            uncertainty_before: u_before,
            uncertainty_after: u_after,
            stopped_reason,
            stats: self.stats(),
            superseded_excluded_count,
        };
        result.rendered_context = result.render_context();
        result.estimated_tokens = estimate_tokens(&result.rendered_context);
        result
    }

    /// Stage I (xMemory Eq. 4): selects complementary active groups and active components.
    pub fn select_backbone(
        &self,
        query_vec: &SparseVec,
    ) -> (Vec<RetrievedGroup>, Vec<RetrievedComponent>) {
        if query_vec.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let active_groups = self.active_groups();
        if active_groups.is_empty() {
            return (Vec::new(), Vec::new());
        }

        // Gather top candidate groups by centroid similarity and by top matching components.
        let mut group_sims: Vec<(String, f32)> = active_groups
            .iter()
            .map(|g| (g.id.clone(), query_vec.cosine(&g.centroid)))
            .collect();
        group_sims.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let mut comp_sims: Vec<(String, f32)> = self
            .components
            .values()
            .filter(|c| c.active)
            .map(|c| (c.id.clone(), query_vec.cosine(&c.embedding)))
            .collect();
        comp_sims.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let mut cand_group_ids: BTreeSet<String> = BTreeSet::new();
        for (gid, sim) in group_sims.iter().take(self.config.candidate_pool_size) {
            if *sim > 0.0 {
                cand_group_ids.insert(gid.clone());
            }
        }
        for (cid, sim) in comp_sims.iter().take(self.config.candidate_pool_size) {
            if *sim > 0.0 {
                if let Some(gid) = self.component_group_id(cid) {
                    cand_group_ids.insert(gid.to_string());
                }
            }
        }

        // Expand candidate pool via group kNN links.
        let initial_gids: Vec<String> = cand_group_ids.iter().cloned().collect();
        for gid in initial_gids {
            if let Some(g) = self.groups.get(&gid) {
                for (nid, _) in &g.knn_neighbors {
                    if self
                        .groups
                        .get(nid)
                        .is_some_and(|n| !n.component_ids.is_empty())
                    {
                        cand_group_ids.insert(nid.clone());
                    }
                }
            }
        }

        if cand_group_ids.is_empty() {
            return (Vec::new(), Vec::new());
        }

        let g_ids: Vec<String> = cand_group_ids.into_iter().collect();
        let g_raw_sims: Vec<f32> = g_ids
            .iter()
            .map(|id| query_vec.cosine(&self.groups[id].centroid).max(0.0))
            .collect();
        let g_vecs: Vec<&SparseVec> = g_ids.iter().map(|id| &self.groups[id].centroid).collect();
        let g_neighbors: Vec<Vec<(usize, f32)>> = g_ids
            .iter()
            .enumerate()
            .map(|(i, gid)| {
                let id_to_idx: BTreeMap<&str, usize> = g_ids
                    .iter()
                    .enumerate()
                    .map(|(idx, id)| (id.as_str(), idx))
                    .collect();
                let mut edges = Vec::new();
                for (nid, sim) in &self.groups[gid].knn_neighbors {
                    if let Some(&j) = id_to_idx.get(nid.as_str()) {
                        if j != i && *sim >= GRAPH_EDGE_MIN_SIM {
                            edges.push((j, *sim));
                        }
                    }
                }
                edges
            })
            .collect();

        let chosen_group_indices = greedy_eq4_select(
            &g_ids,
            &g_raw_sims,
            &g_vecs,
            Some(&g_neighbors),
            self.config.max_backbone_groups,
        );

        let selected_groups: Vec<RetrievedGroup> = chosen_group_indices
            .into_iter()
            .map(|idx| {
                let g = &self.groups[&g_ids[idx]];
                RetrievedGroup {
                    id: g.id.clone(),
                    label: g.label.clone(),
                    score: g_raw_sims[idx],
                    member_count: g.component_ids.len(),
                }
            })
            .collect();

        // Refine to active components strictly inside selected groups.
        let mut cand_comp_ids = Vec::new();
        let mut seen_cids = BTreeSet::new();
        for g in &selected_groups {
            for cid in &self.groups[&g.id].component_ids {
                if self.components.get(cid).is_some_and(|c| c.active)
                    && seen_cids.insert(cid.clone())
                {
                    cand_comp_ids.push(cid.clone());
                }
            }
        }
        cand_comp_ids.sort();
        if cand_comp_ids.is_empty() {
            return (selected_groups, Vec::new());
        }

        let mut c_raw_sims: Vec<f32> = cand_comp_ids
            .iter()
            .map(|cid| query_vec.cosine(&self.components[cid].embedding).max(0.0))
            .collect();
        if c_raw_sims.iter().any(|&s| s > 0.0) {
            let mut filtered_ids = Vec::new();
            let mut filtered_sims = Vec::new();
            for (cid, sim) in cand_comp_ids.into_iter().zip(c_raw_sims) {
                if sim > 0.0 {
                    filtered_ids.push(cid);
                    filtered_sims.push(sim);
                }
            }
            cand_comp_ids = filtered_ids;
            c_raw_sims = filtered_sims;
        }
        let c_vecs: Vec<&SparseVec> = cand_comp_ids
            .iter()
            .map(|cid| &self.components[cid].embedding)
            .collect();

        let chosen_comp_indices = greedy_eq4_select(
            &cand_comp_ids,
            &c_raw_sims,
            &c_vecs,
            None,
            self.config.max_backbone_components,
        );

        let selected_components: Vec<RetrievedComponent> = chosen_comp_indices
            .into_iter()
            .map(|idx| {
                let c = &self.components[&cand_comp_ids[idx]];
                RetrievedComponent {
                    id: c.id.clone(),
                    seq: c.seq,
                    kind: c.kind,
                    segment_id: c.segment_id.clone(),
                    maker: c.maker.clone(),
                    group_id: self.component_group_id(&c.id).unwrap_or("").to_string(),
                    text: c.text.clone(),
                    tags: c.tags.clone(),
                    score: c_raw_sims[idx],
                }
            })
            .collect();

        (selected_groups, selected_components)
    }

    /// Stage II (xMemory Eq. 5): greedily expands linked segments and active raw
    /// entries only while marginal uncertainty reduction exceeds threshold and
    /// total estimated tokens remain within `token_budget`.
    pub fn adaptive_expand(
        &self,
        query: &str,
        selected_components: &[RetrievedComponent],
        uncertainty: &dyn UncertaintyEstimator,
        token_budget: usize,
    ) -> (
        Vec<ExpandedSegment>,
        Vec<ExpandedEntry>,
        f32,
        f32,
        StopReason,
    ) {
        let mut context_texts: Vec<String> =
            selected_components.iter().map(|c| c.text.clone()).collect();
        let mut used_tokens: usize = selected_components
            .iter()
            .map(|c| {
                let tag_suffix = if c.tags.is_empty() {
                    String::new()
                } else {
                    format!(" tags=[{}]", c.tags.join(","))
                };
                let rendered = format!(
                    "[#{}] ({}, id={}, by={}, seg={}{}) {}",
                    c.seq, c.kind, c.id, c.maker, c.segment_id, tag_suffix, c.text
                );
                estimate_tokens(&rendered) + 1
            })
            .sum();

        let ref_view: Vec<&str> = context_texts.iter().map(String::as_str).collect();
        let u_before = uncertainty.uncertainty(query, &ref_view);
        let mut current_u = u_before;

        // Gather deduplicated segment and active raw-entry candidates linked to selected components.
        let linked_segments: BTreeSet<&str> = selected_components
            .iter()
            .map(|c| c.segment_id.as_str())
            .filter(|sid| !sid.is_empty())
            .collect();
        let mut seen_texts: BTreeSet<&str> =
            selected_components.iter().map(|c| c.text.trim()).collect();

        let mut remaining: Vec<ExpansionCandidate> = Vec::new();
        let mut candidate_entry_ids: BTreeSet<String> = BTreeSet::new();

        for seg_id in linked_segments {
            let Some(seg) = self.segments.get(seg_id) else {
                continue;
            };
            let trimmed = seg.text.trim();
            if !trimmed.is_empty() && seen_texts.insert(trimmed) {
                let rendered = format!(
                    "[seg {} #{}..#{}] {}",
                    seg.topic, seg.start_seq, seg.end_seq, seg.text
                );
                remaining.push(ExpansionCandidate::Segment {
                    id: seg.id.clone(),
                    topic: seg.topic.clone(),
                    start_seq: seg.start_seq,
                    end_seq: seg.end_seq,
                    text: seg.text.clone(),
                    tokens: estimate_tokens(&rendered) + 1,
                });
            }
            for eid in &seg.raw_entry_ids {
                candidate_entry_ids.insert(eid.clone());
            }
        }

        for eid in candidate_entry_ids {
            let Some(entry) = self.raw_entries.get(&eid) else {
                continue;
            };
            if !entry.active {
                continue;
            }
            let trimmed = entry.text.trim();
            if !trimmed.is_empty() && seen_texts.insert(trimmed) {
                let rendered = format!("[raw #{} {}] {}", entry.seq, entry.topic, entry.text);
                remaining.push(ExpansionCandidate::Entry {
                    id: entry.id.clone(),
                    seq: entry.seq,
                    topic: entry.topic.clone(),
                    text: entry.text.clone(),
                    tokens: estimate_tokens(&rendered) + 1,
                });
            }
        }

        let mut expanded_segments = Vec::new();
        let mut expanded_entries = Vec::new();
        let min_delta = self.config.min_uncertainty_reduction;
        let stop_reason;

        loop {
            if current_u <= 1e-6 {
                stop_reason = StopReason::FullyCovered;
                break;
            }
            if remaining.is_empty() {
                stop_reason = StopReason::NoCandidates;
                break;
            }

            let mut any_above_threshold = false;
            let mut best_fit: Option<(usize, f32, usize)> = None;

            for (idx, cand) in remaining.iter().enumerate() {
                let mut probe: Vec<&str> = context_texts.iter().map(String::as_str).collect();
                probe.push(cand.text());
                let next_u = uncertainty.uncertainty(query, &probe);
                let delta = current_u - next_u;
                if delta <= min_delta {
                    continue;
                }
                any_above_threshold = true;
                let cost = cand.tokens();
                if used_tokens + cost > token_budget {
                    continue;
                }
                let replace = match best_fit {
                    None => true,
                    Some((best_idx, best_delta, best_cost)) => {
                        if (delta - best_delta).abs() > 1e-6 {
                            delta > best_delta
                        } else if cost != best_cost {
                            cost < best_cost
                        } else {
                            cand.id() < remaining[best_idx].id()
                        }
                    }
                };
                if replace {
                    best_fit = Some((idx, delta, cost));
                }
            }

            if !any_above_threshold {
                stop_reason = StopReason::UncertaintyBelowThreshold;
                break;
            }
            let Some((best_idx, best_delta, best_cost)) = best_fit else {
                stop_reason = StopReason::TokenBudgetExhausted;
                break;
            };

            let chosen = remaining.remove(best_idx);
            context_texts.push(chosen.text().to_string());
            used_tokens += best_cost;
            current_u = (current_u - best_delta).max(0.0);

            match chosen {
                ExpansionCandidate::Segment {
                    id,
                    topic,
                    start_seq,
                    end_seq,
                    text,
                    tokens,
                } => {
                    expanded_segments.push(ExpandedSegment {
                        id,
                        topic,
                        start_seq,
                        end_seq,
                        text,
                        delta_uncertainty: best_delta,
                        estimated_tokens: tokens.saturating_sub(1),
                    });
                }
                ExpansionCandidate::Entry {
                    id,
                    seq,
                    topic,
                    text,
                    tokens,
                } => {
                    expanded_entries.push(ExpandedEntry {
                        id,
                        seq,
                        topic,
                        text,
                        delta_uncertainty: best_delta,
                        estimated_tokens: tokens.saturating_sub(1),
                    });
                }
            }
        }

        (
            expanded_segments,
            expanded_entries,
            u_before,
            current_u,
            stop_reason,
        )
    }

    /// Active-only flat cosine top-k baseline over raw entries (for ablation benchmarking).
    pub fn flat_topk_retrieve(
        &self,
        query: &str,
        k: usize,
        token_budget: usize,
    ) -> RetrievalResult {
        self.flat_topk_retrieve_with(query, self.embedder(), k, token_budget, true)
    }

    /// Unfiltered flat cosine top-k baseline over all raw entries, including superseded ones.
    pub fn flat_topk_retrieve_unfiltered(
        &self,
        query: &str,
        k: usize,
        token_budget: usize,
    ) -> RetrievalResult {
        self.flat_topk_retrieve_with(query, self.embedder(), k, token_budget, false)
    }

    /// Flat cosine top-k baseline using a pluggable embedder and explicit `active_only` switch.
    pub fn flat_topk_retrieve_with(
        &self,
        query: &str,
        embedder: &dyn Embedder,
        k: usize,
        token_budget: usize,
        active_only: bool,
    ) -> RetrievalResult {
        let qv = embedder.embed(query);
        let uncertainty = CoverageUncertaintyEstimator::from_idf(
            self.embedder().idf().clone(),
            self.embedder().default_idf(),
        );
        let u_before = uncertainty.uncertainty(query, &[]);
        let mut candidates: Vec<(&crate::hierarchy::RawEntry, f32)> = self
            .raw_entries
            .values()
            .filter(|e| !active_only || e.active)
            .map(|e| (e, qv.cosine(&embedder.embed(&e.text))))
            .filter(|(_, sim)| *sim > 0.0)
            .collect();
        candidates.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));

        let superseded_excluded_count = if active_only {
            self.raw_entries
                .values()
                .filter(|e| !e.active && qv.cosine(&embedder.embed(&e.text)) > 0.0)
                .count()
        } else {
            0
        };

        let mut expanded_entries = Vec::new();
        let mut context_texts = Vec::new();
        let mut used_tokens = 0usize;
        let mut current_u = u_before;
        let mut stopped_reason = StopReason::NoCandidates;

        for (entry, _sim) in candidates.into_iter().take(k) {
            let rendered = format!("[raw #{} {}] {}", entry.seq, entry.topic, entry.text);
            let cost = estimate_tokens(&rendered) + 1;
            if used_tokens + cost > token_budget {
                stopped_reason = StopReason::TokenBudgetExhausted;
                break;
            }
            let mut probe: Vec<&str> = context_texts.iter().map(String::as_str).collect();
            probe.push(entry.text.as_str());
            let next_u = uncertainty.uncertainty(query, &probe);
            let delta = (current_u - next_u).max(0.0);
            context_texts.push(entry.text.clone());
            used_tokens += cost;
            current_u = next_u;
            expanded_entries.push(ExpandedEntry {
                id: entry.id.clone(),
                seq: entry.seq,
                topic: entry.topic.clone(),
                text: entry.text.clone(),
                delta_uncertainty: delta,
                estimated_tokens: cost.saturating_sub(1),
            });
            stopped_reason = StopReason::NoCandidates;
        }

        let mut result = RetrievalResult {
            query: query.to_string(),
            selected_groups: Vec::new(),
            selected_components: Vec::new(),
            expanded_segments: Vec::new(),
            expanded_entries,
            rendered_context: String::new(),
            estimated_tokens: 0,
            uncertainty_before: u_before,
            uncertainty_after: current_u,
            stopped_reason,
            stats: self.stats(),
            superseded_excluded_count,
        };
        result.rendered_context = result.render_context();
        result.estimated_tokens = estimate_tokens(&result.rendered_context);
        result
    }

    fn count_matching_superseded(&self, query_vec: &SparseVec) -> usize {
        self.components
            .values()
            .filter(|c| !c.active && query_vec.cosine(&c.embedding) > 0.0)
            .count()
    }
}

/// Greedy Eq. (4) selector maximizing relevance-gated submodular coverage:
/// `s_tilde(q, i) * (1 + sum_{u in Delta(i; R)} (w_{iu} * s_tilde(q, u)) / Z)`
/// where `Z` is the maximum relevance-weighted neighborhood degree and `s_tilde`
/// is query similarity normalized by the top candidate similarity.
///
/// Candidates with zero query similarity are skipped so irrelevant duplicate
/// clusters cannot crowd out genuinely matching evidence.
fn greedy_eq4_select(
    ids: &[String],
    raw_sims: &[f32],
    vecs: &[&SparseVec],
    precomputed_neighbors: Option<&[Vec<(usize, f32)>]>,
    limit: usize,
) -> Vec<usize> {
    let n = ids.len();
    if n == 0 || limit == 0 {
        return Vec::new();
    }
    let max_sim = raw_sims.iter().copied().fold(0.0f32, f32::max);
    if max_sim <= 0.0 {
        return Vec::new();
    }

    let s_tilde: Vec<f32> = raw_sims.iter().map(|s| s / max_sim).collect();
    let neighbors: Vec<Vec<(usize, f32)>> = match precomputed_neighbors {
        Some(given) => given.to_vec(),
        None => (0..n)
            .map(|i| {
                let mut edges = Vec::new();
                for j in 0..n {
                    if i == j {
                        continue;
                    }
                    let sim = vecs[i].cosine(vecs[j]);
                    if sim >= GRAPH_EDGE_MIN_SIM {
                        edges.push((j, sim));
                    }
                }
                edges
            })
            .collect(),
    };

    // Max relevance-weighted neighborhood degree keeps the coverage bonus in [0, 1].
    let z = neighbors
        .iter()
        .enumerate()
        .map(|(i, edges)| s_tilde[i] + edges.iter().map(|&(u, w)| w * s_tilde[u]).sum::<f32>())
        .fold(1e-6f32, f32::max);

    let mut selected = Vec::new();
    let mut selected_mask = vec![false; n];
    let mut covered = vec![false; n];

    for _ in 0..limit.min(n) {
        let mut best: Option<(usize, f32)> = None;
        for i in 0..n {
            if selected_mask[i] || raw_sims[i] <= 0.0 {
                continue;
            }
            let mut delta_weight = if covered[i] { 0.0 } else { s_tilde[i] };
            for &(u, w) in &neighbors[i] {
                if !covered[u] {
                    delta_weight += w * s_tilde[u];
                }
            }
            let gain = s_tilde[i] * (1.0 + delta_weight / z);
            let replace = match best {
                None => true,
                Some((best_i, best_gain)) => {
                    if (gain - best_gain).abs() > 1e-6 {
                        gain > best_gain
                    } else if (raw_sims[i] - raw_sims[best_i]).abs() > 1e-6 {
                        raw_sims[i] > raw_sims[best_i]
                    } else {
                        ids[i] < ids[best_i]
                    }
                }
            };
            if replace {
                best = Some((i, gain));
            }
        }
        let Some((pick, _)) = best else {
            break;
        };
        selected.push(pick);
        selected_mask[pick] = true;
        covered[pick] = true;
        for &(u, _) in &neighbors[pick] {
            covered[u] = true;
        }
    }

    selected
}
