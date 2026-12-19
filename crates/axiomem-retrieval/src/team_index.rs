//! Adapters projecting Axiomem [`World`] / [`TeamStore`] states and flat
//! `(seq, rel, subj, obj)` fact streams into [`HierarchicalMemory`].
//!
//! Superseded artifacts, voided/revoked/retired evidence, withdrawn or obsolete
//! reviews, and superseded adoptions are detached (`active = false`) so active
//! retrieval never surfaces stale claims as current truth, while preserving
//! auditability and `#seq` Maker's Marks.

use std::collections::{BTreeMap, BTreeSet};

use axiomem_core::{AdoptionStatus, AxiomemError, Event, TeamStore, World};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::embed::{ConfiguredEmbedder, Embedder, EmbedderMode, TfIdfCharWordEmbedder};
use crate::hierarchy::{
    ComponentKind, HierarchicalMemory, HierarchyStats, MemoryComponent, RawEntry, RetrievalConfig,
    Segment,
};
use crate::retrieve::{CoverageUncertaintyEstimator, RetrievalResult, UncertaintyEstimator};

/// Hierarchical memory index built from a projected Axiomem [`World`].
#[derive(Debug, Clone)]
pub struct TeamMemoryIndex {
    pub memory: HierarchicalMemory,
    pub embedder: TfIdfCharWordEmbedder,
    pub configured_embedder: ConfiguredEmbedder,
    pub uncertainty: CoverageUncertaintyEstimator,
    pub at_seq: usize,
}

struct DraftComponent {
    id: String,
    seq: usize,
    kind: ComponentKind,
    segment_id: String,
    maker: String,
    text: String,
    active: bool,
    tags: Vec<String>,
}

impl TeamMemoryIndex {
    /// Decouples a materialized [`World`] using the default [`EmbedderMode::TfIdf`] backend.
    pub fn from_world(world: &World, config: RetrievalConfig) -> Self {
        Self::from_world_with_mode(world, config, EmbedderMode::TfIdf)
    }

    /// Decouples a materialized [`World`] using the requested zero-LLM [`EmbedderMode`].
    pub fn from_world_with_mode(
        world: &World,
        config: RetrievalConfig,
        mode: EmbedderMode,
    ) -> Self {
        Self::build_internal(world, config, mode, None)
    }

    /// Decouples a materialized [`World`] and embeds components with a custom [`Embedder`].
    ///
    /// Pass the same `embedder` to [`Self::search_with`] when querying this index.
    pub fn from_world_with_embedder(
        world: &World,
        config: RetrievalConfig,
        embedder: &dyn Embedder,
    ) -> Self {
        Self::build_internal(world, config, EmbedderMode::TfIdf, Some(embedder))
    }

    fn build_internal(
        world: &World,
        config: RetrievalConfig,
        mode: EmbedderMode,
        custom_embedder: Option<&dyn Embedder>,
    ) -> Self {
        let at_seq = world.history.last().map(|e| e.seq).unwrap_or(0);
        let mut memory = HierarchicalMemory::new(config);
        let mut raw_entries: Vec<RawEntry> = Vec::new();
        let mut event_segment: BTreeMap<String, String> = BTreeMap::new();
        let mut task_default_segment: BTreeMap<String, String> = BTreeMap::new();

        // 1. Build raw entries and group contiguous runs by task/topic into segments.
        let mut current_topic: Option<String> = None;
        let mut current_run: Vec<RawEntry> = Vec::new();
        let flush_run =
            |run: &mut Vec<RawEntry>,
             memory: &mut HierarchicalMemory,
             event_segment: &mut BTreeMap<String, String>,
             task_default_segment: &mut BTreeMap<String, String>| {
                if run.is_empty() {
                    return;
                }
                let topic = run[0].topic.clone();
                let start_seq = run[0].seq;
                let end_seq = run[run.len() - 1].seq;
                let seg_id = format!("seg:{topic}:{start_seq}-{end_seq}");
                let active_lines: Vec<String> = run
                    .iter()
                    .filter(|r| r.active)
                    .map(|r| format!("[#{}] {}", r.seq, r.text))
                    .collect();
                let raw_entry_ids: Vec<String> = run.iter().map(|r| r.id.clone()).collect();
                for r in run.iter() {
                    event_segment.insert(r.id.clone(), seg_id.clone());
                    memory.add_raw_entry(r.clone());
                }
                task_default_segment
                    .entry(topic.clone())
                    .or_insert_with(|| seg_id.clone());
                memory.add_segment(Segment {
                    id: seg_id,
                    topic,
                    start_seq,
                    end_seq,
                    raw_entry_ids,
                    text: active_lines.join(" | "),
                });
                run.clear();
            };

        for e in &world.history {
            let topic = event_topic(e);
            let active = is_event_active(world, e);
            let entry = RawEntry {
                id: e.id.clone(),
                seq: e.seq,
                timestamp: e.time.clone(),
                topic: topic.clone(),
                text: summarize_event(e),
                active,
            };
            if current_topic.as_deref() != Some(topic.as_str()) {
                flush_run(
                    &mut current_run,
                    &mut memory,
                    &mut event_segment,
                    &mut task_default_segment,
                );
                current_topic = Some(topic);
            }
            raw_entries.push(entry.clone());
            current_run.push(entry);
        }
        flush_run(
            &mut current_run,
            &mut memory,
            &mut event_segment,
            &mut task_default_segment,
        );

        let mut drafts: Vec<DraftComponent> = Vec::new();
        let mut emitted_event_ids: BTreeSet<String> = BTreeSet::new();

        // 2. Planned task constraints (goal, criteria, requires, live state).
        let plan_seq: BTreeMap<&str, usize> = world
            .history
            .iter()
            .filter(|e| e.op == "plan")
            .map(|e| (e.id.as_str(), e.seq))
            .collect();
        for (task_id, spec) in &world.tasks {
            let seq = plan_seq.get(spec.plan_id.as_str()).copied().unwrap_or(0);
            let seg_id = task_default_segment
                .get(task_id)
                .or_else(|| event_segment.get(&spec.plan_id))
                .cloned()
                .unwrap_or_default();
            let req = if spec.requires.is_empty() {
                "none".to_string()
            } else {
                spec.requires.join(", ")
            };
            drafts.push(DraftComponent {
                id: format!("task:{task_id}"),
                seq,
                kind: ComponentKind::Constraint,
                segment_id: seg_id,
                maker: spec.plan_id.clone(),
                text: format!(
                    "task {task_id} state={} goal={} criteria={} requires={req}",
                    world.state(task_id),
                    spec.goal,
                    spec.criteria
                ),
                active: true,
                tags: vec![task_id.clone(), world.state(task_id).to_ascii_lowercase()],
            });
        }

        // 3. Artifacts and checkpoints from `world.records`.
        for (rec_id, e) in &world.records {
            let task = e
                .data
                .get("task")
                .and_then(Value::as_str)
                .unwrap_or("global");
            let is_focus = world.focus.get(task).map(String::as_str) == Some(rec_id.as_str());
            let is_stale = world.model.has(&["stale", rec_id]);
            let kind = if e.op == "submit" {
                ComponentKind::Artifact
            } else {
                ComponentKind::Checkpoint
            };
            let mut tags = vec![task.to_string(), e.op.clone()];
            if is_stale {
                tags.push("stale".into());
            } else if !is_focus {
                tags.push("superseded".into());
            }
            drafts.push(DraftComponent {
                id: rec_id.clone(),
                seq: e.seq,
                kind,
                segment_id: event_segment.get(rec_id).cloned().unwrap_or_default(),
                maker: format!("{}#{}", e.actor, e.seq),
                text: summarize_event(e),
                active: is_focus,
                tags,
            });
            emitted_event_ids.insert(rec_id.clone());
        }

        // 4. Primary attestations and citations from `world.evidence`.
        for (ev_id, e) in &world.evidence.primary {
            let task = e
                .data
                .get("task")
                .and_then(Value::as_str)
                .unwrap_or("global");
            let voided_by = world.evidence.voided.get(ev_id);
            let mut tags = vec![task.to_string(), "attest".into()];
            if let Some(slot) = e.data.get("slot").and_then(Value::as_str) {
                tags.push(slot.to_string());
            }
            if let Some(res) = e.data.get("result").and_then(Value::as_str) {
                tags.push(res.to_string());
            }
            if let Some(v) = voided_by {
                tags.push(format!("voided_by:{v}"));
            }
            drafts.push(DraftComponent {
                id: ev_id.clone(),
                seq: e.seq,
                kind: ComponentKind::Attestation,
                segment_id: event_segment.get(ev_id).cloned().unwrap_or_default(),
                maker: format!("{}#{}", e.actor, e.seq),
                text: summarize_event(e),
                active: voided_by.is_none(),
                tags,
            });
            emitted_event_ids.insert(ev_id.clone());
        }

        for (cite_id, e) in &world.evidence.copies {
            let task = e
                .data
                .get("task")
                .and_then(Value::as_str)
                .unwrap_or("global");
            let orig = world.evidence.original(cite_id);
            let voided = world.evidence.voided.contains_key(&orig);
            let mut tags = vec![task.to_string(), "cite".into(), format!("root:{orig}")];
            if voided {
                tags.push("voided".into());
            }
            drafts.push(DraftComponent {
                id: cite_id.clone(),
                seq: e.seq,
                kind: ComponentKind::Attestation,
                segment_id: event_segment.get(cite_id).cloned().unwrap_or_default(),
                maker: format!("{}#{}", e.actor, e.seq),
                text: summarize_event(e),
                active: !voided,
                tags,
            });
            emitted_event_ids.insert(cite_id.clone());
        }

        // 5. Retirements (including retroactive late retirements from events[at..known]).
        for ((task, root), e) in &world.evidence.retired {
            let seg_id = event_segment
                .get(&e.id)
                .or_else(|| task_default_segment.get(task))
                .cloned()
                .unwrap_or_default();
            drafts.push(DraftComponent {
                id: e.id.clone(),
                seq: e.seq,
                kind: ComponentKind::Retirement,
                segment_id: seg_id,
                maker: format!("{}#{}", e.actor, e.seq),
                text: summarize_event(e),
                active: true,
                tags: vec![task.clone(), "retire".into(), root.clone()],
            });
            emitted_event_ids.insert(e.id.clone());
        }

        // 6. Reviews (excluding withdrawn, obsolete votes, and reviews on superseded artifacts).
        for (rev_id, e) in &world.reviews {
            let task = e
                .data
                .get("task")
                .and_then(Value::as_str)
                .unwrap_or("global");
            let artifact = e.data.get("artifact").and_then(Value::as_str).unwrap_or("");
            let withdrawn = world.removed.contains_key(rev_id);
            let obsolete = world.evidence.obsolete_vote(e);
            let on_focus = world.focus.get(task).map(String::as_str) == Some(artifact);
            let mut tags = vec![task.to_string(), "review".into()];
            if let Some(v) = e.data.get("verdict").and_then(Value::as_str) {
                tags.push(v.to_string());
            }
            if withdrawn {
                tags.push("withdrawn".into());
            }
            if obsolete {
                tags.push("obsolete".into());
            }
            if !on_focus {
                tags.push("superseded".into());
            }
            drafts.push(DraftComponent {
                id: rev_id.clone(),
                seq: e.seq,
                kind: ComponentKind::Review,
                segment_id: event_segment.get(rev_id).cloned().unwrap_or_default(),
                maker: format!("{}#{}", e.actor, e.seq),
                text: summarize_event(e),
                active: !withdrawn && !obsolete && on_focus,
                tags,
            });
            emitted_event_ids.insert(rev_id.clone());
        }

        // 7. Scoped cross-task adoptions.
        for link in world.adoptions.values() {
            let status = world.adoption_status(link);
            let active = matches!(status, AdoptionStatus::Active);
            let status_tag = format!("{status:?}").to_ascii_lowercase();
            drafts.push(DraftComponent {
                id: link.event_id.clone(),
                seq: link.adopted_at_seq,
                kind: ComponentKind::Adoption,
                segment_id: event_segment
                    .get(&link.event_id)
                    .cloned()
                    .unwrap_or_default(),
                maker: format!("{}#{}", link.adopted_by, link.adopted_at_seq),
                text: format!(
                    "adoption task={} source_task={} finding={} purpose={} status={status_tag}",
                    link.task, link.source_task, link.finding, link.purpose
                ),
                active,
                tags: vec![link.task.clone(), link.source_task.clone(), status_tag],
            });
            emitted_event_ids.insert(link.event_id.clone());
        }

        // 8. Remaining ownership/handoff/lifecycle events not already captured above.
        for e in &world.history {
            if emitted_event_ids.contains(&e.id) || e.op == "plan" {
                continue;
            }
            let kind = match e.op.as_str() {
                "assign" | "takeover" | "offer" | "accept" | "cancel" => ComponentKind::Handoff,
                "retire" => ComponentKind::Retirement,
                _ => ComponentKind::Event,
            };
            let task = event_topic(e);
            drafts.push(DraftComponent {
                id: e.id.clone(),
                seq: e.seq,
                kind,
                segment_id: event_segment.get(&e.id).cloned().unwrap_or_default(),
                maker: format!("{}#{}", e.actor, e.seq),
                text: summarize_event(e),
                active: is_event_active(world, e),
                tags: vec![task, e.op.clone()],
            });
        }

        // Fit deterministic TF-IDF over all component texts + active raw entries.
        let mut corpus: Vec<&str> = drafts.iter().map(|d| d.text.as_str()).collect();
        for entry in raw_entries.iter().filter(|e| e.active) {
            corpus.push(entry.text.as_str());
        }
        let embedder = TfIdfCharWordEmbedder::fit(&corpus);
        let configured_embedder = ConfiguredEmbedder::fit_mode(mode, &corpus);
        let uncertainty =
            CoverageUncertaintyEstimator::from_idf(embedder.idf().clone(), embedder.default_idf());
        memory.set_embedder(embedder.clone());
        memory.set_configured_embedder(configured_embedder.clone());

        let active_embedder: &dyn Embedder = match custom_embedder {
            Some(custom) => custom,
            None => &configured_embedder,
        };
        for d in drafts {
            let embedding = active_embedder.embed(&d.text);
            memory.insert_component(MemoryComponent {
                id: d.id,
                seq: d.seq,
                kind: d.kind,
                segment_id: d.segment_id,
                maker: d.maker,
                text: d.text,
                active: d.active,
                tags: d.tags,
                embedding,
                detail_entry_ids: Vec::new(),
            });
        }

        Self {
            memory,
            embedder,
            configured_embedder,
            uncertainty,
            at_seq,
        }
    }

    /// Runs two-stage retrieval against this world snapshot using the configured embedder.
    pub fn search(&self, query: &str, token_budget: Option<usize>) -> RetrievalResult {
        self.memory.search_with(
            query,
            &self.configured_embedder,
            &self.uncertainty,
            token_budget,
        )
    }

    /// Runs two-stage retrieval using custom embedder and uncertainty plugins.
    pub fn search_with(
        &self,
        query: &str,
        embedder: &dyn Embedder,
        uncertainty: &dyn UncertaintyEstimator,
        token_budget: Option<usize>,
    ) -> RetrievalResult {
        self.memory
            .search_with(query, embedder, uncertainty, token_budget)
    }

    /// Runs the flat cosine top-k baseline over raw entries (`active_only` for fair comparison).
    pub fn flat_topk_retrieve(
        &self,
        query: &str,
        k: usize,
        token_budget: usize,
        active_only: bool,
    ) -> RetrievalResult {
        self.memory.flat_topk_retrieve_with(
            query,
            &self.configured_embedder,
            k,
            token_budget,
            active_only,
        )
    }

    /// Returns current hierarchy statistics for this indexed world.
    pub fn stats(&self) -> HierarchyStats {
        self.memory.stats()
    }
}

/// Projects `store` at `(at, known)`, builds a [`TeamMemoryIndex`] with [`EmbedderMode::TfIdf`],
/// and runs Stage I/II search.
pub fn search_store(
    store: &TeamStore,
    query: &str,
    at: Option<usize>,
    known: Option<usize>,
    config: RetrievalConfig,
) -> Result<RetrievalResult, AxiomemError> {
    search_store_with_mode(store, query, at, known, config, EmbedderMode::TfIdf)
}

/// Projects `store` at `(at, known)`, builds a [`TeamMemoryIndex`] using `mode`,
/// and runs Stage I/II search.
pub fn search_store_with_mode(
    store: &TeamStore,
    query: &str,
    at: Option<usize>,
    known: Option<usize>,
    config: RetrievalConfig,
    mode: EmbedderMode,
) -> Result<RetrievalResult, AxiomemError> {
    let (_head, _t, _k, world) = store.project_world(at, known)?;
    let index = TeamMemoryIndex::from_world_with_mode(&world, config, mode);
    Ok(index.search(query, None))
}

/// Structured triple entry for [`FactStreamIndex`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactTriple {
    pub id: String,
    pub seq: usize,
    pub rel: String,
    pub subj: String,
    pub obj: String,
    pub active: bool,
}

/// Hierarchical index over `(seq, rel, subj, obj)` triples plus optional unparsed raw lines.
#[derive(Debug, Clone)]
pub struct FactStreamIndex {
    pub memory: HierarchicalMemory,
    pub embedder: TfIdfCharWordEmbedder,
    pub uncertainty: CoverageUncertaintyEstimator,
    fact_seq: BTreeMap<String, usize>,
}

impl FactStreamIndex {
    /// Builds a hierarchical index over triples and optional raw context lines
    /// `(seq, topic, line)`.
    ///
    /// Raw lines sharing a `seq` with any inactive fact are marked inactive so
    /// Stage II expansion cannot leak superseded facts.
    pub fn build(
        facts: &[FactTriple],
        raw_lines: &[(usize, String, String)],
        config: RetrievalConfig,
    ) -> Self {
        let mut memory = HierarchicalMemory::new(config);
        let mut fact_seq = BTreeMap::new();
        let mut superseded_seqs = BTreeSet::new();
        for f in facts {
            fact_seq.insert(f.id.clone(), f.seq);
            if !f.active {
                superseded_seqs.insert(f.seq);
            }
        }

        let mut seg_by_topic: BTreeMap<String, (usize, usize, Vec<String>, Vec<String>)> =
            BTreeMap::new();
        for (idx, (seq, topic, line)) in raw_lines.iter().enumerate() {
            let entry_id = format!("raw-{seq}-{idx}");
            let active = !superseded_seqs.contains(seq);
            let labeled = format!("[unstructured context] {line}");
            memory.add_raw_entry(RawEntry {
                id: entry_id.clone(),
                seq: *seq,
                timestamp: String::new(),
                topic: topic.clone(),
                text: labeled.clone(),
                active,
            });
            let seg = seg_by_topic
                .entry(topic.clone())
                .or_insert_with(|| (*seq, *seq, Vec::new(), Vec::new()));
            seg.0 = seg.0.min(*seq);
            seg.1 = seg.1.max(*seq);
            seg.2.push(entry_id);
            if active {
                seg.3.push(labeled);
            }
        }

        for (topic, (start_seq, end_seq, raw_ids, active_texts)) in seg_by_topic {
            memory.add_segment(Segment {
                id: format!("seg:{topic}"),
                topic,
                start_seq,
                end_seq,
                raw_entry_ids: raw_ids,
                text: active_texts.join(" | "),
            });
        }

        let mut fact_texts = Vec::with_capacity(facts.len());
        for f in facts {
            fact_texts.push(format!("{} {} {}", f.subj, f.rel, f.obj));
        }
        let mut corpus: Vec<&str> = fact_texts.iter().map(String::as_str).collect();
        for entry in memory.raw_entries.values().filter(|e| e.active) {
            corpus.push(entry.text.as_str());
        }
        let embedder = TfIdfCharWordEmbedder::fit(&corpus);
        let uncertainty =
            CoverageUncertaintyEstimator::from_idf(embedder.idf().clone(), embedder.default_idf());
        memory.set_embedder(embedder.clone());

        for (f, text) in facts.iter().zip(fact_texts) {
            let seg_id = if memory.segments.contains_key(&format!("seg:{}", f.subj)) {
                format!("seg:{}", f.subj)
            } else if memory.segments.contains_key(&format!("seg:{}", f.rel)) {
                format!("seg:{}", f.rel)
            } else {
                String::new()
            };
            let detail_entry_ids: Vec<String> = memory
                .raw_entries
                .values()
                .filter(|entry| entry.active && entry.seq == f.seq)
                .map(|entry| entry.id.clone())
                .collect();
            let embedding = embedder.embed(&text);
            memory.insert_component(MemoryComponent {
                id: f.id.clone(),
                seq: f.seq,
                kind: ComponentKind::Fact,
                segment_id: seg_id,
                maker: format!("seq#{}", f.seq),
                text,
                active: f.active,
                tags: vec![f.rel.clone(), f.subj.clone()],
                embedding,
                detail_entry_ids,
            });
        }

        Self {
            memory,
            embedder,
            uncertainty,
            fact_seq,
        }
    }

    /// Detaches a superseded fact and deactivates raw lines sharing its sequence
    /// if no other active fact remains at that sequence.
    pub fn supersede_fact(&mut self, fact_id: &str) -> bool {
        let detached = self.memory.detach_superseded(fact_id);
        if !detached {
            return false;
        }
        if let Some(&seq) = self.fact_seq.get(fact_id) {
            let still_active_at_seq = self
                .memory
                .components
                .values()
                .any(|c| c.active && c.seq == seq);
            if !still_active_at_seq {
                let mut touched_topics = BTreeSet::new();
                for entry in self.memory.raw_entries.values_mut() {
                    if entry.seq == seq && entry.active {
                        entry.active = false;
                        touched_topics.insert(entry.topic.clone());
                    }
                }
                for topic in touched_topics {
                    let seg_id = format!("seg:{topic}");
                    if let Some(seg) = self.memory.segments.get(&seg_id).cloned() {
                        let active_lines: Vec<String> = seg
                            .raw_entry_ids
                            .iter()
                            .filter_map(|eid| self.memory.raw_entries.get(eid))
                            .filter(|e| e.active)
                            .map(|e| e.text.clone())
                            .collect();
                        if let Some(target) = self.memory.segments.get_mut(&seg_id) {
                            target.text = active_lines.join(" | ");
                        }
                    }
                }
            }
        }
        true
    }

    /// Runs default two-stage retrieval over active facts and active unstructured context.
    pub fn search(&self, query: &str, token_budget: Option<usize>) -> RetrievalResult {
        self.memory
            .search_with(query, &self.embedder, &self.uncertainty, token_budget)
    }

    /// Returns hierarchy statistics for this fact stream.
    pub fn stats(&self) -> HierarchyStats {
        self.memory.stats()
    }
}

fn event_topic(e: &Event) -> String {
    if let Some(task) = e.data.get("task").and_then(Value::as_str) {
        return task.to_string();
    }
    if let Some(src) = e.data.get("source_task").and_then(Value::as_str) {
        return src.to_string();
    }
    if e.op == "plan" {
        return "plan".to_string();
    }
    "global".to_string()
}

fn is_event_active(world: &World, e: &Event) -> bool {
    let task = e.data.get("task").and_then(Value::as_str).unwrap_or("");
    match e.op.as_str() {
        "plan" => true,
        "assign" | "takeover" | "accept" => {
            world.owner.get(task).map(|(_, ev_id)| ev_id.as_str()) == Some(e.id.as_str())
        }
        "offer" => world.offers.get(task).map(|ev| ev.id.as_str()) == Some(e.id.as_str()),
        "cancel" => false,
        "checkpoint" | "submit" => world.focus.get(task).map(String::as_str) == Some(e.id.as_str()),
        "review" => {
            let artifact = e.data.get("artifact").and_then(Value::as_str).unwrap_or("");
            let on_focus = world.focus.get(task).map(String::as_str) == Some(artifact);
            on_focus && !world.removed.contains_key(&e.id) && !world.evidence.obsolete_vote(e)
        }
        "withdraw" | "revoke" | "retire" | "reopen" => true,
        "attest" => !world.evidence.voided.contains_key(&e.id),
        "cite" => {
            let orig = world.evidence.original(&e.id);
            !world.evidence.voided.contains_key(&orig)
        }
        "adopt" => world
            .adoptions
            .values()
            .find(|l| l.event_id == e.id)
            .is_some_and(|l| matches!(world.adoption_status(l), AdoptionStatus::Active)),
        _ => true,
    }
}

fn summarize_event(e: &Event) -> String {
    let d = e.data.as_object();
    let get = |key: &str| d.and_then(|m| m.get(key)).and_then(Value::as_str);
    match e.op.as_str() {
        "plan" => {
            let task_list = d
                .and_then(|m| m.get("tasks"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|t| t.get("id").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            format!("plan tasks=[{task_list}] by {}", e.actor)
        }
        "assign" | "takeover" => format!(
            "{} task={} to={} reason={}",
            e.op,
            get("task").unwrap_or(""),
            get("to").unwrap_or(""),
            get("reason").unwrap_or("")
        ),
        "offer" => format!(
            "offer task={} to={} checkpoint={} reason={}",
            get("task").unwrap_or(""),
            get("to").unwrap_or(""),
            get("checkpoint").unwrap_or(""),
            get("reason").unwrap_or("")
        ),
        "accept" => format!(
            "accept task={} offer={} by={}",
            get("task").unwrap_or(""),
            get("offer").unwrap_or(""),
            e.actor
        ),
        "cancel" => format!("cancel task={}", get("task").unwrap_or("")),
        "checkpoint" => format!(
            "checkpoint task={} progress={} next_step={} content={}",
            get("task").unwrap_or(""),
            get("progress").unwrap_or(""),
            get("next_step").unwrap_or(""),
            get("content").unwrap_or("")
        ),
        "submit" => format!(
            "submit task={} summary={} content={}",
            get("task").unwrap_or(""),
            get("summary").unwrap_or(""),
            get("content").unwrap_or("")
        ),
        "review" => format!(
            "review task={} artifact={} verdict={} reason={}",
            get("task").unwrap_or(""),
            get("artifact").unwrap_or(""),
            get("verdict").unwrap_or(""),
            get("reason").unwrap_or("")
        ),
        "withdraw" => format!(
            "withdraw task={} review={} reason={}",
            get("task").unwrap_or(""),
            get("review").unwrap_or(""),
            get("reason").unwrap_or("")
        ),
        "reopen" => format!(
            "reopen task={} reason={}",
            get("task").unwrap_or(""),
            get("reason").unwrap_or("")
        ),
        "attest" => format!(
            "attest task={} artifact={} slot={} result={} evidence={} replaces={}",
            get("task").unwrap_or(""),
            get("artifact").unwrap_or(""),
            get("slot").unwrap_or(""),
            get("result").unwrap_or(""),
            get("evidence").unwrap_or(""),
            get("replaces").unwrap_or("none")
        ),
        "cite" => format!(
            "cite task={} source={} note={}",
            get("task").unwrap_or(""),
            get("source").unwrap_or(""),
            get("note").unwrap_or("")
        ),
        "revoke" => format!(
            "revoke task={} evidence={} reason={}",
            get("task").unwrap_or(""),
            get("evidence").unwrap_or(""),
            get("reason").unwrap_or("")
        ),
        "retire" => format!(
            "retire task={} root={} reason={}",
            get("task").unwrap_or(""),
            get("root").unwrap_or(""),
            get("reason").unwrap_or("")
        ),
        "adopt" => format!(
            "adopt task={} source_task={} finding={} purpose={}",
            get("task").unwrap_or(""),
            get("source_task").unwrap_or(""),
            get("finding").unwrap_or(""),
            get("purpose").unwrap_or("")
        ),
        other => format!("{other} by {} data={}", e.actor, e.data),
    }
}
