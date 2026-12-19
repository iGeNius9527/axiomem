//! Stratified Datalog supersession and bounded multi-hop fact-graph retrieval.
//!
//! Designed for evaluating Axiomem against open-source conflict-resolution
//! benchmarks (such as `MemoryAgentBench` `Conflict_Resolution`) without
//! introducing external runtime dependencies.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::time::Instant;

use axiomem_ontology::{OntologySpec, Rules};
use axiomem_retrieval::{
    estimate_tokens, ComponentKind, HierarchicalMemory, MemoryComponent, RawEntry, RetrievalConfig,
    Segment, TfIdfCharWordEmbedder,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::BenchError;

/// Default maximum BFS hop depth from matched seed entities.
pub const DEFAULT_MAX_HOPS: usize = 4;

/// Maximum inverse-edge fan-out considered at seed depth (`depth == 0`) before treating a node as a hub.
pub const MAX_INVERSE_FANOUT: usize = 8;

/// Maximum distinct incoming subjects allowed when traversing inverse edges at intermediate depths (`depth >= 1`).
pub const MAX_INTERMEDIATE_INVERSE_SUBJECTS: usize = 2;

/// Maximum total facts returned per graph arm for a single query.
pub const MAX_RETURNED_FACTS: usize = 64;

/// A single sequential assertion `[seq, rel, subj, obj]`.
pub type FactTuple = (u64, String, String, String);

/// Maximum token budget allocated to Stage II adaptive fallback over unmatched lines.
pub const MAX_UNMATCHED_FALLBACK_TOKENS: usize = 120;

/// Input payload accepted by `axiomem query-facts <input.json>`.
#[derive(Debug, Clone, Deserialize)]
pub struct FactGraphRequest {
    pub facts: Vec<FactTuple>,
    pub queries: Vec<FactQuery>,
    #[serde(default)]
    pub unmatched_lines: Vec<(u64, String)>,
}

/// One entity-seeded multi-hop query against both the active ontology graph
/// and the append-only ablation graph.
#[derive(Debug, Clone, Deserialize)]
pub struct FactQuery {
    pub id: String,
    pub question: String,
    #[serde(default = "default_max_hops")]
    pub max_hops: usize,
}

fn default_max_hops() -> usize {
    DEFAULT_MAX_HOPS
}

/// Serialized output returned by [`run_fact_queries`].
#[derive(Debug, Clone, Serialize)]
pub struct FactGraphResponse {
    pub ontology_id: String,
    pub ontology_fingerprint: String,
    pub total_facts: usize,
    pub active_count: usize,
    pub superseded_count: usize,
    pub reasoner_ms: u64,
    pub results: Vec<FactQueryResult>,
}

/// Retrieved context subgraphs for a single query under both arms.
#[derive(Debug, Clone, Serialize)]
pub struct FactQueryResult {
    pub id: String,
    pub seeds: Vec<String>,
    pub active_facts: Vec<FactTuple>,
    pub append_only_facts: Vec<FactTuple>,
    pub superseded_on_active_entities: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback_lines: Vec<String>,
}

fn fact_supersession_rules() -> Result<Rules, BenchError> {
    let mut base = BTreeMap::new();
    base.insert(
        "stated".to_string(),
        vec![
            "FactId".to_string(),
            "Rel".to_string(),
            "Entity".to_string(),
            "Entity".to_string(),
        ],
    );
    base.insert(
        "newer".to_string(),
        vec!["FactId".to_string(), "FactId".to_string()],
    );

    let mut derived = BTreeMap::new();
    derived.insert("superseded".to_string(), vec!["FactId".to_string()]);
    derived.insert(
        "active".to_string(),
        vec![
            "FactId".to_string(),
            "Rel".to_string(),
            "Entity".to_string(),
            "Entity".to_string(),
        ],
    );

    let spec = OntologySpec {
        id: "axiomem-fact-supersession/1".to_string(),
        types: vec![
            "FactId".to_string(),
            "Rel".to_string(),
            "Entity".to_string(),
        ],
        base,
        derived,
        rules: vec![
            json!([1, "override", "superseded old", "newer cur old"]),
            json!([
                2,
                "live",
                "active id rel s o",
                "stated id rel s o",
                "!superseded id"
            ]),
        ],
    };

    Ok(Rules::compile(spec)?)
}

struct GraphIndex {
    facts: Vec<FactTuple>,
    forward: HashMap<String, Vec<usize>>,
    inverse: HashMap<String, Vec<usize>>,
}

impl GraphIndex {
    fn build(mut facts: Vec<FactTuple>) -> Self {
        // Order newest first so fan-out caps always retain the most recent writes.
        facts.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut forward: HashMap<String, Vec<usize>> = HashMap::new();
        let mut inverse: HashMap<String, Vec<usize>> = HashMap::new();
        for (idx, (_seq, _rel, subj, obj)) in facts.iter().enumerate() {
            forward.entry(subj.clone()).or_default().push(idx);
            inverse.entry(obj.clone()).or_default().push(idx);
        }
        Self {
            facts,
            forward,
            inverse,
        }
    }

    fn bfs_retrieve(&self, seeds: &[String], max_hops: usize) -> Vec<FactTuple> {
        let mut visited_nodes: HashSet<String> = HashSet::new();
        let mut collected_idx: BTreeSet<usize> = BTreeSet::new();
        let mut queue: VecDeque<(String, usize)> = VecDeque::new();

        for seed in seeds {
            if visited_nodes.insert(seed.clone()) {
                queue.push_back((seed.clone(), 0));
            }
        }

        while let Some((node, depth)) = queue.pop_front() {
            if depth >= max_hops {
                continue;
            }
            if let Some(out_edges) = self.forward.get(&node) {
                for &idx in out_edges.iter().take(MAX_RETURNED_FACTS) {
                    collected_idx.insert(idx);
                    let next = &self.facts[idx].3;
                    if visited_nodes.insert(next.clone()) {
                        queue.push_back((next.clone(), depth + 1));
                    }
                    if collected_idx.len() >= MAX_RETURNED_FACTS {
                        break;
                    }
                }
            }
            if collected_idx.len() >= MAX_RETURNED_FACTS {
                break;
            }
            // Skip expanding through high-degree object hubs (e.g. countries or languages)
            // to prevent unrelated entity fan-out from crowding out relevant multi-hop paths.
            // Count distinct incoming subjects symmetrically so active and append-only graphs
            // explore the same entity neighborhood.
            if let Some(in_edges) = self.inverse.get(&node) {
                let distinct_subjects: HashSet<&str> = in_edges
                    .iter()
                    .map(|&idx| self.facts[idx].2.as_str())
                    .collect();
                let limit = if depth == 0 {
                    MAX_INVERSE_FANOUT
                } else {
                    MAX_INTERMEDIATE_INVERSE_SUBJECTS
                };
                if distinct_subjects.len() <= limit {
                    for &idx in in_edges {
                        collected_idx.insert(idx);
                        let prev = &self.facts[idx].2;
                        if visited_nodes.insert(prev.clone()) {
                            queue.push_back((prev.clone(), depth + 1));
                        }
                        if collected_idx.len() >= MAX_RETURNED_FACTS {
                            break;
                        }
                    }
                }
            }
            if collected_idx.len() >= MAX_RETURNED_FACTS {
                break;
            }
        }

        let mut out: Vec<FactTuple> = collected_idx
            .into_iter()
            .map(|idx| self.facts[idx].clone())
            .collect();
        // Present chronologically so causal history reads naturally.
        out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        out
    }
}

struct EntityMatcher {
    /// Sorted by lowercase byte length descending, then lexicographically.
    entries: Vec<(String, Vec<String>)>,
}

impl EntityMatcher {
    fn from_facts(facts: &[FactTuple]) -> Self {
        let mut by_lower: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (_seq, _rel, subj, obj) in facts {
            for ent in [subj, obj] {
                let trimmed = ent.trim();
                if trimmed.chars().count() >= 3 {
                    by_lower
                        .entry(trimmed.to_lowercase())
                        .or_default()
                        .insert(trimmed.to_string());
                }
            }
        }
        let mut entries: Vec<(String, Vec<String>)> = by_lower
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().collect()))
            .collect();
        entries.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
        Self { entries }
    }

    fn match_seeds(&self, question: &str) -> Vec<String> {
        let q_lower = question.to_lowercase();
        let bytes = q_lower.as_bytes();
        let mut claimed: Vec<(usize, usize)> = Vec::new();
        let mut matched_entities: BTreeSet<String> = BTreeSet::new();

        for (ent_lower, originals) in &self.entries {
            if !q_lower.contains(ent_lower.as_str()) {
                continue;
            }
            for (start, m) in q_lower.match_indices(ent_lower.as_str()) {
                let end = start + m.len();
                if !is_boundary_before(&q_lower, start)
                    || !is_boundary_after(&q_lower, end, bytes.len())
                {
                    continue;
                }
                if claimed.iter().any(|&(cs, ce)| !(end <= cs || start >= ce)) {
                    continue;
                }
                claimed.push((start, end));
                for orig in originals {
                    matched_entities.insert(orig.clone());
                }
                break;
            }
        }

        matched_entities.into_iter().collect()
    }
}

fn is_boundary_before(text: &str, start: usize) -> bool {
    if start == 0 {
        return true;
    }
    text[..start]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric())
}

fn is_boundary_after(text: &str, end: usize, len: usize) -> bool {
    if end >= len {
        return true;
    }
    text[end..]
        .chars()
        .next()
        .is_none_or(|c| !c.is_alphanumeric())
}

/// Runs stratified Datalog supersession over `req.facts` and answers every
/// query using both the active ontology graph and the append-only control graph.
pub fn run_fact_queries(req: &FactGraphRequest) -> Result<FactGraphResponse, BenchError> {
    let t0 = Instant::now();
    let rules = fact_supersession_rules()?;

    // Sort chronologically so supersession chains match sequence order regardless of input order.
    let mut ordered: Vec<(usize, FactTuple)> = req.facts.iter().cloned().enumerate().collect();
    ordered.sort_by(|a, b| a.1 .0.cmp(&b.1 .0).then_with(|| a.0.cmp(&b.0)));

    let mut base_facts: Vec<(Vec<String>, String)> = Vec::with_capacity(ordered.len());
    let mut id_to_seq: HashMap<String, u64> = HashMap::with_capacity(ordered.len());
    let mut by_key: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();

    for (idx, (seq, rel, subj, obj)) in &ordered {
        let fact_id = format!("f{idx}");
        id_to_seq.insert(fact_id.clone(), *seq);
        base_facts.push((
            vec![
                "stated".to_string(),
                fact_id.clone(),
                rel.clone(),
                subj.clone(),
                obj.clone(),
            ],
            format!("seq:{seq}"),
        ));
        by_key
            .entry((rel.clone(), subj.clone()))
            .or_default()
            .push(fact_id);
    }

    // Link every newer write to the previous write for the same (rel, subj) key.
    for ids in by_key.values() {
        for pair in ids.windows(2) {
            base_facts.push((
                vec!["newer".to_string(), pair[1].clone(), pair[0].clone()],
                "supersede_chain".to_string(),
            ));
        }
    }

    let model = rules.run(base_facts)?;
    let reasoner_ms = t0.elapsed().as_millis() as u64;

    let mut active_facts: Vec<FactTuple> = Vec::with_capacity(model.facts_of("active").len());
    for atom in model.facts_of("active") {
        let seq = id_to_seq[&atom[1]];
        active_facts.push((seq, atom[2].clone(), atom[3].clone(), atom[4].clone()));
    }
    let superseded_count = model.facts_of("superseded").len();

    let all_facts: Vec<FactTuple> = ordered.into_iter().map(|(_, f)| f).collect();
    let active_idx = GraphIndex::build(active_facts.clone());
    let append_idx = GraphIndex::build(all_facts.clone());
    let matcher = EntityMatcher::from_facts(&all_facts);

    // Precompute superseded sequence IDs and (subj, overridden_obj) guards for safe fallback.
    let active_by_key: HashMap<(&str, &str), &str> = active_facts
        .iter()
        .map(|(_, rel, subj, obj)| ((rel.as_str(), subj.as_str()), obj.as_str()))
        .collect();
    let superseded_seqs: HashSet<u64> = model
        .facts_of("superseded")
        .iter()
        .map(|atom| id_to_seq[&atom[1]])
        .collect();
    let superseded_pairs: Vec<(String, String)> = all_facts
        .iter()
        .filter_map(|(_, rel, subj, obj)| {
            let active_obj = active_by_key.get(&(rel.as_str(), subj.as_str()))?;
            if active_obj.eq_ignore_ascii_case(obj) {
                None
            } else if subj.chars().count() >= 3 && obj.chars().count() >= 3 {
                Some((subj.to_lowercase(), obj.to_lowercase()))
            } else {
                None
            }
        })
        .collect();
    let mut fallback_index: Option<HierarchicalMemory> = None;

    let mut results = Vec::with_capacity(req.queries.len());
    for q in &req.queries {
        let seeds = matcher.match_seeds(&q.question);
        let hops = if q.max_hops == 0 {
            DEFAULT_MAX_HOPS
        } else {
            q.max_hops
        };
        let active_sub = active_idx.bfs_retrieve(&seeds, hops);
        let append_sub = append_idx.bfs_retrieve(&seeds, hops);

        let active_set: HashSet<&FactTuple> = active_sub.iter().collect();
        let superseded_on_active_entities = append_sub
            .iter()
            .filter(|f| !active_set.contains(f))
            .count();

        let fallback_lines =
            if !req.unmatched_lines.is_empty() && (active_sub.len() <= 1 || seeds.is_empty()) {
                let index = fallback_index.get_or_insert_with(|| {
                    build_unmatched_fallback_index(
                        &req.unmatched_lines,
                        &superseded_seqs,
                        &superseded_pairs,
                    )
                });
                retrieve_unmatched_fallback(index, &q.question, MAX_UNMATCHED_FALLBACK_TOKENS)
            } else {
                Vec::new()
            };

        results.push(FactQueryResult {
            id: q.id.clone(),
            seeds,
            active_facts: active_sub,
            append_only_facts: append_sub,
            superseded_on_active_entities,
            fallback_lines,
        });
    }

    Ok(FactGraphResponse {
        ontology_id: rules.id().to_string(),
        ontology_fingerprint: rules.fingerprint().to_string(),
        total_facts: all_facts.len(),
        active_count: active_idx.facts.len(),
        superseded_count,
        reasoner_ms,
        results,
    })
}

fn contains_superseded_pair(line: &str, superseded_pairs: &[(String, String)]) -> bool {
    let lower = line.to_lowercase();
    superseded_pairs
        .iter()
        .any(|(subj, old_obj)| lower.contains(subj.as_str()) && lower.contains(old_obj.as_str()))
}

fn build_unmatched_fallback_index(
    unmatched_lines: &[(u64, String)],
    superseded_seqs: &HashSet<u64>,
    superseded_pairs: &[(String, String)],
) -> HierarchicalMemory {
    let mut mem = HierarchicalMemory::new(RetrievalConfig {
        default_token_budget: MAX_UNMATCHED_FALLBACK_TOKENS,
        max_backbone_groups: 3,
        max_backbone_components: 4,
        ..RetrievalConfig::default()
    });
    let safe_lines: Vec<(usize, String)> = unmatched_lines
        .iter()
        .filter(|(seq, line)| {
            let trimmed = line.trim();
            !trimmed.is_empty()
                && !superseded_seqs.contains(seq)
                && !contains_superseded_pair(trimmed, superseded_pairs)
        })
        .map(|(seq, line)| (*seq as usize, format!("[unmatched-ctx] {}", line.trim())))
        .collect();

    let corpus: Vec<&str> = safe_lines.iter().map(|(_, t)| t.as_str()).collect();
    let embedder = TfIdfCharWordEmbedder::fit(&corpus);
    mem.set_embedder(embedder.clone());

    let mut raw_ids = Vec::with_capacity(safe_lines.len());
    let mut min_seq = usize::MAX;
    let mut max_seq = 0usize;
    for (idx, (seq, labeled)) in safe_lines.iter().enumerate() {
        let id = format!("u-{seq}-{idx}");
        min_seq = min_seq.min(*seq);
        max_seq = max_seq.max(*seq);
        raw_ids.push(id.clone());
        mem.add_raw_entry(RawEntry {
            id: id.clone(),
            seq: *seq,
            timestamp: String::new(),
            topic: "unmatched".to_string(),
            text: labeled.clone(),
            active: true,
        });
    }
    if !raw_ids.is_empty() {
        mem.add_segment(Segment {
            id: "seg:unmatched".to_string(),
            topic: "unmatched".to_string(),
            start_seq: min_seq,
            end_seq: max_seq,
            raw_entry_ids: raw_ids,
            text: String::new(),
        });
    }
    for (idx, (seq, labeled)) in safe_lines.into_iter().enumerate() {
        let id = format!("u-{seq}-{idx}");
        let embedding = embedder.embed_text(&labeled);
        mem.insert_component(MemoryComponent {
            id,
            seq,
            kind: ComponentKind::Event,
            segment_id: "seg:unmatched".to_string(),
            maker: format!("seq#{seq}"),
            text: labeled,
            active: true,
            tags: vec!["unmatched".to_string()],
            embedding,
            detail_entry_ids: Vec::new(),
        });
    }
    mem
}

fn retrieve_unmatched_fallback(
    index: &HierarchicalMemory,
    question: &str,
    token_budget: usize,
) -> Vec<String> {
    let result = index.search(question, Some(token_budget));
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut used_tokens = 0usize;
    for comp in result.selected_components {
        if comp.score <= 0.0 || !seen.insert(comp.text.clone()) {
            continue;
        }
        let cost = estimate_tokens(&comp.text) + 1;
        if used_tokens + cost > token_budget {
            break;
        }
        used_tokens += cost;
        out.push(comp.text);
    }
    for entry in result.expanded_entries {
        if !seen.insert(entry.text.clone()) {
            continue;
        }
        let cost = estimate_tokens(&entry.text) + 1;
        if used_tokens + cost > token_budget {
            break;
        }
        used_tokens += cost;
        out.push(entry.text);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stratified_supersession_and_multihop_retrieval() {
        let req = FactGraphRequest {
            facts: vec![
                (
                    1,
                    "born_city".into(),
                    "Ada Lovelace".into(),
                    "London".into(),
                ),
                (2, "capital".into(), "London".into(), "England".into()),
                (
                    3,
                    "capital".into(),
                    "London".into(),
                    "United Kingdom".into(),
                ),
                (
                    4,
                    "spouse".into(),
                    "Ada Lovelace".into(),
                    "William King".into(),
                ),
            ],
            queries: vec![FactQuery {
                id: "q1".into(),
                question: "Which country has the capital where Ada Lovelace was born?".into(),
                max_hops: 3,
            }],
            unmatched_lines: vec![],
        };

        let resp = run_fact_queries(&req).unwrap();
        assert_eq!(resp.total_facts, 4);
        assert_eq!(resp.active_count, 3);
        assert_eq!(resp.superseded_count, 1);
        assert_eq!(resp.results[0].seeds, vec!["Ada Lovelace"]);
        assert!(resp.results[0]
            .active_facts
            .iter()
            .any(|f| f.0 == 3 && f.3 == "United Kingdom"));
        assert!(!resp.results[0]
            .active_facts
            .iter()
            .any(|f| f.0 == 2 && f.3 == "England"));
        assert!(resp.results[0]
            .append_only_facts
            .iter()
            .any(|f| f.0 == 2 && f.3 == "England"));
        assert_eq!(resp.results[0].superseded_on_active_entities, 1);
    }

    #[test]
    fn boundary_matching_avoids_partial_word_hits() {
        let req = FactGraphRequest {
            facts: vec![
                (1, "capital".into(), "Canada".into(), "Ottawa".into()),
                (2, "born_city".into(), "Ada".into(), "London".into()),
            ],
            queries: vec![FactQuery {
                id: "q1".into(),
                question: "What is the capital of Canada?".into(),
                max_hops: 2,
            }],
            unmatched_lines: vec![],
        };
        let resp = run_fact_queries(&req).unwrap();
        assert_eq!(resp.results[0].seeds, vec!["Canada"]);
    }

    #[test]
    fn inverse_fanout_skips_high_degree_hubs() {
        let mut facts = vec![(
            1,
            "citizen_country".into(),
            "Target".into(),
            "Utopia".into(),
        )];
        for i in 0..12 {
            facts.push((
                10 + i,
                "citizen_country".into(),
                format!("Person{i}"),
                "Utopia".into(),
            ));
        }
        let req = FactGraphRequest {
            facts,
            queries: vec![FactQuery {
                id: "q1".into(),
                question: "Tell me about Target.".into(),
                max_hops: 3,
            }],
            unmatched_lines: vec![],
        };
        let resp = run_fact_queries(&req).unwrap();
        // Forward edge Target -> Utopia is included; 13 incoming edges on Utopia are skipped.
        assert_eq!(resp.results[0].active_facts.len(), 1);
        assert_eq!(resp.results[0].active_facts[0].2, "Target");
    }

    #[test]
    fn intermediate_depth_suppresses_lateral_inverse_fanout() {
        let req = FactGraphRequest {
            facts: vec![
                // depth 0 -> depth 1 bridge: Seed -> Hub (3 distinct subjects point to Hub -> skip inverse at depth 1)
                (1, "born_city".into(), "Seed".into(), "Hub".into()),
                (2, "born_city".into(), "Other1".into(), "Hub".into()),
                (3, "born_city".into(), "Other2".into(), "Hub".into()),
                // depth 0 -> depth 1 -> depth 2 narrow inverse bridge (2 distinct subjects -> allowed)
                (4, "author".into(), "WorkA".into(), "Bridge".into()),
                (5, "author".into(), "WorkB".into(), "Bridge".into()),
                (6, "spouse".into(), "Seed".into(), "Bridge".into()),
            ],
            queries: vec![FactQuery {
                id: "q1".into(),
                question: "Tell me about Seed.".into(),
                max_hops: 3,
            }],
            unmatched_lines: vec![],
        };
        let resp = run_fact_queries(&req).unwrap();
        let active = &resp.results[0].active_facts;
        // Other1 and Other2 must NOT leak in via Hub (3 distinct incoming subjects > 2).
        assert!(!active.iter().any(|f| f.2 == "Other1" || f.2 == "Other2"));
        // WorkA and WorkB point to Bridge (3 distinct incoming subjects total including Seed? Wait: Seed, WorkA, WorkB = 3!).
        // Check: with 3 total subjects pointing to Bridge, strict distinct_subjects <= 2 skips Bridge inverse too.
        assert_eq!(active.len(), 2);

        // With only 2 distinct subjects pointing to SmallBridge (Seed and Peer), Peer IS traversed.
        let req2 = FactGraphRequest {
            facts: vec![
                (1, "spouse".into(), "Seed".into(), "SmallBridge".into()),
                (2, "spouse".into(), "Peer".into(), "SmallBridge".into()),
            ],
            queries: vec![FactQuery {
                id: "q2".into(),
                question: "Tell me about Seed.".into(),
                max_hops: 3,
            }],
            unmatched_lines: vec![],
        };
        let resp2 = run_fact_queries(&req2).unwrap();
        assert!(resp2.results[0].active_facts.iter().any(|f| f.2 == "Peer"));
    }

    #[test]
    fn unmatched_fallback_expands_uncertainty_without_leaking_superseded_pairs() {
        let req = FactGraphRequest {
            facts: vec![
                (1, "capital".into(), "Zephyria".into(), "Oldburg".into()),
                (2, "capital".into(), "Zephyria".into(), "Newhaven".into()),
            ],
            queries: vec![FactQuery {
                id: "q_missing_entity".into(),
                question: "Which treaty protects the harbor of Borealis?".into(),
                max_hops: 3,
            }],
            unmatched_lines: vec![
                (
                    10,
                    "Note: Zephyria once listed Oldburg in an archaic atlas.".into(),
                ),
                (
                    11,
                    "Borealis harbor is protected by the Meridian Maritime Treaty.".into(),
                ),
            ],
        };
        let resp = run_fact_queries(&req).unwrap();
        let fb = &resp.results[0].fallback_lines;
        assert!(
            fb.iter()
                .any(|ln| ln.starts_with("[unmatched-ctx]") && ln.contains("Meridian Maritime")),
            "expected safe unmatched fallback line, got {fb:?}"
        );
        assert!(
            !fb.iter().any(|ln| ln.contains("Oldburg")),
            "superseded (subj, old_obj) must be filtered out: {fb:?}"
        );
        // Verify JSON backward compatibility when `unmatched_lines` is omitted.
        let minimal: FactGraphRequest = serde_json::from_str(
            r#"{"facts": [[1, "capital", "A", "B"]], "queries": [{"id": "q", "question": "A?"}]}"#,
        )
        .unwrap();
        assert!(minimal.unmatched_lines.is_empty());
    }
}
