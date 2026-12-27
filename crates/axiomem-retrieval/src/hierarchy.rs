//! Dynamic hierarchical memory organization adapted from xMemory (arXiv:2602.02007v4).
//!
//! Enforces decoupling before aggregation across four levels:
//! 1. [`RawEntry`]: raw chronological event or line (retaining `active` flag)
//! 2. [`Segment`]: contiguous local events grouped by topic/task
//! 3. [`MemoryComponent`]: typed atomic fact/artifact/attestation/review with
//!    source pointers (`segment_id` + `#seq` Maker's Mark)
//! 4. [`MemoryGroup`]: Fano-bounded (`<= max_group_size`, default 12) semantic cluster
//!    linked via a top-k cosine kNN graph
//!
//! Online maintenance optimizes xMemory Eq. (1)–(3):
//! - Eq. (2): `SparsityScore(P) = N^2 / (K * sum_k n_k^2)`
//! - Eq. (3): `SemScore(P) = (1/K) * sum_k [ (1/n_k) * sum_{i in C_k} cos(x_i, mu_k) * g(s_k) ]`
//!   where `s_k = max_{j != k} cos(mu_k, mu_j)`, `s_bar = median({s_k})`,
//!   `sigma = median({|s_k - s_bar|}) + 1e-6`, `g(s_k) = exp(-(s_k - s_bar)^2 / (2 * sigma^2))`
//! - Eq. (1): `f(P) = SparsityScore(P) + SemScore(P)`

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::embed::{ConfiguredEmbedder, SparseVec, TfIdfCharWordEmbedder};

/// Output formatting mode for [`crate::retrieve::RetrievalResult::rendered_context`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderStyle {
    /// Concise provenance lines (`[#seq] id: text`) minimizing prompt token overhead.
    #[default]
    Compact,
    /// Verbose metadata lines (`[#seq] (kind, id=..., by=..., seg=... tags=[...]) text`).
    Verbose,
}

impl RenderStyle {
    pub fn as_str(self) -> &'static str {
        match self {
            RenderStyle::Compact => "compact",
            RenderStyle::Verbose => "verbose",
        }
    }
}

impl fmt::Display for RenderStyle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RenderStyle {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "compact" => Ok(RenderStyle::Compact),
            "verbose" => Ok(RenderStyle::Verbose),
            other => Err(format!(
                "unknown render style '{other}'; expected one of: compact, verbose"
            )),
        }
    }
}

/// Configuration knobs for hierarchical memory maintenance and adaptive retrieval.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalConfig {
    /// Fano's span-of-apprehension cap on components per active group (default: `12`).
    pub max_group_size: usize,
    /// Minimum cosine similarity to attach a new component to an existing group (default: `0.60`).
    pub attach_threshold: f32,
    /// Base cosine threshold for local similarity-graph clustering during split (default: `0.65`).
    pub split_cluster_threshold: f32,
    /// Cosine threshold encouraging singleton group merges (default: `0.65`).
    pub merge_threshold: f32,
    /// Maximum outgoing kNN neighbors maintained per active group (default: `10`).
    pub knn_k: usize,
    /// Size of the initial query candidate pool before kNN expansion (default: `20`).
    pub candidate_pool_size: usize,
    /// Shared rendered context budget for both stages, estimated as `ceil(chars / 4)`.
    pub default_token_budget: usize,
    /// Minimum marginal uncertainty reduction `delta_u` required to admit Stage II evidence (default: `0.01`).
    pub min_uncertainty_reduction: f32,
    /// Maximum number of complementary groups selected in Stage I (default: `6`).
    pub max_backbone_groups: usize,
    /// Maximum number of complementary active components selected in Stage I (default: `12`).
    pub max_backbone_components: usize,
    /// Enable Fano-bounded splitting of oversized groups (default: `true`).
    pub enable_split: bool,
    /// Enable Eq. (1) / similarity-guided merging of singleton groups (default: `true`).
    pub enable_merge: bool,
    /// Rendering format used for Stage II token budgeting and `rendered_context` (default: `Compact`).
    #[serde(default)]
    pub render_style: RenderStyle,
    /// Relative similarity tail-pruning floor (`s_tilde`) applied after the top Stage I component (default: `0.18`).
    #[serde(default = "default_min_relative_component_score")]
    pub min_relative_component_score: f32,
}

fn default_min_relative_component_score() -> f32 {
    0.18
}

impl Default for RetrievalConfig {
    fn default() -> Self {
        Self {
            max_group_size: 12,
            attach_threshold: 0.60,
            split_cluster_threshold: 0.65,
            merge_threshold: 0.65,
            knn_k: 10,
            candidate_pool_size: 20,
            default_token_budget: 250,
            min_uncertainty_reduction: 0.01,
            max_backbone_groups: 6,
            max_backbone_components: 12,
            enable_split: true,
            enable_merge: true,
            render_style: RenderStyle::Compact,
            min_relative_component_score: default_min_relative_component_score(),
        }
    }
}

/// Raw chronological log entry retained for auditability and Stage II expansion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawEntry {
    pub id: String,
    pub seq: usize,
    pub timestamp: String,
    pub topic: String,
    pub text: String,
    pub active: bool,
}

/// Contiguous run of coherent local entries sharing the same topic or task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub id: String,
    pub topic: String,
    pub start_seq: usize,
    pub end_seq: usize,
    pub raw_entry_ids: Vec<String>,
    pub text: String,
}

/// Semantic category assigned to a decoupled [`MemoryComponent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentKind {
    Fact,
    Artifact,
    Checkpoint,
    Attestation,
    Review,
    Handoff,
    Adoption,
    Retirement,
    Event,
    Constraint,
}

impl ComponentKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ComponentKind::Fact => "fact",
            ComponentKind::Artifact => "artifact",
            ComponentKind::Checkpoint => "checkpoint",
            ComponentKind::Attestation => "attestation",
            ComponentKind::Review => "review",
            ComponentKind::Handoff => "handoff",
            ComponentKind::Adoption => "adoption",
            ComponentKind::Retirement => "retirement",
            ComponentKind::Event => "event",
            ComponentKind::Constraint => "constraint",
        }
    }
}

impl fmt::Display for ComponentKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Typed atomic memory unit decoupled before aggregation, preserving source pointers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryComponent {
    pub id: String,
    pub seq: usize,
    pub kind: ComponentKind,
    pub segment_id: String,
    pub maker: String,
    pub text: String,
    pub active: bool,
    pub tags: Vec<String>,
    pub embedding: SparseVec,
    /// Direct active [`RawEntry`] IDs supplying detailed context for this component in Stage II Tier 1.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detail_entry_ids: Vec<String>,
}

/// Fano-bounded semantic group summarizing active [`MemoryComponent`]s.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryGroup {
    pub id: String,
    pub label: String,
    pub component_ids: Vec<String>,
    pub centroid: SparseVec,
    pub knn_neighbors: Vec<(String, f32)>,
}

/// Diagnostic snapshot of the hierarchy structure and xMemory Eq. (1)–(3) scores.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HierarchyStats {
    pub num_groups: usize,
    pub num_active_components: usize,
    pub num_superseded_components: usize,
    pub max_group_len: usize,
    pub avg_group_len: f32,
    pub sparsity_score: f32,
    pub sem_score: f32,
    pub objective_score: f32,
    pub dynamic_reassignments: usize,
    pub total_insertions: usize,
    pub reassignment_ratio: f32,
}

/// Hierarchical memory store supporting online attach, Fano-bounded split,
/// singleton merge, and non-destructive supersession detachment.
#[derive(Debug, Clone)]
pub struct HierarchicalMemory {
    pub config: RetrievalConfig,
    pub raw_entries: BTreeMap<String, RawEntry>,
    pub segments: BTreeMap<String, Segment>,
    pub components: BTreeMap<String, MemoryComponent>,
    pub groups: BTreeMap<String, MemoryGroup>,
    component_group: BTreeMap<String, String>,
    // Originals carry semantic weight. The individual references remain
    // available to exact lookup without skewing retrieval or expansion.
    pub(crate) reference_only: BTreeSet<String>,
    embedder: TfIdfCharWordEmbedder,
    configured_embedder: Option<ConfiguredEmbedder>,
    dynamic_reassignments: usize,
    total_insertions: usize,
    next_group_seq: usize,
}

impl HierarchicalMemory {
    /// Creates an empty hierarchical memory with the provided configuration.
    pub fn new(config: RetrievalConfig) -> Self {
        Self {
            config,
            raw_entries: BTreeMap::new(),
            segments: BTreeMap::new(),
            components: BTreeMap::new(),
            groups: BTreeMap::new(),
            component_group: BTreeMap::new(),
            reference_only: BTreeSet::new(),
            embedder: TfIdfCharWordEmbedder::new(),
            configured_embedder: None,
            dynamic_reassignments: 0,
            total_insertions: 0,
            next_group_seq: 1,
        }
    }

    /// Replaces the internal default TF-IDF embedder used by convenience methods.
    pub fn set_embedder(&mut self, embedder: TfIdfCharWordEmbedder) {
        self.embedder = embedder;
        self.configured_embedder = None;
    }

    /// Sets an explicit [`ConfiguredEmbedder`] (sparse, dense, hybrid, or precomputed).
    pub fn set_configured_embedder(&mut self, embedder: ConfiguredEmbedder) {
        if let ConfiguredEmbedder::TfIdf(ref tfidf) = embedder {
            self.embedder = tfidf.clone();
        }
        self.configured_embedder = Some(embedder);
    }

    /// Returns the configured embedder override, if any.
    pub fn configured_embedder(&self) -> Option<&ConfiguredEmbedder> {
        self.configured_embedder.as_ref()
    }

    /// Returns a reference to the internal default TF-IDF embedder.
    pub fn embedder(&self) -> &TfIdfCharWordEmbedder {
        &self.embedder
    }

    /// Re-fits the internal TF-IDF embedder on all stored component and active raw texts.
    pub fn refit_default_embedder(&mut self) {
        let mut texts: Vec<&str> = self.components.values().map(|c| c.text.as_str()).collect();
        for entry in self
            .raw_entries
            .values()
            .filter(|e| e.active && !self.reference_only.contains(&e.id))
        {
            texts.push(entry.text.as_str());
        }
        self.embedder = TfIdfCharWordEmbedder::fit(&texts);
    }

    /// Stores a raw entry for auditability and optional Stage II expansion.
    pub fn add_raw_entry(&mut self, entry: RawEntry) {
        self.raw_entries.insert(entry.id.clone(), entry);
    }

    /// Stores a contiguous topical segment for Stage II expansion.
    pub fn add_segment(&mut self, segment: Segment) {
        self.segments.insert(segment.id.clone(), segment);
    }

    /// Returns the active group ID containing `comp_id`, if any.
    pub fn component_group_id(&self, comp_id: &str) -> Option<&str> {
        self.component_group.get(comp_id).map(String::as_str)
    }

    /// Iterates active groups in deterministic ID order.
    pub fn active_groups(&self) -> Vec<&MemoryGroup> {
        self.groups
            .values()
            .filter(|g| !g.component_ids.is_empty())
            .collect()
    }

    /// Iterates active components in deterministic ID order.
    pub fn active_components(&self) -> Vec<&MemoryComponent> {
        self.components.values().filter(|c| c.active).collect()
    }

    /// Iterates superseded/inactive components retained for auditability.
    pub fn superseded_components(&self) -> Vec<&MemoryComponent> {
        self.components.values().filter(|c| !c.active).collect()
    }

    /// Inserts a component into the hierarchy.
    ///
    /// Inactive components are preserved in [`Self::components`] for auditability
    /// and never attached to an active group. Active components run online
    /// attach, optional Fano-bounded split (`max_group_size`), optional singleton
    /// merge, and kNN refresh.
    pub fn insert_component(&mut self, comp: MemoryComponent) {
        self.insert_indexed(comp, false);
    }

    pub(crate) fn insert_indexed(&mut self, mut comp: MemoryComponent, reference_only: bool) {
        if comp.embedding.norm() > 0.0 {
            comp.embedding.normalize();
        }
        let cid = comp.id.clone();
        let is_active = comp.active && !reference_only;
        if reference_only {
            self.reference_only.insert(cid.clone());
        } else {
            self.reference_only.remove(&cid);
        }

        // Remove any prior group membership for the same component ID.
        let old_group = self.component_group.remove(&cid);
        if let Some(old_gid) = &old_group {
            self.remove_member_from_group(old_gid, &cid);
        }

        self.components.insert(cid.clone(), comp);
        if !is_active {
            // Loading an already inactive event never changed the graph.
            if old_group.is_some() {
                self.rebuild_knn();
            }
            return;
        }

        self.total_insertions += 1;
        let max_size = self.config.max_group_size.max(1);

        // Online attach: pick nearest active group above attach_threshold.
        let best_group = self.find_nearest_group(&self.components[&cid].embedding);
        let target_gid = match best_group {
            Some((gid, sim)) if sim >= self.config.attach_threshold => {
                if let Some(group) = self.groups.get_mut(&gid) {
                    group.component_ids.push(cid.clone());
                    group.component_ids.sort();
                }
                self.component_group.insert(cid.clone(), gid.clone());
                self.refresh_group(&gid);
                gid
            }
            _ => self.create_group(vec![cid.clone()]),
        };

        let mut maybe_singletons = Vec::new();
        if self.config.enable_split
            && self
                .groups
                .get(&target_gid)
                .is_some_and(|g| g.component_ids.len() > max_size)
        {
            let touched = self.split_group_if_oversized(&target_gid, Some(&cid));
            for gid in touched {
                if self
                    .groups
                    .get(&gid)
                    .is_some_and(|g| g.component_ids.len() == 1)
                {
                    maybe_singletons.push(gid);
                }
            }
        } else if self
            .groups
            .get(&target_gid)
            .is_some_and(|g| g.component_ids.len() == 1)
        {
            maybe_singletons.push(target_gid);
        }

        if self.config.enable_merge {
            for sgid in maybe_singletons {
                self.try_merge_singleton(&sgid);
            }
        }

        self.rebuild_knn();
    }

    /// Marks a component superseded (`active = false`) and detaches it from its
    /// active group while retaining its record for auditability.
    pub fn detach_superseded(&mut self, comp_id: &str) -> bool {
        let Some(comp) = self.components.get_mut(comp_id) else {
            return false;
        };
        if !comp.active {
            return false;
        }
        comp.active = false;

        if let Some(gid) = self.component_group.remove(comp_id) {
            self.remove_member_from_group(&gid, comp_id);
            if self.config.enable_merge
                && self
                    .groups
                    .get(&gid)
                    .is_some_and(|g| g.component_ids.len() == 1)
            {
                self.try_merge_singleton(&gid);
            }
        }

        self.rebuild_knn();
        true
    }

    /// Computes xMemory Eq. (1)–(3): `(sparsity_score, sem_score, objective_score)`.
    pub fn recompute_objective(&self) -> (f32, f32, f32) {
        let mut active_groups: Vec<(&[String], &SparseVec)> = Vec::new();
        for g in self.groups.values() {
            if !g.component_ids.is_empty() {
                active_groups.push((&g.component_ids, &g.centroid));
            }
        }
        self.evaluate_partition_scores(&active_groups)
    }

    /// Computes hierarchy statistics including Eq. (1)–(3) and dynamic reassignment metrics.
    pub fn stats(&self) -> HierarchyStats {
        let num_groups = self
            .groups
            .values()
            .filter(|g| !g.component_ids.is_empty())
            .count();
        let num_active_components = self.components.values().filter(|c| c.active).count();
        let num_superseded_components = self.components.len().saturating_sub(num_active_components);
        let max_group_len = self
            .groups
            .values()
            .map(|g| g.component_ids.len())
            .max()
            .unwrap_or(0);
        let avg_group_len = if num_groups == 0 {
            0.0
        } else {
            num_active_components as f32 / num_groups as f32
        };
        let (sparsity_score, sem_score, objective_score) = self.recompute_objective();
        let reassignment_ratio = if self.total_insertions == 0 {
            0.0
        } else {
            self.dynamic_reassignments as f32 / self.total_insertions as f32
        };

        HierarchyStats {
            num_groups,
            num_active_components,
            num_superseded_components,
            max_group_len,
            avg_group_len,
            sparsity_score,
            sem_score,
            objective_score,
            dynamic_reassignments: self.dynamic_reassignments,
            total_insertions: self.total_insertions,
            reassignment_ratio,
        }
    }

    /// Recomputes top-`knn_k` cosine links among active groups.
    pub fn rebuild_knn(&mut self) {
        let k = self.config.knn_k;
        let ids: Vec<String> = self
            .groups
            .iter()
            .filter(|(_, g)| !g.component_ids.is_empty())
            .map(|(id, _)| id.clone())
            .collect();

        let centroids: BTreeMap<String, SparseVec> = ids
            .iter()
            .map(|id| (id.clone(), self.groups[id].centroid.clone()))
            .collect();

        for id in &ids {
            let mut neighbors: Vec<(String, f32)> = if k == 0 {
                Vec::new()
            } else {
                let c_self = &centroids[id];
                let mut scored: Vec<(String, f32)> = ids
                    .iter()
                    .filter(|other| *other != id)
                    .map(|other| {
                        let sim = c_self.cosine(&centroids[other]).max(0.0);
                        (other.clone(), sim)
                    })
                    .filter(|(_, sim)| *sim > 0.0)
                    .collect();
                scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                scored.truncate(k);
                scored
            };
            neighbors.shrink_to_fit();
            if let Some(group) = self.groups.get_mut(id) {
                group.knn_neighbors = neighbors;
            }
        }
    }

    fn create_group(&mut self, mut member_ids: Vec<String>) -> String {
        let gid = format!("grp-{}", self.next_group_seq);
        self.next_group_seq += 1;
        member_ids.sort();
        for cid in &member_ids {
            self.component_group.insert(cid.clone(), gid.clone());
        }
        let (centroid, label) = self.compute_group_summary(&member_ids);
        self.groups.insert(
            gid.clone(),
            MemoryGroup {
                id: gid.clone(),
                label,
                component_ids: member_ids,
                centroid,
                knn_neighbors: Vec::new(),
            },
        );
        gid
    }

    fn remove_member_from_group(&mut self, gid: &str, cid: &str) {
        let is_empty = if let Some(group) = self.groups.get_mut(gid) {
            group.component_ids.retain(|id| id != cid);
            group.component_ids.is_empty()
        } else {
            return;
        };
        if is_empty {
            self.groups.remove(gid);
        } else {
            self.refresh_group(gid);
        }
    }

    fn refresh_group(&mut self, gid: &str) {
        let Some(ids) = self.groups.get(gid).map(|g| g.component_ids.clone()) else {
            return;
        };
        let (centroid, label) = self.compute_group_summary(&ids);
        if let Some(group) = self.groups.get_mut(gid) {
            group.centroid = centroid;
            group.label = label;
        }
    }

    fn compute_group_summary(&self, member_ids: &[String]) -> (SparseVec, String) {
        let members: Vec<&MemoryComponent> = member_ids
            .iter()
            .filter_map(|id| self.components.get(id))
            .collect();
        let centroid = SparseVec::centroid(members.iter().map(|m| &m.embedding));
        let label = label_for_group(&members);
        (centroid, label)
    }

    fn find_nearest_group(&self, vec: &SparseVec) -> Option<(String, f32)> {
        let mut best: Option<(String, f32)> = None;
        for group in self.groups.values() {
            if group.component_ids.is_empty() {
                continue;
            }
            let sim = vec.cosine(&group.centroid);
            let replace = match &best {
                None => true,
                Some((best_id, best_sim)) => {
                    sim > *best_sim
                        || ((sim - *best_sim).abs() <= f32::EPSILON && group.id < *best_id)
                }
            };
            if replace {
                best = Some((group.id.clone(), sim));
            }
        }
        best
    }

    fn split_group_if_oversized(
        &mut self,
        root_gid: &str,
        newly_inserted: Option<&str>,
    ) -> Vec<String> {
        let max_size = self.config.max_group_size.max(1);
        let mut queue = VecDeque::new();
        queue.push_back(root_gid.to_string());
        let mut touched = BTreeSet::new();
        touched.insert(root_gid.to_string());

        while let Some(gid) = queue.pop_front() {
            let Some(mut members) = self.groups.get(&gid).map(|g| g.component_ids.clone()) else {
                continue;
            };
            if members.len() <= max_size {
                continue;
            }
            members.sort();

            let best_partition = self.choose_best_split(&gid, &members, max_size);
            // Keep the largest subset (tie-break by earliest member ID) in `gid` to minimize churn.
            let keep_idx = best_partition
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.len().cmp(&b.len()).then_with(|| b[0].cmp(&a[0])))
                .map(|(i, _)| i)
                .unwrap_or(0);

            let mut keep_ids = best_partition[keep_idx].clone();
            keep_ids.sort();
            if let Some(group) = self.groups.get_mut(&gid) {
                group.component_ids = keep_ids.clone();
            }
            self.refresh_group(&gid);
            if keep_ids.len() > max_size {
                queue.push_back(gid.clone());
            }
            touched.insert(gid.clone());

            for (idx, mut part) in best_partition.into_iter().enumerate() {
                if idx == keep_idx {
                    continue;
                }
                part.sort();
                for cid in &part {
                    if newly_inserted != Some(cid.as_str()) {
                        self.dynamic_reassignments += 1;
                    }
                }
                let child_gid = self.create_group(part);
                if self
                    .groups
                    .get(&child_gid)
                    .is_some_and(|g| g.component_ids.len() > max_size)
                {
                    queue.push_back(child_gid.clone());
                }
                touched.insert(child_gid);
            }
        }

        touched.into_iter().collect()
    }

    fn choose_best_split(
        &self,
        gid: &str,
        members: &[String],
        max_size: usize,
    ) -> Vec<Vec<String>> {
        let base_thr = self.config.split_cluster_threshold;
        let mut raw_candidates = vec![
            self.connected_components_partition(members, base_thr),
            self.connected_components_partition(members, (base_thr + 0.10).min(0.95)),
            self.connected_components_partition(members, (base_thr + 0.20).min(0.98)),
            self.farthest_pair_bisect(members),
            self.balanced_chunks_by_projection(members, max_size),
        ];

        let mut seen = BTreeSet::new();
        let mut valid_candidates = Vec::new();
        for mut cand in raw_candidates.drain(..) {
            for part in &mut cand {
                part.sort();
            }
            cand.retain(|p| !p.is_empty());
            cand.sort();
            if cand.len() >= 2 && seen.insert(cand.clone()) {
                valid_candidates.push(cand);
            }
        }

        // Fallback guarantee if all candidates somehow collapsed (unreachable when members.len() > max_size >= 1).
        if valid_candidates.is_empty() {
            let mid = members.len() / 2;
            return vec![members[..mid].to_vec(), members[mid..].to_vec()];
        }

        let mut best: Option<(bool, f32, usize, Vec<Vec<String>>)> = None;
        for cand in valid_candidates {
            let max_child = cand.iter().map(Vec::len).max().unwrap_or(0);
            let fits_fano = max_child <= max_size;
            let (_, _, obj) = self.evaluate_with_split(gid, &cand);
            let replace = match &best {
                None => true,
                Some((best_fits, best_obj, best_max, best_cand)) => {
                    if fits_fano != *best_fits {
                        fits_fano
                    } else if (obj - *best_obj).abs() > 1e-6 {
                        obj > *best_obj
                    } else if max_child != *best_max {
                        max_child < *best_max
                    } else {
                        cand.len() < best_cand.len()
                    }
                }
            };
            if replace {
                best = Some((fits_fano, obj, max_child, cand));
            }
        }

        best.expect("at least one valid split candidate").3
    }

    fn connected_components_partition(
        &self,
        members: &[String],
        threshold: f32,
    ) -> Vec<Vec<String>> {
        let n = members.len();
        let mut visited = vec![false; n];
        let mut clusters = Vec::new();

        for start in 0..n {
            if visited[start] {
                continue;
            }
            let mut comp = Vec::new();
            let mut queue = VecDeque::new();
            visited[start] = true;
            queue.push_back(start);
            while let Some(u) = queue.pop_front() {
                comp.push(members[u].clone());
                let emb_u = &self.components[&members[u]].embedding;
                for v in 0..n {
                    if !visited[v]
                        && emb_u.cosine(&self.components[&members[v]].embedding) >= threshold
                    {
                        visited[v] = true;
                        queue.push_back(v);
                    }
                }
            }
            clusters.push(comp);
        }
        clusters
    }

    fn farthest_pair_bisect(&self, members: &[String]) -> Vec<Vec<String>> {
        let centroid = SparseVec::centroid(members.iter().map(|id| &self.components[id].embedding));
        let seed_a = members
            .iter()
            .min_by(|a, b| {
                let sa = self.components[*a].embedding.cosine(&centroid);
                let sb = self.components[*b].embedding.cosine(&centroid);
                sa.total_cmp(&sb).then_with(|| a.cmp(b))
            })
            .cloned()
            .unwrap();
        let emb_a_init = &self.components[&seed_a].embedding;
        let seed_b = members
            .iter()
            .filter(|id| *id != &seed_a)
            .min_by(|a, b| {
                let sa = self.components[*a].embedding.cosine(emb_a_init);
                let sb = self.components[*b].embedding.cosine(emb_a_init);
                sa.total_cmp(&sb).then_with(|| a.cmp(b))
            })
            .cloned()
            .unwrap();

        let mut center_a = self.components[&seed_a].embedding.clone();
        let mut center_b = self.components[&seed_b].embedding.clone();
        let mut cluster_a = Vec::new();
        let mut cluster_b = Vec::new();

        for _ in 0..8 {
            let mut next_a = Vec::new();
            let mut next_b = Vec::new();
            for id in members {
                let emb = &self.components[id].embedding;
                let sa = emb.cosine(&center_a);
                let sb = emb.cosine(&center_b);
                if sa >= sb {
                    next_a.push(id.clone());
                } else {
                    next_b.push(id.clone());
                }
            }
            if next_a.is_empty() || next_b.is_empty() {
                break;
            }
            if next_a == cluster_a && next_b == cluster_b {
                break;
            }
            center_a = SparseVec::centroid(next_a.iter().map(|id| &self.components[id].embedding));
            center_b = SparseVec::centroid(next_b.iter().map(|id| &self.components[id].embedding));
            cluster_a = next_a;
            cluster_b = next_b;
        }

        if cluster_a.is_empty() || cluster_b.is_empty() {
            let mut ordered: Vec<(f32, &str)> = members
                .iter()
                .map(|id| {
                    let emb = &self.components[id].embedding;
                    let diff = emb.cosine(&self.components[&seed_a].embedding)
                        - emb.cosine(&self.components[&seed_b].embedding);
                    (diff, id.as_str())
                })
                .collect();
            ordered.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
            let mid = ordered.len() / 2;
            let a = ordered[..mid]
                .iter()
                .map(|(_, id)| (*id).to_string())
                .collect();
            let b = ordered[mid..]
                .iter()
                .map(|(_, id)| (*id).to_string())
                .collect();
            return vec![a, b];
        }

        vec![cluster_a, cluster_b]
    }

    fn balanced_chunks_by_projection(
        &self,
        members: &[String],
        max_size: usize,
    ) -> Vec<Vec<String>> {
        let centroid = SparseVec::centroid(members.iter().map(|id| &self.components[id].embedding));
        let anchor = members
            .iter()
            .min_by(|a, b| {
                let sa = self.components[*a].embedding.cosine(&centroid);
                let sb = self.components[*b].embedding.cosine(&centroid);
                sa.total_cmp(&sb).then_with(|| a.cmp(b))
            })
            .cloned()
            .unwrap();
        let anchor_emb = &self.components[&anchor].embedding;
        let mut ordered = members.to_vec();
        ordered.sort_by(|a, b| {
            let sa = self.components[a].embedding.cosine(anchor_emb);
            let sb = self.components[b].embedding.cosine(anchor_emb);
            sb.total_cmp(&sa).then_with(|| a.cmp(b))
        });

        let k = ordered.len().div_ceil(max_size).max(2);
        let base = ordered.len() / k;
        let rem = ordered.len() % k;
        let mut parts = Vec::with_capacity(k);
        let mut offset = 0;
        for i in 0..k {
            let sz = base + usize::from(i < rem);
            parts.push(ordered[offset..offset + sz].to_vec());
            offset += sz;
        }
        parts
    }

    fn try_merge_singleton(&mut self, singleton_gid: &str) -> bool {
        let max_size = self.config.max_group_size.max(1);
        let Some(singleton_cid) = self
            .groups
            .get(singleton_gid)
            .filter(|g| g.component_ids.len() == 1)
            .map(|g| g.component_ids[0].clone())
        else {
            return false;
        };
        let singleton_emb = self.groups[singleton_gid].centroid.clone();

        let mut eligible: Vec<(String, f32)> = self
            .groups
            .iter()
            .filter(|(id, g)| {
                id.as_str() != singleton_gid
                    && !g.component_ids.is_empty()
                    && g.component_ids.len() < max_size
            })
            .map(|(id, g)| (id.clone(), singleton_emb.cosine(&g.centroid)))
            .collect();
        if eligible.is_empty() {
            return false;
        }
        eligible.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        eligible.truncate(8);

        let (_, _, current_obj) = self.recompute_objective();
        let mut best: Option<(String, f32, f32)> = None;
        for (cand_gid, sim) in eligible {
            let (_, _, cand_obj) = self.evaluate_with_merge(singleton_gid, &cand_gid);
            let replace = match &best {
                None => true,
                Some((best_gid, best_sim, best_obj)) => {
                    if (cand_obj - *best_obj).abs() > 1e-6 {
                        cand_obj > *best_obj
                    } else if (sim - *best_sim).abs() > f32::EPSILON {
                        sim > *best_sim
                    } else {
                        cand_gid < *best_gid
                    }
                }
            };
            if replace {
                best = Some((cand_gid, sim, cand_obj));
            }
        }

        let Some((target_gid, best_sim, best_obj)) = best else {
            return false;
        };
        if best_sim < self.config.merge_threshold && best_obj <= current_obj + 1e-6 {
            return false;
        }

        self.groups.remove(singleton_gid);
        if let Some(target) = self.groups.get_mut(&target_gid) {
            target.component_ids.push(singleton_cid.clone());
            target.component_ids.sort();
        }
        self.component_group
            .insert(singleton_cid, target_gid.clone());
        self.refresh_group(&target_gid);
        self.dynamic_reassignments += 1;
        true
    }

    fn evaluate_with_split(&self, replaced_gid: &str, parts: &[Vec<String>]) -> (f32, f32, f32) {
        let mut owned_centroids = Vec::with_capacity(parts.len());
        for part in parts {
            owned_centroids.push(SparseVec::centroid(
                part.iter().map(|id| &self.components[id].embedding),
            ));
        }

        let mut groups: Vec<(&[String], &SparseVec)> = Vec::new();
        for (gid, g) in &self.groups {
            if gid != replaced_gid && !g.component_ids.is_empty() {
                groups.push((&g.component_ids, &g.centroid));
            }
        }
        for (part, centroid) in parts.iter().zip(owned_centroids.iter()) {
            groups.push((part.as_slice(), centroid));
        }
        self.evaluate_partition_scores(&groups)
    }

    fn evaluate_with_merge(&self, src_gid: &str, dst_gid: &str) -> (f32, f32, f32) {
        let mut merged_ids = self.groups[dst_gid].component_ids.clone();
        merged_ids.extend(self.groups[src_gid].component_ids.iter().cloned());
        let merged_centroid =
            SparseVec::centroid(merged_ids.iter().map(|id| &self.components[id].embedding));

        let mut groups: Vec<(&[String], &SparseVec)> = Vec::new();
        for (gid, g) in &self.groups {
            if gid != src_gid && gid != dst_gid && !g.component_ids.is_empty() {
                groups.push((&g.component_ids, &g.centroid));
            }
        }
        groups.push((merged_ids.as_slice(), &merged_centroid));
        self.evaluate_partition_scores(&groups)
    }

    fn evaluate_partition_scores(&self, groups: &[(&[String], &SparseVec)]) -> (f32, f32, f32) {
        let k = groups.len();
        if k == 0 {
            return (0.0, 0.0, 0.0);
        }
        let mut total_n = 0usize;
        let mut sum_sq = 0usize;
        for (members, _) in groups {
            total_n += members.len();
            sum_sq += members.len() * members.len();
        }
        if total_n == 0 || sum_sq == 0 {
            return (0.0, 0.0, 0.0);
        }

        // Eq. (2): SparsityScore(P) = N^2 / (K * sum_k n_k^2)
        let sparsity = (total_n as f32).powi(2) / ((k as f32) * (sum_sq as f32));

        // Eq. (3): SemScore(P) with robust median/MAD Gaussian separation penalty g(s_k).
        let g_weights = if k <= 1 {
            vec![1.0f32; k]
        } else {
            let mut s_vals = Vec::with_capacity(k);
            for i in 0..k {
                let mut max_sim = f32::NEG_INFINITY;
                for j in 0..k {
                    if i == j {
                        continue;
                    }
                    let sim = groups[i].1.cosine(groups[j].1);
                    if sim > max_sim {
                        max_sim = sim;
                    }
                }
                s_vals.push(max_sim.max(0.0));
            }
            let mut s_sorted = s_vals.clone();
            let s_bar = median(&mut s_sorted);
            let mut devs: Vec<f32> = s_vals.iter().map(|s| (s - s_bar).abs()).collect();
            let sigma = median(&mut devs) + 1e-6;
            let denom = 2.0 * sigma * sigma;
            s_vals
                .into_iter()
                .map(|s| {
                    let diff = s - s_bar;
                    (-(diff * diff) / denom).exp()
                })
                .collect()
        };

        let mut sem_sum = 0.0f32;
        for ((members, centroid), g_w) in groups.iter().zip(g_weights) {
            let cohesion = members
                .iter()
                .filter_map(|id| self.components.get(id))
                .map(|c| c.embedding.cosine(centroid))
                .sum::<f32>()
                / (members.len() as f32);
            sem_sum += cohesion * g_w;
        }
        let sem_score = sem_sum / (k as f32);

        // Eq. (1): f(P) = SparsityScore(P) + SemScore(P)
        (sparsity, sem_score, sparsity + sem_score)
    }
}

fn median(values: &mut [f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f32::total_cmp);
    let mid = values.len() / 2;
    if values.len().is_multiple_of(2) {
        0.5 * (values[mid - 1] + values[mid])
    } else {
        values[mid]
    }
}

fn label_for_group(members: &[&MemoryComponent]) -> String {
    if members.is_empty() {
        return "empty".into();
    }
    let mut weights: BTreeMap<&str, f32> = BTreeMap::new();
    for m in members {
        for (term, &w) in &m.embedding.entries {
            if !term.chars().all(|c| c.is_ascii_digit()) {
                *weights.entry(term.as_str()).or_insert(0.0) += w;
            }
        }
    }
    let mut ranked: Vec<(&str, f32)> = weights.into_iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    if ranked.is_empty() {
        return format!("{}:{}", members[0].kind, members[0].id);
    }
    ranked
        .into_iter()
        .take(3)
        .map(|(term, _)| term)
        .collect::<Vec<_>>()
        .join(", ")
}
