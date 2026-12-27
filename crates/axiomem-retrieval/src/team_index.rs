//! Adapters projecting Axiomem [`World`] / [`TeamStore`] states and flat
//! `(seq, rel, subj, obj)` fact streams into [`HierarchicalMemory`].
//!
//! Superseded artifacts, voided/revoked/retired evidence, withdrawn or obsolete
//! reviews, and superseded adoptions are detached (`active = false`) so active
//! retrieval never surfaces stale claims as current truth, while preserving
//! auditability and `#seq` Maker's Marks.

use std::collections::{BTreeMap, BTreeSet};

use axiomem_core::{check_id, require, AdoptionStatus, AxiomemError, Event, TeamStore, World};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::embed::{tokenize, ConfiguredEmbedder, Embedder, EmbedderMode, TfIdfCharWordEmbedder};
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

/// Only the destination's own events and exact usable input records (including
/// their evidence and votes). Never import a source's entire branch or plan.
struct TaskScope<'a> {
    task: &'a str,
    inputs: BTreeSet<String>,
}

impl TaskScope<'_> {
    fn includes(&self, world: &World, event: &Event) -> bool {
        event.data.get("task").and_then(Value::as_str) == Some(self.task)
            || world
                .record_of(event)
                .is_some_and(|id| self.inputs.contains(id))
    }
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
        Self::build_internal(world, config, mode, None, None)
    }

    /// Limits retrieval *before* segment construction, embedding and ranking.
    /// This is a relevance filter for a shared team store, not an access boundary.
    pub fn for_task(
        world: &World,
        task: &str,
        config: RetrievalConfig,
        mode: EmbedderMode,
    ) -> Result<Self, AxiomemError> {
        check_id(task)?;
        require(
            world.tasks.contains_key(task),
            format!("unknown task '{task}'"),
        )?;
        let inputs = world
            .required_inputs(task)
            .into_values()
            .chain(
                world
                    .active_adoptions(task)
                    .map(|link| link.finding.clone()),
            )
            .collect();
        Ok(Self::build_internal(
            world,
            config,
            mode,
            None,
            Some(TaskScope { task, inputs }),
        ))
    }

    /// Decouples a materialized [`World`] and embeds components with a custom [`Embedder`].
    ///
    /// Pass the same `embedder` to [`Self::search_with`] when querying this index.
    pub fn from_world_with_embedder(
        world: &World,
        config: RetrievalConfig,
        embedder: &dyn Embedder,
    ) -> Self {
        Self::build_internal(world, config, EmbedderMode::TfIdf, Some(embedder), None)
    }

    fn build_internal(
        world: &World,
        config: RetrievalConfig,
        mode: EmbedderMode,
        custom_embedder: Option<&dyn Embedder>,
        scope: Option<TaskScope<'_>>,
    ) -> Self {
        let at_seq = world.history.last().map(|e| e.seq).unwrap_or(0);
        let mut memory = HierarchicalMemory::new(config);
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
                let raw_entry_ids: Vec<String> = run.iter().map(|r| r.id.clone()).collect();
                for r in run.drain(..) {
                    event_segment.insert(r.id.clone(), seg_id.clone());
                    memory.add_raw_entry(r);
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
                    // Expand individual entries with event IDs. An aggregate copy
                    // would duplicate the backbone and outlive a later detachment.
                    text: String::new(),
                });
            };

        for e in &world.history {
            if scope.as_ref().is_some_and(|s| !s.includes(world, e)) {
                continue;
            }
            let topic = event_topic(e);
            let active = world.event_status(e).is_active();
            let entry = RawEntry {
                id: e.id.clone(),
                seq: e.seq,
                timestamp: e.time.clone(),
                topic: topic.clone(),
                text: context_text(world, e),
                active,
            };
            if current_topic.as_deref() != Some(topic.as_str())
                || current_run.last().is_some_and(|prev| prev.seq + 1 != e.seq)
            {
                flush_run(
                    &mut current_run,
                    &mut memory,
                    &mut event_segment,
                    &mut task_default_segment,
                );
                current_topic = Some(topic);
            }
            current_run.push(entry);
        }
        flush_run(
            &mut current_run,
            &mut memory,
            &mut event_segment,
            &mut task_default_segment,
        );

        let mut drafts: Vec<DraftComponent> = Vec::new();

        // 2. Planned task constraints (goal, criteria, requires, live state).
        let plan_seq: BTreeMap<&str, usize> = world
            .history
            .iter()
            .filter(|e| e.op == "plan")
            .map(|e| (e.id.as_str(), e.seq))
            .collect();
        for (task_id, spec) in &world.tasks {
            if scope.as_ref().is_some_and(|s| s.task != task_id) {
                continue;
            }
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
                text: single_line(&format!(
                    "task {task_id} state={} goal={} criteria={} requires={req}",
                    world.state(task_id),
                    spec.goal,
                    spec.criteria
                )),
                active: true,
                tags: vec![task_id.clone(), world.state(task_id).to_ascii_lowercase()],
            });
        }

        // All event-backed components reuse their raw entry's eligibility and
        // text, so neither expansion nor the flat baseline can bypass it.
        for e in &world.history {
            let Some(entry) = memory.raw_entries.get(&e.id) else {
                continue;
            };
            if e.op == "plan" {
                continue;
            }
            let (kind, tags) = event_metadata(world, e, entry);
            drafts.push(DraftComponent {
                id: e.id.clone(),
                seq: e.seq,
                kind,
                segment_id: event_segment[&e.id].clone(),
                maker: format!("{}#{}", e.actor, e.seq),
                text: entry.text.clone(),
                active: entry.active,
                tags,
            });
        }

        // A later retirement may invalidate existing evidence. Return just its
        // correction pointer, never the later free-text reason or a future plan.
        for ((task, root), e) in &world.evidence.retired {
            if e.seq <= at_seq
                || scope.as_ref().is_some_and(|s| s.task != task)
                || !world.evidence.voided.values().any(|cause| *cause == e.id)
            {
                continue;
            }
            drafts.push(DraftComponent {
                id: e.id.clone(),
                seq: e.seq,
                kind: ComponentKind::Retirement,
                segment_id: String::new(),
                maker: format!("{}#{}", e.actor, e.seq),
                text: format!("retroactive retire task={task} root={root}"),
                active: true,
                tags: vec![
                    task.clone(),
                    "retire".into(),
                    root.clone(),
                    "retroactive".into(),
                ],
            });
        }

        // Detached records must not bias term weights in a current snapshot.
        // Retellings remain available by ID or mark and through audit. Count
        // each primary once in semantic search regardless of fan-out or depth.
        let reference_only = |d: &DraftComponent| world.evidence.copies.contains_key(&d.id);
        let corpus: Vec<&str> = drafts
            .iter()
            .filter(|d| d.active && !reference_only(d))
            .map(|d| d.text.as_str())
            .collect();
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
            let is_reference = reference_only(&d);
            let embedding = if is_reference {
                Default::default()
            } else {
                active_embedder.embed(&d.text)
            };
            memory.insert_indexed(
                MemoryComponent {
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
                },
                is_reference,
            );
        }

        Self {
            memory,
            embedder,
            configured_embedder,
            uncertainty,
            at_seq,
        }
    }

    // Hash-based dense vectors can fall below the noise floor on short
    // compound source IDs. Expand only a unique match against a live policy
    // root. Ignore copy text and fragments shared across multiple sources.
    fn named_root(&self, query: &str) -> Option<&str> {
        let literal = query.trim();
        if literal.starts_with("id:") || literal.starts_with("[#") {
            return None;
        }
        let words: BTreeSet<_> = tokenize(query).into_iter().collect();
        let roots: BTreeSet<_> = self
            .memory
            .components
            .values()
            .filter(|c| {
                c.active
                    && c.kind == ComponentKind::Attestation
                    && !self.memory.reference_only.contains(&c.id)
            })
            .filter_map(|c| c.tags.iter().find_map(|tag| tag.strip_prefix("root:")))
            .collect();
        let mut matches = roots
            .into_iter()
            .map(|root| {
                let overlap = tokenize(root)
                    .into_iter()
                    .filter(|part| words.contains(part))
                    .count();
                (overlap, root)
            })
            .filter(|(score, _)| *score > 0)
            .collect::<Vec<_>>();
        matches.sort_unstable_by_key(|item| std::cmp::Reverse(item.0));
        let &(score, root) = matches.first()?;
        if matches.get(1).is_some_and(|second| second.0 == score)
            || words.contains(&root.to_ascii_lowercase())
        {
            return None;
        }
        Some(root)
    }

    /// Search words, or resolve a literal `id:fix` or `[#17]` in the active snapshot.
    pub fn search(&self, query: &str, token_budget: Option<usize>) -> RetrievalResult {
        if matches!(self.configured_embedder, ConfiguredEmbedder::Dense(_)) {
            if let Some(root) = self.named_root(query) {
                let vector = self.configured_embedder.embed(&format!("{query} {root}"));
                return self.memory.search_embedded(
                    query,
                    &vector,
                    &self.uncertainty,
                    token_budget,
                );
            }
        }
        self.search_with(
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
        // Require the complete citation syntax. Bare issue numbers such as
        // #132888 and ordinary words that happen to be IDs stay searchable.
        let literal = query.trim();
        if let Some(id) = literal
            .strip_prefix("id:")
            .filter(|id| !id.contains(char::is_whitespace))
        {
            return self
                .memory
                .lookup_reference(query, token_budget, |item| item.id == id);
        }
        if let Some(digits) = literal
            .strip_prefix("[#")
            .and_then(|s| s.strip_suffix(']'))
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        {
            let seq = digits.parse::<usize>().ok();
            return self
                .memory
                .lookup_reference(query, token_budget, |item| Some(item.seq) == seq);
        }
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
    let (_head, _t, _k, world) = store.shared_world(at, known)?;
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

fn event_metadata(world: &World, e: &Event, entry: &RawEntry) -> (ComponentKind, Vec<String>) {
    let mut tags = vec![entry.topic.clone(), e.op.clone()];
    let kind = match e.op.as_str() {
        "submit" => ComponentKind::Artifact,
        "checkpoint" => ComponentKind::Checkpoint,
        "attest" => {
            for key in ["slot", "result"] {
                if let Some(value) = e.data.get(key).and_then(Value::as_str) {
                    tags.push(value.to_string());
                }
            }
            if let Some(v) = world.evidence.voided.get(&e.id) {
                tags.push(format!("voided_by:{v}"));
            }
            ComponentKind::Attestation
        }
        "cite" => {
            let orig = world.evidence.original_id(&e.id);
            tags.push(format!("original:{orig}"));
            if world.evidence.voided.contains_key(orig) {
                tags.push("voided".into());
            }
            ComponentKind::Attestation
        }
        "review" => {
            if let Some(verdict) = e.data.get("verdict").and_then(Value::as_str) {
                tags.push(verdict.to_string());
            }
            if world.removed.contains_key(&e.id) {
                tags.push("withdrawn".into());
            }
            if world.evidence.obsolete_vote(e) {
                tags.push("obsolete".into());
            }
            ComponentKind::Review
        }
        "retire" => {
            if let Some(root) = e.data.get("root").and_then(Value::as_str) {
                tags.push(root.to_string());
            }
            ComponentKind::Retirement
        }
        "adopt" => {
            if let Some(src) = e.data.get("source_task").and_then(Value::as_str) {
                tags.push(src.to_string());
            }
            let status = world
                .adoptions
                .values()
                .find(|l| l.event_id == e.id)
                .map(|link| world.adoption_status(link))
                .unwrap_or(AdoptionStatus::Superseded);
            tags.push(status.as_str().to_string());
            ComponentKind::Adoption
        }
        "assign" | "takeover" | "offer" | "accept" | "cancel" => ComponentKind::Handoff,
        _ => ComponentKind::Event,
    };
    if let Some(root) = world.evidence.source_root(&e.id) {
        tags.push(format!("root:{root}"));
    }
    if let Some(id) = world.record_of(e) {
        if matches!(kind, ComponentKind::Attestation | ComponentKind::Review) {
            tags.push(format!("record:{id}"));
        }
        if world.model.has(&["stale", id]) {
            tags.push("stale".into());
        } else if !world.is_fresh_record(&entry.topic, id) {
            tags.push("superseded".into());
        }
    }
    (kind, tags)
}

/// Keep one rendered line per event even when its body contains marker-like
/// lines. The original bytes remain available through the record query.
fn single_line(text: &str) -> String {
    text.replace('\r', "\\r")
        .replace('\n', "\\n")
        .replace(['\u{85}', '\u{2028}', '\u{2029}'], " ")
}

fn context_text(world: &World, e: &Event) -> String {
    let mut text = single_line(&summarize_event(e));
    if let Some(facts) = e.data.get("facts") {
        text = single_line(&format!("facts={facts} {text}"));
    }
    let Some(id) = world.record_of(e) else {
        return text;
    };
    let task = e.data.get("task").and_then(Value::as_str).unwrap_or("");
    let usable = world.is_usable_record(id);
    let mut provenance = String::new();
    if let Some(root) = world.evidence.source_root(&e.id) {
        provenance = format!("root={root} ");
        let count = world.evidence.citation_count(&e.id);
        if count > 0 {
            provenance.push_str(&format!("citations={count} "));
        }
        if e.op == "cite" {
            provenance.push_str(&format!("original={} ", world.evidence.original_id(&e.id)));
        }
    }
    // A current draft, dissenting vote or failing test is useful context,
    // but only the ontology can authorize an artifact as an input.
    format!(
        "state={} record_usable={usable} {provenance}{text}",
        world.state(task)
    )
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
