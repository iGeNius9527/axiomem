//! Two-stage adaptive retrieval adapted from xMemory Eq. (4)–(5).
//!
//! - **Stage I (`select_backbone`)**: Retrieves candidate active groups/components,
//!   expands via group kNN links, and greedily selects complementary groups and
//!   active components maximizing relevance-gated Eq. (4) submodular coverage,
//!   with noise-floor and relative tail pruning (`min_relative_component_score`).
//! - **Stage II (`adaptive_expand`)**: Iteratively evaluates Tier 1 linked component
//!   detail entries and Tier 2 segment siblings (with near-duplicate Jaccard
//!   suppression) using a pluggable [`UncertaintyEstimator`]. The default
//!   [`CoverageUncertaintyEstimator`] pairs lexical stem coverage (`U_lex`) with
//!   topically anchored structured specificity (`U_spec`) so summary-echo queries
//!   still admit concrete details without admitting unrelated filler.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::embed::{build_idf, stem_token, tokenize, Embedder, SparseVec};
use crate::hierarchy::{
    ComponentKind, HierarchicalMemory, HierarchyStats, MemoryComponent, RenderStyle,
};

const GRAPH_EDGE_MIN_SIM: f32 = 0.15;
const SPARSE_ABS_FLOOR: f32 = 1e-4;
const DENSE_ABS_FLOOR: f32 = 0.08;
const GROUP_MIN_RELATIVE_SCORE: f32 = 0.15;
const TIER2_JACCARD_DUP_THRESHOLD: f32 = 0.62;
const SPECIFICITY_SATURATION_RATE: f32 = 0.55;

/// Deterministic character-based token estimate (`ceil(chars / 4)`).
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// Charge for the actual rendered lines, including separators. Rounding each
/// line independently can reject an exact fit, especially for short entries.
#[derive(Clone, Copy)]
struct ContextBudget {
    limit: usize,
    used: usize,
}

impl ContextBudget {
    fn new(tokens: usize) -> Self {
        Self {
            limit: tokens.saturating_mul(4),
            used: 0,
        }
    }

    fn available(&self) -> usize {
        self.limit
            .saturating_sub(self.used)
            .saturating_sub(usize::from(self.used > 0))
    }

    fn admit(&mut self, chars: usize) -> bool {
        if chars > self.available() {
            return false;
        }
        self.used += chars + usize::from(self.used > 0);
        true
    }
}

/// Pluggable estimator returning normalized residual uncertainty in `[0.0, 1.0]`.
///
/// Users can swap in log-probability, entropy, or LLM-judge estimators without
/// changing the hierarchical memory store or Stage II stopping loop.
pub trait UncertaintyEstimator: Send + Sync {
    fn uncertainty(&self, query: &str, context_texts: &[&str]) -> f32;
}

/// Pure-Rust deterministic dual-channel uncertainty estimator combining:
/// - `U_lex(q | C)`: IDF-weighted uncovered query content stems (`stem_token`).
/// - `U_spec(q | C)`: `1 / (1 + 0.55 * M_spec(q, C))` tracking unique novel
///   structured specificity tokens anchored by topical query overlap.
///
/// Preserves `U(q, &[]) == 1.0`, `U("", C) == 0.0`, and monotonic non-increase
/// as passages are added.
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

    fn query_stem_weights(&self, query: &str) -> BTreeMap<String, f32> {
        let mut out: BTreeMap<String, f32> = BTreeMap::new();
        for tok in tokenize(query) {
            let w = self.term_weight(&tok);
            let stem = stem_token(&tok);
            out.entry(stem)
                .and_modify(|prev| *prev = prev.max(w))
                .or_insert(w);
        }
        out
    }
}

impl UncertaintyEstimator for CoverageUncertaintyEstimator {
    fn uncertainty(&self, query: &str, context_texts: &[&str]) -> f32 {
        let query_stems = self.query_stem_weights(query);
        if query_stems.is_empty() {
            return 0.0;
        }
        if context_texts.is_empty() {
            return 1.0;
        }

        let query_raw_tokens: BTreeSet<String> = raw_query_token_set(query);
        let mut covered_stems: BTreeSet<String> = BTreeSet::new();
        let mut spec_anchor_max: BTreeMap<String, f32> = BTreeMap::new();

        let beta = specificity_beta(query, query_stems.len());
        let stem_count = query_stems.len() as f32;

        for &text in context_texts {
            let mut passage_stems: BTreeSet<String> = BTreeSet::new();
            for tok in tokenize(text) {
                passage_stems.insert(stem_token(&tok));
            }
            let mut matched = 0usize;
            for stem in query_stems.keys() {
                if passage_stems.contains(stem) {
                    covered_stems.insert(stem.clone());
                    matched += 1;
                }
            }
            if beta > 0.0 && matched > 0 {
                let anchor = (matched as f32) / stem_count;
                for spec_tok in extract_novel_specificity_tokens(text, &query_raw_tokens) {
                    spec_anchor_max
                        .entry(spec_tok)
                        .and_modify(|prev| *prev = prev.max(anchor))
                        .or_insert(anchor);
                }
            }
        }

        let mut total_w = 0.0f32;
        let mut uncovered_w = 0.0f32;
        for (stem, &w) in &query_stems {
            total_w += w;
            if !covered_stems.contains(stem) {
                uncovered_w += w;
            }
        }
        let u_lex = if total_w <= 0.0 {
            0.0
        } else {
            (uncovered_w / total_w).clamp(0.0, 1.0)
        };

        if beta <= 0.0 {
            return u_lex;
        }

        let m_spec: f32 = spec_anchor_max.values().sum();
        let u_spec = 1.0 / (1.0 + SPECIFICITY_SATURATION_RATE * m_spec);
        ((1.0 - beta) * u_lex + beta * u_spec).clamp(0.0, 1.0)
    }
}

fn specificity_beta(query: &str, content_stem_count: usize) -> f32 {
    if query.contains('?') || has_specificity_cue(query) {
        0.35
    } else if content_stem_count >= 3 {
        0.20
    } else {
        0.0
    }
}

fn has_specificity_cue(query: &str) -> bool {
    const CJK_CUES: &[&str] = &[
        "何时",
        "什么",
        "哪",
        "如何",
        "为什么",
        "条件",
        "阈值",
        "具体",
        "原因",
        "多少",
    ];
    if CJK_CUES.iter().any(|cue| query.contains(cue)) {
        return true;
    }
    query
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .any(|w| {
            matches!(
                w.to_ascii_lowercase().as_str(),
                "when"
                    | "what"
                    | "which"
                    | "how"
                    | "why"
                    | "where"
                    | "who"
                    | "under"
                    | "exact"
                    | "condition"
                    | "conditions"
                    | "criteria"
                    | "criterion"
                    | "threshold"
                    | "thresholds"
                    | "limit"
                    | "limits"
                    | "policy"
                    | "rule"
                    | "rules"
                    | "date"
                    | "time"
                    | "cutoff"
                    | "window"
                    | "cause"
                    | "commit"
                    | "version"
                    | "region"
                    | "rate"
                    | "timeout"
                    | "count"
            )
        })
}

fn raw_query_token_set(query: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for tok in tokenize(query) {
        out.insert(stem_token(&tok));
        out.insert(tok);
    }
    for part in query.split_whitespace() {
        let cleaned = trim_surface_token(part);
        if !cleaned.is_empty() {
            let lower = cleaned.to_ascii_lowercase();
            out.insert(stem_token(&lower));
            out.insert(lower);
        }
    }
    out
}

fn extract_novel_specificity_tokens(
    text: &str,
    query_tokens: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for piece in text.split_whitespace() {
        let cleaned = trim_surface_token(piece);
        if cleaned.len() < 2 {
            continue;
        }
        let lower = cleaned.to_ascii_lowercase();
        let stem = stem_token(&lower);
        if query_tokens.contains(&lower) || query_tokens.contains(&stem) {
            continue;
        }
        if is_structured_specificity_token(cleaned) {
            out.insert(lower);
        }
    }
    out
}

fn trim_surface_token(raw: &str) -> &str {
    raw.trim_matches(|c: char| {
        matches!(
            c,
            '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | '!' | '?' | '.' | ':'
        )
    })
}

fn is_structured_specificity_token(token: &str) -> bool {
    if token.bytes().any(|b| b.is_ascii_digit()) {
        return true;
    }
    let bytes = token.as_bytes();
    if bytes.len() >= 3 && bytes.iter().all(|b| b.is_ascii_uppercase()) {
        return true;
    }
    let chars: Vec<char> = token.chars().collect();
    for idx in 1..chars.len().saturating_sub(1) {
        if matches!(chars[idx], '-' | '_' | '/' | ':' | '.')
            && chars[idx - 1].is_ascii_alphanumeric()
            && chars[idx + 1].is_ascii_alphanumeric()
        {
            return true;
        }
    }
    false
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
    /// Formats selected components and expanded evidence using [`RenderStyle::Compact`].
    pub fn render_context(&self) -> String {
        self.render_context_with_style(RenderStyle::Compact)
    }

    /// Formats selected components and expanded evidence using [`RenderStyle::Verbose`].
    pub fn render_context_verbose(&self) -> String {
        self.render_context_with_style(RenderStyle::Verbose)
    }

    /// Formats selected components and expanded evidence in the requested [`RenderStyle`].
    ///
    /// Flat top-k baseline results (`selected_components.is_empty()`) keep the
    /// `[raw #seq topic] text` format so baseline token comparisons stay consistent.
    pub fn render_context_with_style(&self, style: RenderStyle) -> String {
        let mut lines = Vec::new();
        let has_backbone = !self.selected_components.is_empty();
        for c in &self.selected_components {
            lines.push(format_component_line(c, style));
        }
        for s in &self.expanded_segments {
            lines.push(format_segment_line(
                &s.id,
                &s.topic,
                s.start_seq,
                s.end_seq,
                &s.text,
                style,
            ));
        }
        for e in &self.expanded_entries {
            lines.push(format_entry_line(
                &e.id,
                e.seq,
                &e.topic,
                &e.text,
                style,
                has_backbone,
            ));
        }
        lines.join("\n")
    }

    /// Produces a compact JSON view suitable for tool responses and telemetry.
    pub fn to_compact_json(&self) -> Value {
        json!({
            "query": self.query,
            "rendered_context": self.rendered_context,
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

fn format_component_line(c: &RetrievedComponent, style: RenderStyle) -> String {
    match style {
        RenderStyle::Compact => format!("[#{}] {}: {}", c.seq, c.id, c.text),
        RenderStyle::Verbose => {
            let tag_suffix = if c.tags.is_empty() {
                String::new()
            } else {
                format!(" tags=[{}]", c.tags.join(","))
            };
            format!(
                "[#{}] ({}, id={}, by={}, seg={}{}) {}",
                c.seq, c.kind, c.id, c.maker, c.segment_id, tag_suffix, c.text
            )
        }
    }
}

/// Retain the original provenance and the leading state/operation when a
/// single top hit is larger than the whole budget. Mark every omitted span,
/// including for text with multibyte characters. Never truncate an ID header.
fn excerpt_component(
    component: &mut RetrievedComponent,
    query: &str,
    style: RenderStyle,
    available: usize,
) -> bool {
    let full = std::mem::take(&mut component.text);
    component.tags.push("excerpt".into());
    let header_len = format_component_line(component, style).chars().count();
    let room = available.saturating_sub(header_len);
    if room < 80 {
        return false;
    }

    // ASCII folding preserves byte offsets (including those of adjacent CJK).
    let lower = full.to_ascii_lowercase();
    let question = query.trim().to_ascii_lowercase();
    let hit = lower.find(&question).or_else(|| {
        let mut terms = tokenize(&question);
        terms.sort_by_key(|term| std::cmp::Reverse(term.len()));
        terms.iter().take(16).find_map(|term| lower.find(term))
    });
    let anchor = hit.map_or(0, |byte| full[..byte].chars().count());
    let prefix = 80.min(room / 2);
    let window = room - prefix - 2;
    let start = anchor
        .saturating_sub(window / 3)
        .min(full.chars().count().saturating_sub(window));
    if start <= prefix {
        component.text = full.chars().take(room - 1).collect();
        component.text.push('…');
    } else {
        component.text = full.chars().take(prefix).collect();
        component.text.push('…');
        let mut tail = full.chars().skip(start);
        component.text.extend(tail.by_ref().take(window));
        if tail.next().is_some() {
            component.text.push('…');
        }
    }
    true
}

fn format_segment_line(
    id: &str,
    topic: &str,
    start_seq: usize,
    end_seq: usize,
    text: &str,
    style: RenderStyle,
) -> String {
    match style {
        RenderStyle::Compact => format!("[#{start_seq}..{end_seq}] {id}: {text}"),
        RenderStyle::Verbose => format!("[seg {topic} #{start_seq}..#{end_seq}] {text}"),
    }
}

fn format_entry_line(
    id: &str,
    seq: usize,
    topic: &str,
    text: &str,
    style: RenderStyle,
    has_backbone: bool,
) -> String {
    match style {
        RenderStyle::Compact if has_backbone => format!("[#{seq}] {id}: {text}"),
        _ => format!("[raw #{seq} {topic}] {text}"),
    }
}

enum ExpansionCandidate {
    Segment {
        id: String,
        topic: String,
        start_seq: usize,
        end_seq: usize,
        text: String,
        chars: usize,
        tier: u8,
    },
    Entry {
        id: String,
        seq: usize,
        topic: String,
        text: String,
        chars: usize,
        tier: u8,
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

    fn chars(&self) -> usize {
        match self {
            ExpansionCandidate::Segment { chars, .. } | ExpansionCandidate::Entry { chars, .. } => {
                *chars
            }
        }
    }

    fn tier(&self) -> u8 {
        match self {
            ExpansionCandidate::Segment { tier, .. } | ExpansionCandidate::Entry { tier, .. } => {
                *tier
            }
        }
    }
}

impl HierarchicalMemory {
    /// An entry can be a component's own event or a detail shared by several
    /// components. Resolve eligibility at query time so detachment, replacement
    /// and insertion order cannot leave the cached raw text out of sync.
    fn inactive_raw_ids(&self) -> BTreeSet<&str> {
        let mut ids = BTreeSet::new();
        for c in self.components.values().filter(|c| !c.active) {
            ids.extend(c.detail_entry_ids.iter().map(String::as_str));
        }
        for c in self.components.values().filter(|c| c.active) {
            for id in &c.detail_entry_ids {
                ids.remove(id.as_str());
            }
        }
        // A detached event itself or an explicitly voided raw entry always wins.
        ids.extend(
            self.components
                .values()
                .filter(|c| !c.active)
                .map(|c| c.id.as_str()),
        );
        ids.extend(
            self.raw_entries
                .values()
                .filter(|e| !e.active)
                .map(|e| e.id.as_str()),
        );
        ids
    }

    /// Runs two-stage xMemory retrieval using the configured embedder (or default TF-IDF)
    /// and [`CoverageUncertaintyEstimator`].
    pub fn search(&self, query: &str, token_budget: Option<usize>) -> RetrievalResult {
        if let Some(configured) = self.configured_embedder() {
            let (idf, default_idf) = configured.idf_and_default();
            let uncertainty = CoverageUncertaintyEstimator::from_idf(idf, default_idf);
            self.search_with(query, configured, &uncertainty, token_budget)
        } else {
            let embedder = self.embedder();
            let uncertainty = CoverageUncertaintyEstimator::from_idf(
                embedder.idf().clone(),
                embedder.default_idf(),
            );
            self.search_with(query, embedder, &uncertainty, token_budget)
        }
    }

    /// Runs two-stage xMemory retrieval with pluggable embedder and uncertainty estimator.
    pub fn search_with(
        &self,
        query: &str,
        embedder: &dyn Embedder,
        uncertainty: &dyn UncertaintyEstimator,
        token_budget: Option<usize>,
    ) -> RetrievalResult {
        self.search_embedded(query, &embedder.embed(query), uncertainty, token_budget)
    }

    /// Stage I can use a disambiguated domain term. Stage II, excerpts and
    /// the response still use exactly the query supplied by the caller.
    pub(crate) fn search_embedded(
        &self,
        query: &str,
        query_vec: &SparseVec,
        uncertainty: &dyn UncertaintyEstimator,
        token_budget: Option<usize>,
    ) -> RetrievalResult {
        let budget = token_budget.unwrap_or(self.config.default_token_budget);
        let superseded_excluded_count = self.count_matching_superseded(query_vec);
        let (groups, mut components) = self.select_backbone(query_vec);
        prefer_primary_sources(query, &mut components);
        self.finish_search(
            query,
            budget,
            (groups, components),
            superseded_excluded_count,
            Some(uncertainty),
        )
    }

    /// Resolve a literal ledger reference inside the already scoped index.
    /// Never expand a reference into similar entries, even on a miss.
    pub(crate) fn lookup_reference(
        &self,
        query: &str,
        token_budget: Option<usize>,
        matches: impl Fn(&MemoryComponent) -> bool,
    ) -> RetrievalResult {
        let mut excluded = 0;
        let mut groups = BTreeMap::new();
        let mut components = Vec::new();
        for item in self.components.values().filter(|item| matches(item)) {
            if !item.active {
                excluded += 1;
                continue;
            }
            let hit = self.component_hit(item, 1.0);
            if let Some(g) = self.groups.get(&hit.group_id) {
                groups.entry(&g.id).or_insert_with(|| RetrievedGroup {
                    id: g.id.clone(),
                    label: g.label.clone(),
                    member_count: g.component_ids.len(),
                    score: 1.0,
                });
            }
            components.push(hit);
        }
        self.finish_search(
            query,
            token_budget.unwrap_or(self.config.default_token_budget),
            (groups.into_values().collect(), components),
            excluded,
            None,
        )
    }

    fn component_hit(&self, c: &MemoryComponent, score: f32) -> RetrievedComponent {
        RetrievedComponent {
            id: c.id.clone(),
            seq: c.seq,
            kind: c.kind,
            segment_id: c.segment_id.clone(),
            maker: c.maker.clone(),
            group_id: self.component_group_id(&c.id).unwrap_or("").to_string(),
            text: c.text.clone(),
            tags: c.tags.clone(),
            score,
        }
    }

    fn finish_search(
        &self,
        query: &str,
        budget: usize,
        (mut selected_groups, mut selected_components): (
            Vec<RetrievedGroup>,
            Vec<RetrievedComponent>,
        ),
        superseded_excluded_count: usize,
        expansion: Option<&dyn UncertaintyEstimator>,
    ) -> RetrievalResult {
        // Stage I and Stage II share one budget. Keep the greedy ranking,
        // skipping oversized lines so a shorter lower-ranked match can fit.
        let mut remaining = ContextBudget::new(budget);
        let mut limited = false;
        let style = self.config.render_style;
        selected_components.retain_mut(|c| {
            if remaining.admit(format_component_line(c, style).chars().count()) {
                return true;
            }
            limited = true;
            remaining.used == 0
                && excerpt_component(c, query, style, remaining.available())
                && remaining.admit(format_component_line(c, style).chars().count())
        });
        selected_groups.retain(|g| selected_components.iter().any(|c| c.group_id == g.id));
        let (expanded_segments, expanded_entries, u_before, u_after, mut stopped_reason) =
            match expansion {
                Some(uncertainty) => {
                    self.adaptive_expand(query, &selected_components, uncertainty, budget)
                }
                None if selected_components.is_empty() => {
                    (vec![], vec![], 1.0, 1.0, StopReason::NoCandidates)
                }
                None => (vec![], vec![], 0.0, 0.0, StopReason::FullyCovered),
            };
        if limited {
            stopped_reason = StopReason::TokenBudgetExhausted;
        }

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
        result.rendered_context = result.render_context_with_style(self.config.render_style);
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
        let abs_floor = similarity_noise_floor(query_vec, SPARSE_ABS_FLOOR);

        // Gather top candidate groups by centroid similarity and by top matching components.
        let mut group_sims: Vec<(String, f32)> = active_groups
            .iter()
            .map(|g| (g.id.clone(), query_vec.cosine(&g.centroid)))
            .collect();
        group_sims.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let mut comp_sims: Vec<(String, f32)> = self
            .components
            .values()
            .filter(|c| c.active && !self.reference_only.contains(&c.id))
            .map(|c| (c.id.clone(), query_vec.cosine(&c.embedding)))
            .collect();
        comp_sims.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let mut cand_group_ids: BTreeSet<String> = BTreeSet::new();
        for (gid, sim) in group_sims.iter().take(self.config.candidate_pool_size) {
            if *sim >= abs_floor {
                cand_group_ids.insert(gid.clone());
            }
        }
        for (cid, sim) in comp_sims.iter().take(self.config.candidate_pool_size) {
            if *sim >= abs_floor {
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
        let id_to_idx: BTreeMap<&str, usize> = g_ids
            .iter()
            .enumerate()
            .map(|(idx, id)| (id.as_str(), idx))
            .collect();
        let g_neighbors: Vec<Vec<(usize, f32)>> = g_ids
            .iter()
            .enumerate()
            .map(|(i, gid)| {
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
            abs_floor,
            GROUP_MIN_RELATIVE_SCORE,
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
        if c_raw_sims.iter().any(|&s| s >= abs_floor) {
            let mut filtered_ids = Vec::new();
            let mut filtered_sims = Vec::new();
            for (cid, sim) in cand_comp_ids.into_iter().zip(c_raw_sims) {
                if sim >= abs_floor {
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
            abs_floor,
            self.config.min_relative_component_score,
        );

        let selected_components: Vec<RetrievedComponent> = chosen_comp_indices
            .into_iter()
            .map(|idx| self.component_hit(&self.components[&cand_comp_ids[idx]], c_raw_sims[idx]))
            .collect();

        (selected_groups, selected_components)
    }

    /// Stage II (xMemory Eq. 5): greedily expands Tier 1 directly linked detail entries
    /// and Tier 2 segment siblings/segments only while marginal uncertainty reduction
    /// exceeds threshold and total estimated tokens remain within `token_budget`.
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
        let style = self.config.render_style;
        let has_backbone = !selected_components.is_empty();
        let mut context_texts: Vec<String> =
            selected_components.iter().map(|c| c.text.clone()).collect();
        let mut budget = ContextBudget::new(token_budget);

        let ref_view: Vec<&str> = context_texts.iter().map(String::as_str).collect();
        let u_before = uncertainty.uncertainty(query, &ref_view);
        let mut current_u = u_before;
        for c in selected_components {
            if !budget.admit(format_component_line(c, style).chars().count()) {
                return (
                    vec![],
                    vec![],
                    u_before,
                    current_u,
                    StopReason::TokenBudgetExhausted,
                );
            }
        }

        let mut seen_texts: BTreeSet<String> = selected_components
            .iter()
            .map(|c| c.text.trim().to_string())
            .collect();
        let mut queued_entry_ids: BTreeSet<String> = BTreeSet::new();
        let mut remaining: Vec<ExpansionCandidate> = Vec::new();
        let mut inactive = self.inactive_raw_ids();
        inactive.extend(self.reference_only.iter().map(String::as_str));

        // Tier 1: active RawEntries directly referenced by `comp.detail_entry_ids`,
        // ordered by parent component score desc.
        let mut ranked_comps: Vec<&RetrievedComponent> = selected_components.iter().collect();
        ranked_comps.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.id.cmp(&b.id)));
        for comp in ranked_comps {
            let Some(stored) = self.components.get(&comp.id) else {
                continue;
            };
            for eid in &stored.detail_entry_ids {
                if !queued_entry_ids.insert(eid.clone()) {
                    continue;
                }
                let Some(entry) = self.raw_entries.get(eid) else {
                    continue;
                };
                if inactive.contains(entry.id.as_str()) {
                    continue;
                }
                let trimmed = entry.text.trim();
                if trimmed.is_empty() || !seen_texts.insert(trimmed.to_string()) {
                    continue;
                }
                let rendered = format_entry_line(
                    &entry.id,
                    entry.seq,
                    &entry.topic,
                    &entry.text,
                    style,
                    has_backbone,
                );
                remaining.push(ExpansionCandidate::Entry {
                    id: entry.id.clone(),
                    seq: entry.seq,
                    topic: entry.topic.clone(),
                    text: entry.text.clone(),
                    chars: rendered.chars().count(),
                    tier: 1,
                });
            }
        }

        // Tier 2: linked non-empty segments and active sibling RawEntries not in Tier 1.
        let linked_segments: BTreeSet<&str> = selected_components
            .iter()
            .map(|c| c.segment_id.as_str())
            .filter(|sid| !sid.is_empty())
            .collect();
        let mut tier2_entry_ids: BTreeSet<String> = BTreeSet::new();

        for seg_id in linked_segments {
            let Some(seg) = self.segments.get(seg_id) else {
                continue;
            };
            let trimmed = seg.text.trim();
            // A cached aggregate cannot be safely redacted by substring.
            // Fall back to eligible individual entries for a mixed segment.
            if !trimmed.is_empty()
                && seg
                    .raw_entry_ids
                    .iter()
                    .all(|id| self.raw_entries.contains_key(id) && !inactive.contains(id.as_str()))
                && !self
                    .components
                    .values()
                    .any(|c| !c.active && c.segment_id == seg.id)
                && seen_texts.insert(trimmed.to_string())
            {
                let rendered = format_segment_line(
                    &seg.id,
                    &seg.topic,
                    seg.start_seq,
                    seg.end_seq,
                    &seg.text,
                    style,
                );
                remaining.push(ExpansionCandidate::Segment {
                    id: seg.id.clone(),
                    topic: seg.topic.clone(),
                    start_seq: seg.start_seq,
                    end_seq: seg.end_seq,
                    text: seg.text.clone(),
                    chars: rendered.chars().count(),
                    tier: 2,
                });
            }
            for eid in &seg.raw_entry_ids {
                if !queued_entry_ids.contains(eid) {
                    tier2_entry_ids.insert(eid.clone());
                }
            }
        }

        for eid in tier2_entry_ids {
            let Some(entry) = self.raw_entries.get(&eid) else {
                continue;
            };
            if inactive.contains(entry.id.as_str()) {
                continue;
            }
            let trimmed = entry.text.trim();
            if trimmed.is_empty() || !seen_texts.insert(trimmed.to_string()) {
                continue;
            }
            let rendered = format_entry_line(
                &entry.id,
                entry.seq,
                &entry.topic,
                &entry.text,
                style,
                has_backbone,
            );
            remaining.push(ExpansionCandidate::Entry {
                id: entry.id.clone(),
                seq: entry.seq,
                topic: entry.topic.clone(),
                text: entry.text.clone(),
                chars: rendered.chars().count(),
                tier: 2,
            });
        }

        let query_stems: BTreeSet<String> = tokenize(query)
            .into_iter()
            .map(|t| stem_token(&t))
            .collect();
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

            let existing_stem_sets: Vec<BTreeSet<String>> =
                context_texts.iter().map(|t| word_stem_set(t)).collect();
            let covered_query_stems: BTreeSet<&str> = query_stems
                .iter()
                .filter(|qs| existing_stem_sets.iter().any(|s| s.contains(qs.as_str())))
                .map(String::as_str)
                .collect();

            let mut any_above_threshold = false;
            let mut best_fit: Option<(usize, u8, f32, usize)> = None;

            for (idx, cand) in remaining.iter().enumerate() {
                if cand.tier() == 2 && matches!(cand, ExpansionCandidate::Entry { .. }) {
                    let cand_stems = word_stem_set(cand.text());
                    let covers_new_query_stem = query_stems.iter().any(|qs| {
                        !covered_query_stems.contains(qs.as_str()) && cand_stems.contains(qs)
                    });
                    if !covers_new_query_stem
                        && existing_stem_sets.iter().any(|prev| {
                            jaccard_similarity(&cand_stems, prev) >= TIER2_JACCARD_DUP_THRESHOLD
                        })
                    {
                        continue;
                    }
                }

                let mut probe: Vec<&str> = context_texts.iter().map(String::as_str).collect();
                probe.push(cand.text());
                let next_u = uncertainty.uncertainty(query, &probe);
                let delta = current_u - next_u;
                if delta <= min_delta {
                    continue;
                }
                any_above_threshold = true;
                let cost = cand.chars();
                if cost > budget.available() {
                    continue;
                }
                let tier = cand.tier();
                let replace = match best_fit {
                    None => true,
                    Some((best_idx, best_tier, best_delta, best_cost)) => {
                        if tier != best_tier {
                            tier < best_tier
                        } else if (delta - best_delta).abs() > 1e-6 {
                            delta > best_delta
                        } else if cost != best_cost {
                            cost < best_cost
                        } else {
                            cand.id() < remaining[best_idx].id()
                        }
                    }
                };
                if replace {
                    best_fit = Some((idx, tier, delta, cost));
                }
            }

            if !any_above_threshold {
                stop_reason = StopReason::UncertaintyBelowThreshold;
                break;
            }
            let Some((best_idx, _tier, best_delta, best_cost)) = best_fit else {
                stop_reason = StopReason::TokenBudgetExhausted;
                break;
            };

            let chosen = remaining.remove(best_idx);
            context_texts.push(chosen.text().to_string());
            budget.admit(best_cost);
            current_u = (current_u - best_delta).max(0.0);

            match chosen {
                ExpansionCandidate::Segment {
                    id,
                    topic,
                    start_seq,
                    end_seq,
                    text,
                    chars,
                    tier: _,
                } => {
                    expanded_segments.push(ExpandedSegment {
                        id,
                        topic,
                        start_seq,
                        end_seq,
                        text,
                        delta_uncertainty: best_delta,
                        estimated_tokens: chars.div_ceil(4),
                    });
                }
                ExpansionCandidate::Entry {
                    id,
                    seq,
                    topic,
                    text,
                    chars,
                    tier: _,
                } => {
                    expanded_entries.push(ExpandedEntry {
                        id,
                        seq,
                        topic,
                        text,
                        delta_uncertainty: best_delta,
                        estimated_tokens: chars.div_ceil(4),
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
        if let Some(configured) = self.configured_embedder() {
            self.flat_topk_retrieve_with(query, configured, k, token_budget, true)
        } else {
            self.flat_topk_retrieve_with(query, self.embedder(), k, token_budget, true)
        }
    }

    /// Unfiltered flat cosine top-k baseline over all raw entries, including superseded ones.
    pub fn flat_topk_retrieve_unfiltered(
        &self,
        query: &str,
        k: usize,
        token_budget: usize,
    ) -> RetrievalResult {
        if let Some(configured) = self.configured_embedder() {
            self.flat_topk_retrieve_with(query, configured, k, token_budget, false)
        } else {
            self.flat_topk_retrieve_with(query, self.embedder(), k, token_budget, false)
        }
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
        let floor = similarity_noise_floor(&qv, 0.0);
        let (idf, default_idf) = match self.configured_embedder() {
            Some(c) => c.idf_and_default(),
            None => (self.embedder().idf().clone(), self.embedder().default_idf()),
        };
        let uncertainty = CoverageUncertaintyEstimator::from_idf(idf, default_idf);
        let u_before = uncertainty.uncertainty(query, &[]);
        let inactive = if active_only {
            self.inactive_raw_ids()
        } else {
            BTreeSet::new()
        };
        let mut candidates: Vec<(&crate::hierarchy::RawEntry, f32)> = self
            .raw_entries
            .values()
            .filter(|e| {
                !inactive.contains(e.id.as_str())
                    && !(active_only && self.reference_only.contains(&e.id))
            })
            .map(|e| (e, qv.cosine(&embedder.embed(&e.text))))
            .filter(|(_, sim)| *sim > floor)
            .collect();
        candidates.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));

        let superseded_excluded_count = if active_only {
            self.raw_entries
                .values()
                .filter(|e| {
                    inactive.contains(e.id.as_str()) && qv.cosine(&embedder.embed(&e.text)) > floor
                })
                .count()
        } else {
            0
        };

        let mut expanded_entries = Vec::new();
        let mut context_texts = Vec::new();
        let mut budget = ContextBudget::new(token_budget);
        let mut current_u = u_before;
        let mut stopped_reason = StopReason::NoCandidates;

        for (entry, _sim) in candidates.into_iter().take(k) {
            let rendered = format!("[raw #{} {}] {}", entry.seq, entry.topic, entry.text);
            if !budget.admit(rendered.chars().count()) {
                stopped_reason = StopReason::TokenBudgetExhausted;
                break;
            }
            let mut probe: Vec<&str> = context_texts.iter().map(String::as_str).collect();
            probe.push(entry.text.as_str());
            let next_u = uncertainty.uncertainty(query, &probe);
            let delta = (current_u - next_u).max(0.0);
            context_texts.push(entry.text.clone());
            current_u = next_u;
            expanded_entries.push(ExpandedEntry {
                id: entry.id.clone(),
                seq: entry.seq,
                topic: entry.topic.clone(),
                text: entry.text.clone(),
                delta_uncertainty: delta,
                estimated_tokens: estimate_tokens(&rendered),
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
        result.rendered_context = result.render_context_with_style(self.config.render_style);
        result.estimated_tokens = estimate_tokens(&result.rendered_context);
        result
    }

    fn count_matching_superseded(&self, query_vec: &SparseVec) -> usize {
        let floor = similarity_noise_floor(query_vec, 0.0);
        self.components
            .values()
            .filter(|c| !c.active && query_vec.cosine(&c.embedding) > floor)
            .count()
    }
}

/// Applies the dense hash-noise floor (`0.08`) only to pure-dense vectors;
/// sparse and hybrid vectors retain their exact lexical floor.
/// A vote can repeat the result of an observation in fewer words and outrank
/// it. When both were selected for the same record, give the primary the first
/// chance to fit if it covers every query term matched by that vote. Keep
/// review-specific queries, distinct records and unrelated candidates in order.
fn prefer_primary_sources(query: &str, hits: &mut [RetrievedComponent]) {
    if !hits.iter().any(|c| c.kind == ComponentKind::Review) {
        return;
    }
    let terms = word_stem_set(query);
    for i in 0..hits.len() {
        if hits[i].kind != ComponentKind::Review {
            continue;
        }
        let Some(record) = hits[i].tags.iter().find(|s| s.starts_with("record:")) else {
            continue;
        };
        let vote = word_stem_set(&hits[i].text);
        let covered: BTreeSet<_> = terms.intersection(&vote).cloned().collect();
        if covered.is_empty() {
            continue;
        }
        if let Some(offset) = hits[i + 1..].iter().position(|c| {
            c.kind == ComponentKind::Attestation
                && c.tags.contains(record)
                && covered.is_subset(&word_stem_set(&c.text))
        }) {
            hits[i..=i + 1 + offset].rotate_right(1);
        }
    }
}

fn similarity_noise_floor(vec: &SparseVec, sparse_floor: f32) -> f32 {
    if vec.has_dense() && vec.entries.is_empty() {
        DENSE_ABS_FLOOR
    } else {
        sparse_floor
    }
}

fn word_stem_set(text: &str) -> BTreeSet<String> {
    tokenize(text).into_iter().map(|t| stem_token(&t)).collect()
}

fn jaccard_similarity(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f32 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let inter = a.intersection(b).count();
    let union = a.len() + b.len() - inter;
    if union == 0 {
        0.0
    } else {
        inter as f32 / union as f32
    }
}

/// Greedy Eq. (4) selector maximizing relevance-gated submodular coverage:
/// `s_tilde(q, i) * (1 + sum_{u in Delta(i; R)} (w_{iu} * s_tilde(q, u)) / Z)`
/// where `Z` is the maximum relevance-weighted neighborhood degree and `s_tilde`
/// is query similarity normalized by the top candidate similarity.
///
/// Enforces `abs_floor` on all candidates and `min_relative_score` after the
/// top candidate (`s_tilde == 1.0`) is selected to prune low-relevance tails.
fn greedy_eq4_select(
    ids: &[String],
    raw_sims: &[f32],
    vecs: &[&SparseVec],
    precomputed_neighbors: Option<&[Vec<(usize, f32)>]>,
    limit: usize,
    abs_floor: f32,
    min_relative_score: f32,
) -> Vec<usize> {
    let n = ids.len();
    if n == 0 || limit == 0 {
        return Vec::new();
    }
    let max_sim = raw_sims.iter().copied().fold(0.0f32, f32::max);
    if max_sim < abs_floor {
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
            if selected_mask[i] || raw_sims[i] < abs_floor {
                continue;
            }
            if !selected.is_empty() && s_tilde[i] < min_relative_score {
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
