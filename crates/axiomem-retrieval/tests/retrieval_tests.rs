use axiomem_core::demo::research_scenario;
use axiomem_core::TeamStore;
use axiomem_retrieval::{
    estimate_tokens, search_store, tokenize, ComponentKind, CoverageUncertaintyEstimator, Embedder,
    FactStreamIndex, FactTriple, HierarchicalMemory, MemoryComponent, RawEntry, RetrievalConfig,
    Segment, SparseVec, StopReason, TeamMemoryIndex, TfIdfCharWordEmbedder, UncertaintyEstimator,
};
use tempfile::tempdir;

fn make_component(
    id: &str,
    seq: usize,
    seg_id: &str,
    text: &str,
    embedder: &dyn Embedder,
) -> MemoryComponent {
    MemoryComponent {
        id: id.to_string(),
        seq,
        kind: ComponentKind::Fact,
        segment_id: seg_id.to_string(),
        maker: format!("actor#{seq}"),
        text: text.to_string(),
        active: true,
        tags: vec![],
        embedding: embedder.embed(text),
    }
}

#[test]
fn test_fano_bound_enforcement_splits_correlated_components() {
    let config = RetrievalConfig {
        max_group_size: 12,
        attach_threshold: 0.55,
        split_cluster_threshold: 0.65,
        enable_split: true,
        enable_merge: true,
        ..RetrievalConfig::default()
    };
    let docs: Vec<String> = (0..36)
        .map(|i| {
            let subtopic = match i % 3 {
                0 => "alpha cohort replay metric",
                1 => "beta cohort latency metric",
                _ => "gamma cohort retention metric",
            };
            format!("synthetic observation {subtopic} shared benchmark signal sample_{i}")
        })
        .collect();
    let doc_refs: Vec<&str> = docs.iter().map(String::as_str).collect();
    let embedder = TfIdfCharWordEmbedder::fit(&doc_refs);

    let mut mem = HierarchicalMemory::new(config.clone());
    mem.set_embedder(embedder.clone());
    for (i, text) in docs.iter().enumerate() {
        mem.insert_component(make_component(
            &format!("c{i}"),
            i + 1,
            "seg:bench",
            text,
            &embedder,
        ));
    }

    let stats = mem.stats();
    assert_eq!(stats.num_active_components, 36);
    assert!(
        stats.num_groups >= 3,
        "expected >= 3 groups for 36 items with cap 12, got {}",
        stats.num_groups
    );
    assert!(
        stats.max_group_len <= 12,
        "Fano bound violated: max_group_len={}",
        stats.max_group_len
    );
    assert!(
        mem.active_groups()
            .iter()
            .all(|g| g.component_ids.len() <= 12),
        "every active group must satisfy len <= 12"
    );
    assert!(
        stats.reassignment_ratio > 0.0,
        "splitting must record dynamic reassignments, got {}",
        stats.reassignment_ratio
    );
    assert!(stats.sparsity_score > 0.0 && stats.sparsity_score <= 1.0 + 1e-5);
    assert!(stats.sem_score > 0.0);
    assert!((stats.objective_score - (stats.sparsity_score + stats.sem_score)).abs() < 1e-5);
}

#[test]
fn test_fano_bound_holds_even_for_identical_vectors() {
    let config = RetrievalConfig {
        max_group_size: 12,
        enable_split: true,
        enable_merge: true,
        ..RetrievalConfig::default()
    };
    let embedder = TfIdfCharWordEmbedder::new();
    let mut mem = HierarchicalMemory::new(config);
    for i in 0..31 {
        mem.insert_component(make_component(
            &format!("dup{i}"),
            i + 1,
            "seg:dup",
            "identical telemetry heartbeat ok",
            &embedder,
        ));
    }
    let stats = mem.stats();
    assert_eq!(stats.num_active_components, 31);
    assert!(stats.max_group_len <= 12);
    assert!(stats.num_groups >= 3);
    assert!(stats.reassignment_ratio > 0.0);
}

#[test]
fn test_singleton_merge_improves_or_preserves_objective_and_respects_cap() {
    let base_texts = [
        "database shard cluster replication quorum health alert lag",
        "database shard cluster replication quorum health alert timeout",
        "database shard cluster replication quorum health alert retry",
        "database shard cluster replication quorum health alert recovery",
        "frontend typography button theme spacing css",
    ];
    let embedder = TfIdfCharWordEmbedder::fit(&base_texts);

    // Without merge, high attach_threshold keeps every document as a singleton.
    let no_merge_cfg = RetrievalConfig {
        max_group_size: 3,
        attach_threshold: 0.99,
        merge_threshold: 0.65,
        enable_split: false,
        enable_merge: false,
        ..RetrievalConfig::default()
    };
    let mut unmerged = HierarchicalMemory::new(no_merge_cfg);
    for (i, text) in base_texts.iter().enumerate() {
        unmerged.insert_component(make_component(
            &format!("m{i}"),
            i + 1,
            "seg:db",
            text,
            &embedder,
        ));
    }
    assert_eq!(unmerged.active_groups().len(), 5);

    // With merge enabled, similar singletons consolidate while honoring max_group_size = 3.
    let merge_cfg = RetrievalConfig {
        max_group_size: 3,
        attach_threshold: 0.99,
        merge_threshold: 0.65,
        enable_split: false,
        enable_merge: true,
        ..RetrievalConfig::default()
    };
    let mut merged = HierarchicalMemory::new(merge_cfg);
    for (i, text) in base_texts.iter().enumerate() {
        merged.insert_component(make_component(
            &format!("m{i}"),
            i + 1,
            "seg:db",
            text,
            &embedder,
        ));
    }
    let stats = merged.stats();
    assert!(
        stats.num_groups < 5,
        "expected singleton merge to consolidate groups, got {}",
        stats.num_groups
    );
    assert!(
        stats.max_group_len <= 3,
        "singleton merge must respect max_group_size=3, got {}",
        stats.max_group_len
    );
    assert!(stats.dynamic_reassignments > 0);

    // Merging an extra singleton into an uneven [2, 1] layout strictly improves Eq. (1).
    let uneven_cfg = RetrievalConfig {
        max_group_size: 4,
        attach_threshold: 0.99,
        merge_threshold: 0.99,
        enable_split: false,
        enable_merge: false,
        ..RetrievalConfig::default()
    };
    let docs_uneven = [
        "alpha beta gamma delta epsilon one",
        "alpha beta gamma delta epsilon two",
        "alpha beta gamma delta epsilon three",
        "zeta eta theta iota kappa unrelated",
    ];
    let emb_uneven = TfIdfCharWordEmbedder::fit(&docs_uneven);
    let mut mem_eq = HierarchicalMemory::new(RetrievalConfig {
        attach_threshold: 0.60,
        merge_threshold: 0.99,
        enable_merge: true,
        ..uneven_cfg
    });
    mem_eq.insert_component(make_component("u1", 1, "s", docs_uneven[0], &emb_uneven));
    mem_eq.insert_component(make_component("u2", 2, "s", docs_uneven[1], &emb_uneven));
    mem_eq.insert_component(make_component("u3", 3, "s", docs_uneven[2], &emb_uneven));
    mem_eq.insert_component(make_component("u4", 4, "s", docs_uneven[3], &emb_uneven));
    let mut mem_no_merge_eq = HierarchicalMemory::new(RetrievalConfig {
        attach_threshold: 0.60,
        merge_threshold: 0.99,
        enable_merge: false,
        ..mem_eq.config.clone()
    });
    mem_no_merge_eq.insert_component(make_component("u1", 1, "s", docs_uneven[0], &emb_uneven));
    mem_no_merge_eq.insert_component(make_component("u2", 2, "s", docs_uneven[1], &emb_uneven));
    mem_no_merge_eq.insert_component(make_component("u3", 3, "s", docs_uneven[2], &emb_uneven));
    mem_no_merge_eq.insert_component(make_component("u4", 4, "s", docs_uneven[3], &emb_uneven));
    assert!(
        mem_eq.stats().objective_score + 1e-5 >= mem_no_merge_eq.stats().objective_score,
        "Eq. (1)-guided merge must preserve or improve objective ({} vs {})",
        mem_eq.stats().objective_score,
        mem_no_merge_eq.stats().objective_score
    );
}

#[test]
fn test_supersession_detachment_excludes_component_from_search() {
    let docs = [
        "cohort C refute initial swapped columns",
        "cohort C support corrected columns verified",
        "cohort B support independent replication",
    ];
    let embedder = TfIdfCharWordEmbedder::fit(&docs);
    let mut mem = HierarchicalMemory::new(RetrievalConfig::default());
    mem.set_embedder(embedder.clone());

    mem.insert_component(make_component(
        "contrary",
        16,
        "seg:claim",
        docs[0],
        &embedder,
    ));
    mem.insert_component(make_component("fix", 17, "seg:claim", docs[1], &embedder));
    mem.insert_component(make_component(
        "replicate",
        9,
        "seg:claim",
        docs[2],
        &embedder,
    ));

    assert!(mem.detach_superseded("contrary"));
    // Calling detach twice is idempotent and returns false.
    assert!(!mem.detach_superseded("contrary"));

    // Preserved for auditability, excluded from active groups and retrieval.
    assert_eq!(mem.superseded_components().len(), 1);
    assert_eq!(mem.superseded_components()[0].id, "contrary");
    assert!(mem.component_group_id("contrary").is_none());

    let res = mem.search("cohort C refute swapped columns", Some(250));
    assert!(
        res.selected_components.iter().all(|c| c.id != "contrary"),
        "detached component must never be returned by active search"
    );
    assert!(res.superseded_excluded_count >= 1);
    assert!(
        res.selected_components.iter().any(|c| c.id == "fix"),
        "active replacement should still be retrieved"
    );
}

#[test]
fn test_eq4_stage1_diversity_suppresses_near_duplicates() {
    let docs = [
        "replay rate cohort A verified metric report",
        "replay rate cohort A verified metric summary",
        "replay rate cohort A verified metric table",
        "integer rounding bug half up patch",
        "integer rounding bug half up test",
    ];
    let embedder = TfIdfCharWordEmbedder::fit(&docs);
    let cfg = RetrievalConfig {
        attach_threshold: 0.55,
        max_backbone_groups: 2,
        max_backbone_components: 2,
        enable_merge: false,
        ..RetrievalConfig::default()
    };
    let mut mem = HierarchicalMemory::new(cfg);
    mem.set_embedder(embedder.clone());

    mem.insert_component(make_component("dup1", 1, "seg:a", docs[0], &embedder));
    mem.insert_component(make_component("dup2", 2, "seg:a", docs[1], &embedder));
    mem.insert_component(make_component("dup3", 3, "seg:a", docs[2], &embedder));
    mem.insert_component(make_component("round1", 4, "seg:b", docs[3], &embedder));
    mem.insert_component(make_component("round2", 5, "seg:b", docs[4], &embedder));

    let qv = embedder.embed("replay rate cohort A integer rounding bug");
    let (groups, comps) = mem.select_backbone(&qv);

    assert_eq!(groups.len(), 2);
    assert_eq!(comps.len(), 2);
    let picked_ids: Vec<&str> = comps.iter().map(|c| c.id.as_str()).collect();
    assert!(
        picked_ids.iter().any(|id| id.starts_with("dup")),
        "expected one replay-rate component, got {picked_ids:?}"
    );
    assert!(
        picked_ids.iter().any(|id| id.starts_with("round")),
        "expected one complementary rounding component instead of duplicate, got {picked_ids:?}"
    );
}

#[test]
fn test_eq5_stage2_stops_early_and_respects_token_budget() {
    let docs = [
        "alpha baseline summary",
        "unrelated filler text repeating nothing new about the query topic",
        "alpha beta gamma detail providing new query facts",
    ];
    let embedder = TfIdfCharWordEmbedder::fit(&docs);
    let cfg = RetrievalConfig {
        min_uncertainty_reduction: 0.05,
        default_token_budget: 250,
        ..RetrievalConfig::default()
    };
    let mut mem = HierarchicalMemory::new(cfg.clone());
    mem.set_embedder(embedder.clone());

    mem.insert_component(make_component("c1", 1, "seg:s1", docs[0], &embedder));
    mem.add_raw_entry(RawEntry {
        id: "r-noise".into(),
        seq: 2,
        timestamp: String::new(),
        topic: "s1".into(),
        text: docs[1].into(),
        active: true,
    });
    mem.add_raw_entry(RawEntry {
        id: "r-dup".into(),
        seq: 3,
        timestamp: String::new(),
        topic: "s1".into(),
        text: "alpha baseline summary".into(),
        active: true,
    });
    mem.add_segment(Segment {
        id: "seg:s1".into(),
        topic: "s1".into(),
        start_seq: 1,
        end_seq: 3,
        raw_entry_ids: vec!["r-noise".into(), "r-dup".into()],
        text: String::new(),
    });

    // Only zero-delta candidates remain -> must stop early with UncertaintyBelowThreshold.
    let res_stop = mem.search("alpha omega delta", Some(250));
    assert_eq!(
        res_stop.stopped_reason,
        StopReason::UncertaintyBelowThreshold
    );
    assert!(res_stop.expanded_entries.is_empty());
    assert!(res_stop.expanded_segments.is_empty());

    // Now add an informative raw entry that covers "beta" and "gamma".
    mem.add_raw_entry(RawEntry {
        id: "r-info".into(),
        seq: 4,
        timestamp: String::new(),
        topic: "s1".into(),
        text: docs[2].into(),
        active: true,
    });
    mem.segments
        .get_mut("seg:s1")
        .unwrap()
        .raw_entry_ids
        .push("r-info".into());

    let res_expand = mem.search("alpha beta gamma", Some(250));
    assert!(
        res_expand.uncertainty_after < res_expand.uncertainty_before,
        "informative expansion must reduce uncertainty ({} -> {})",
        res_expand.uncertainty_before,
        res_expand.uncertainty_after
    );
    assert!(res_expand.expanded_entries.iter().any(|e| e.id == "r-info"));
    assert!(res_expand.estimated_tokens <= 250);

    // Tiny budget blocks expansion cleanly with TokenBudgetExhausted.
    let tight_budget = estimate_tokens(&res_stop.rendered_context) + 1;
    let res_budget = mem.search("alpha beta gamma", Some(tight_budget));
    assert_eq!(res_budget.stopped_reason, StopReason::TokenBudgetExhausted);
    assert!(res_budget.expanded_entries.is_empty());
    assert!(res_budget.estimated_tokens <= tight_budget + 1);
}

#[test]
fn test_team_memory_index_and_search_store_on_research_scenario() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("research.db");
    let scenario = research_scenario();
    scenario.apply(&db_path, None).unwrap();

    let store = TeamStore::open(&db_path, "lead").unwrap();

    // Horizon (18, 18): `contrary` (seq 16) is voided by `fix` (seq 17).
    let res18 = search_store(
        &store,
        "cohort C labC contrary fix replay rate",
        Some(18),
        Some(18),
        RetrievalConfig {
            max_backbone_groups: 6,
            max_backbone_components: 12,
            ..RetrievalConfig::default()
        },
    )
    .unwrap();
    assert!(
        res18.selected_components.iter().all(|c| c.id != "contrary"),
        "at=18,known=18 must NOT return superseded 'contrary' as active truth"
    );
    let fix = res18
        .selected_components
        .iter()
        .find(|c| c.id == "fix")
        .expect("active amendment 'fix' should be retrieved");
    assert_eq!(fix.seq, 17);
    assert!(res18.rendered_context.contains("[#17]"));
    assert!(fix.maker.contains("third#17"));

    // Verify compact JSON serializes cleanly and records superseded exclusions.
    let compact = res18.to_compact_json();
    assert!(compact.get("components").is_some());
    assert!(compact.get("stopped_reason").is_some());
    assert!(res18.superseded_excluded_count >= 1);

    // Horizon (24, 24): `removeA` (seq 21) retires `sampleA`, voiding `first` and `alias` and citations.
    let (_h, _t, _k, world24) = store.project_world(Some(24), Some(24)).unwrap();
    let idx24 = TeamMemoryIndex::from_world(&world24, RetrievalConfig::default());
    let res24 = idx24.search("removeA sampleA cohort A withdrawn fix cohort C", Some(400));
    for voided_id in ["contrary", "first", "alias", "copy1", "copy2"] {
        assert!(
            res24.selected_components.iter().all(|c| c.id != voided_id),
            "at=24,known=24 must exclude voided/retired '{voided_id}'"
        );
    }
    let rem = res24
        .selected_components
        .iter()
        .find(|c| c.id == "removeA")
        .expect("retirement event 'removeA' should be active and retrievable");
    assert_eq!(rem.seq, 21);
    assert!(rem.maker.contains("lead#21"));
    assert!(res24.rendered_context.contains("[#21]"));

    // Retroactive horizon (18, 24): late `removeA` must void `sampleA` without importing later `finalPaper`.
    let (_h, _t, _k, world_retro) = store.project_world(Some(18), Some(24)).unwrap();
    let idx_retro = TeamMemoryIndex::from_world(&world_retro, RetrievalConfig::default());
    let res_retro = idx_retro.search("removeA sampleA cohort A finalPaper", Some(400));
    assert!(res_retro
        .selected_components
        .iter()
        .all(|c| c.id != "first"));
    assert!(res_retro
        .selected_components
        .iter()
        .all(|c| c.id != "alias"));
    assert!(res_retro
        .selected_components
        .iter()
        .all(|c| c.id != "finalPaper"));
    assert!(res_retro
        .selected_components
        .iter()
        .any(|c| c.id == "removeA" && c.seq == 21));

    // Flat unfiltered baseline can still see inactive entries for ablation comparison.
    let unfiltered = idx24.flat_topk_retrieve("contrary refute swapped", 10, 500, false);
    assert!(unfiltered
        .expanded_entries
        .iter()
        .any(|e| e.id == "contrary"));
    let filtered = idx24.flat_topk_retrieve("contrary refute swapped", 10, 500, true);
    assert!(filtered.expanded_entries.iter().all(|e| e.id != "contrary"));
}

#[test]
fn test_cjk_identifiers_and_hash_tokenization() {
    let sample =
        "修复 backport_314 位于 statement/174，记忆系统回放率校验 sha256:9f86d081884c7d65 #42";
    let tokens = tokenize(sample);

    for expected in [
        "修复",
        "backport_314",
        "backport",
        "314",
        "statement/174",
        "statement",
        "174",
        "记忆",
        "系统",
        "回放",
        "记忆系",
        "回放率",
        "sha256:9f86d081884c7d65",
        "9f86d081884c7d65",
        "#42",
        "42",
    ] {
        assert!(
            tokens.iter().any(|t| t == expected),
            "expected token '{expected}' in {tokens:?}"
        );
    }

    let corpus = [
        "记忆系统回放率校验 backport_314",
        "日志审计 statement/174 hash 9f86d081884c7d65",
        "unrelated English weather forecast sunny",
    ];
    let embedder = TfIdfCharWordEmbedder::fit(&corpus);
    let q_cjk = embedder.embed("回放率 backport_314");
    assert!((q_cjk.norm() - 1.0).abs() < 1e-5);
    assert!(q_cjk.cosine(&embedder.embed(corpus[0])) > q_cjk.cosine(&embedder.embed(corpus[2])));

    let q_id = embedder.embed("statement/174 9f86d081884c7d65");
    assert!(q_id.cosine(&embedder.embed(corpus[1])) > q_id.cosine(&embedder.embed(corpus[2])));

    let cov = CoverageUncertaintyEstimator::from_corpus(&corpus);
    let u0 = cov.uncertainty("回放率 backport_314", &[]);
    let u1 = cov.uncertainty("回放率 backport_314", &[corpus[0]]);
    assert!((u0 - 1.0).abs() < 1e-5);
    assert!(u1 < u0);
}

#[test]
fn test_fact_stream_index_and_dense_embedder_plugin() {
    struct TinyDenseEmbedder;
    impl Embedder for TinyDenseEmbedder {
        fn embed(&self, text: &str) -> SparseVec {
            let v = if text.contains("alpha") {
                vec![1.0, 0.0]
            } else {
                vec![0.0, 1.0]
            };
            SparseVec::from_dense(&v)
        }
    }

    let facts = vec![
        FactTriple {
            id: "f1".into(),
            seq: 1,
            rel: "located_in".into(),
            subj: "alice".into(),
            obj: "beijing".into(),
            active: false,
        },
        FactTriple {
            id: "f2".into(),
            seq: 2,
            rel: "located_in".into(),
            subj: "alice".into(),
            obj: "shanghai".into(),
            active: true,
        },
        FactTriple {
            id: "f3".into(),
            seq: 3,
            rel: "works_on".into(),
            subj: "alice".into(),
            obj: "axiomem".into(),
            active: true,
        },
    ];
    let raw_lines = vec![
        (
            1,
            "alice".into(),
            "alice moved to beijing originally".into(),
        ),
        (2, "alice".into(), "alice relocated to shanghai".into()),
        (3, "alice".into(), "alice leads axiomem retrieval".into()),
    ];

    let mut index = FactStreamIndex::build(&facts, &raw_lines, RetrievalConfig::default());
    let res = index.search("alice located_in beijing shanghai", Some(300));
    assert!(res.selected_components.iter().all(|c| c.id != "f1"));
    assert!(res.selected_components.iter().any(|c| c.id == "f2"));
    assert!(
        !res.rendered_context.contains("beijing"),
        "Stage II unstructured context must not leak superseded seq 1: {}",
        res.rendered_context
    );

    assert!(index.supersede_fact("f2"));
    let res_after = index.search("alice located_in shanghai axiomem", Some(300));
    assert!(res_after.selected_components.iter().all(|c| c.id != "f2"));
    assert!(!res_after.rendered_context.contains("relocated to shanghai"));

    let dense = TinyDenseEmbedder;
    assert_eq!(dense.embed("alpha").cosine(&dense.embed("alpha test")), 1.0);
    assert_eq!(dense.embed("alpha").cosine(&dense.embed("beta")), 0.0);
}
