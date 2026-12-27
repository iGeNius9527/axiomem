use axiomem_core::demo::research_scenario;
use axiomem_core::TeamStore;
use axiomem_ontology::sha256_hex_bytes;
use axiomem_retrieval::{
    estimate_tokens, search_store, search_store_with_mode, stem_token, tokenize, ComponentKind,
    CoverageUncertaintyEstimator, Embedder, EmbedderMode, FactStreamIndex, FactTriple,
    FnDenseEmbedder, HierarchicalMemory, HybridEmbedder, MemoryComponent, PrecomputedDenseEmbedder,
    RawEntry, RenderStyle, RetrievalConfig, Segment, SemanticHashDenseEmbedder, SparseVec,
    StopReason, TeamMemoryIndex, TfIdfCharWordEmbedder, UncertaintyEstimator,
};
use std::collections::BTreeMap;
use std::str::FromStr;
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
        detail_entry_ids: vec![],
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
fn detachment_also_excludes_matching_raw_details_and_cached_segment_text() {
    let embedder = TfIdfCharWordEmbedder::new();
    let mut memory = HierarchicalMemory::new(RetrievalConfig::default());
    let mut old = make_component("old", 1, "shared", "alpha obsolete", &embedder);
    old.detail_entry_ids = vec!["detail".into(), "common".into()];
    let mut live = make_component("live", 2, "shared", "alpha live", &embedder);
    live.detail_entry_ids = vec!["common".into()];
    for (id, text) in [
        ("old", "alpha withdrawn CODE-111"),
        ("detail", "alpha obsolete CODE-222"),
        ("common", "alpha shared CODE-333"),
    ] {
        memory.add_raw_entry(RawEntry {
            id: id.into(),
            seq: 1,
            timestamp: String::new(),
            topic: "shared".into(),
            text: text.into(),
            active: true,
        });
    }
    memory.add_segment(Segment {
        id: "shared".into(),
        topic: "shared".into(),
        start_seq: 1,
        end_seq: 2,
        raw_entry_ids: vec!["old".into(), "detail".into(), "common".into()],
        text: "alpha obsolete withdrawn CODE-111 CODE-222".into(),
    });
    memory.insert_component(old);
    memory.insert_component(live);
    assert!(memory.detach_superseded("old"));
    let query = "alpha withdrawn obsolete CODE-111 CODE-222 CODE-333";
    for result in [
        memory.search(query, Some(500)),
        memory.flat_topk_retrieve(query, 10, 500),
    ] {
        assert!(
            !result.rendered_context.contains("CODE-111"),
            "{}",
            result.rendered_context
        );
        assert!(
            !result.rendered_context.contains("CODE-222"),
            "{}",
            result.rendered_context
        );
        assert!(result.rendered_context.contains("CODE-333"));
    }
    assert!(memory
        .flat_topk_retrieve_unfiltered(query, 10, 500)
        .rendered_context
        .contains("CODE-222"));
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

#[test]
fn test_stage2_expands_direct_component_detail_when_summary_echoes_query() {
    let summary = "Security reviewer published binding promotion veto conditions for staging.";
    let detail = "Veto activates on any open high-severity CVE-2026-4411 (CVSS 8.4) or missing FIPS-140 attestation.";
    let sibling_dup =
        "Security reviewer published binding promotion veto conditions for staging run #02.";
    let unrelated = "Office cafeteria updated Friday lunch menu 2026-10-02 with seasonal soup.";
    let query = "Under what exact conditions does the reviewer veto promotion?";

    let corpus = [summary, detail, sibling_dup, unrelated];
    let embedder = TfIdfCharWordEmbedder::fit(&corpus);
    let cov = CoverageUncertaintyEstimator::from_corpus(&corpus);

    // Boundary & monotonicity invariants.
    assert_eq!(cov.uncertainty("", &[summary]), 0.0);
    let u0 = cov.uncertainty(query, &[]);
    let u1 = cov.uncertainty(query, &[summary]);
    let u2 = cov.uncertainty(query, &[summary, detail]);
    let u3 = cov.uncertainty(query, &[summary, detail, unrelated]);
    assert!((u0 - 1.0).abs() < 1e-6);
    assert!(
        u1 > 0.25,
        "summary echo should leave specificity deficit: {u1}"
    );
    assert!(
        u2 < u1,
        "anchored detail must reduce specificity uncertainty: {u2} < {u1}"
    );
    assert!(
        u3 <= u2 + 1e-6,
        "uncertainty must be monotonically non-increasing"
    );
    assert!(
        (cov.uncertainty(query, &[summary, unrelated]) - u1).abs() < 1e-6,
        "unrelated filler with zero anchor must contribute delta_u = 0"
    );

    let mut mem = HierarchicalMemory::new(RetrievalConfig {
        default_token_budget: 250,
        min_uncertainty_reduction: 0.01,
        ..RetrievalConfig::default()
    });
    mem.set_embedder(embedder.clone());

    let mut comp = make_component("gate-rule", 10, "seg:gate", summary, &embedder);
    comp.detail_entry_ids = vec!["gate-detail".into()];
    mem.insert_component(comp);
    mem.add_raw_entry(RawEntry {
        id: "gate-detail".into(),
        seq: 10,
        timestamp: String::new(),
        topic: "gate".into(),
        text: detail.into(),
        active: true,
    });
    mem.add_raw_entry(RawEntry {
        id: "gate-dup".into(),
        seq: 11,
        timestamp: String::new(),
        topic: "gate".into(),
        text: sibling_dup.into(),
        active: true,
    });
    mem.add_raw_entry(RawEntry {
        id: "gate-noise".into(),
        seq: 12,
        timestamp: String::new(),
        topic: "gate".into(),
        text: unrelated.into(),
        active: true,
    });
    mem.add_segment(Segment {
        id: "seg:gate".into(),
        topic: "gate".into(),
        start_seq: 10,
        end_seq: 12,
        raw_entry_ids: vec!["gate-detail".into(), "gate-dup".into(), "gate-noise".into()],
        text: String::new(),
    });

    let res = mem.search(query, Some(250));
    assert!(
        res.expanded_entries.iter().any(|e| e.id == "gate-detail"),
        "expected Tier 1 direct detail entry to expand despite summary echo: {res:?}"
    );
    assert!(
        res.expanded_entries.iter().all(|e| e.id != "gate-dup"),
        "expected Tier 2 near-duplicate sibling to be suppressed"
    );
    assert!(
        res.expanded_entries.iter().all(|e| e.id != "gate-noise"),
        "expected zero-anchor filler to be excluded"
    );
    assert!(res.rendered_context.contains("CVE-2026-4411"));
    assert!(res.rendered_context.contains("[#10] gate-detail:"));
}

#[test]
fn test_compact_vs_verbose_render_style_reduces_tokens_and_preserves_makers_marks() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("render_style.db");
    research_scenario().apply(&db_path, None).unwrap();
    let store = TeamStore::open(&db_path, "lead").unwrap();

    let compact = search_store(
        &store,
        "removeA sampleA cohort C labC corrected report",
        Some(24),
        Some(24),
        RetrievalConfig {
            render_style: RenderStyle::Compact,
            default_token_budget: 400,
            ..RetrievalConfig::default()
        },
    )
    .unwrap();
    let verbose = search_store(
        &store,
        "removeA sampleA cohort C labC corrected report",
        Some(24),
        Some(24),
        RetrievalConfig {
            render_style: RenderStyle::Verbose,
            default_token_budget: 400,
            ..RetrievalConfig::default()
        },
    )
    .unwrap();

    assert_eq!(compact.render_context(), compact.rendered_context);
    assert_eq!(verbose.render_context_verbose(), verbose.rendered_context);
    assert!(
        compact.estimated_tokens < verbose.estimated_tokens,
        "compact ({}) should use fewer tokens than verbose ({})",
        compact.estimated_tokens,
        verbose.estimated_tokens
    );
    assert!(compact.rendered_context.contains("[#21] removeA:"));
    assert!(compact.rendered_context.contains("[#17] fix:"));
    assert!(!compact.rendered_context.contains("tags=["));
    assert!(verbose.rendered_context.contains("tags=["));
}

#[test]
fn test_native_dense_hybrid_and_precomputed_embedders() {
    // Verify contiguous dense storage performs zero BTreeMap entry allocations.
    let dense_vec = SparseVec::from_dense(&[3.0, 4.0, 0.0]);
    assert!(dense_vec.entries.is_empty());
    assert_eq!(dense_vec.dense.len(), 3);
    assert!((dense_vec.norm() - 1.0).abs() < 1e-6);
    assert!((dense_vec.dense[0] - 0.6).abs() < 1e-6);
    assert!((dense_vec.dense[1] - 0.8).abs() < 1e-6);

    // EmbedderMode parsing.
    assert_eq!(
        EmbedderMode::from_str("tfidf").unwrap(),
        EmbedderMode::TfIdf
    );
    assert_eq!(
        EmbedderMode::from_str("dense").unwrap(),
        EmbedderMode::Dense
    );
    assert_eq!(
        EmbedderMode::from_str("hybrid").unwrap(),
        EmbedderMode::Hybrid
    );
    assert!(EmbedderMode::from_str("neural").is_err());

    // Stemmer morphological equivalence.
    assert_eq!(stem_token("vetoes"), stem_token("veto"));
    assert_eq!(stem_token("deprecation"), stem_token("deprecated"));
    assert_eq!(stem_token("reconciled"), stem_token("reconciliation"));

    // SemanticHashDenseEmbedder matches morphological variants via dense projection.
    let corpus = [
        "security reviewer veto policy on promotion",
        "legacy route deprecation window started",
        "monthly billing ledger reconciliation finished",
        "weather forecast sunny coastal breeze",
    ];
    let sem_dense = SemanticHashDenseEmbedder::fit(&corpus, 256);
    let q_veto = sem_dense.embed("reviewer vetoes");
    assert!(q_veto.entries.is_empty() && q_veto.dense.len() == 256);
    assert!(
        q_veto.cosine(&sem_dense.embed(corpus[0])) > q_veto.cosine(&sem_dense.embed(corpus[3]))
    );
    let q_dep = sem_dense.embed("deprecated route");
    assert!(q_dep.cosine(&sem_dense.embed(corpus[1])) > q_dep.cosine(&sem_dense.embed(corpus[3])));
    let q_rec = sem_dense.embed("reconciled ledger");
    assert!(q_rec.cosine(&sem_dense.embed(corpus[2])) > q_rec.cosine(&sem_dense.embed(corpus[3])));

    // HybridEmbedder populates both sparse and dense channels cleanly.
    let hybrid = HybridEmbedder::fit_default(&corpus, 256, 0.35);
    let hv = hybrid.embed(corpus[0]);
    assert!(!hv.entries.is_empty());
    assert_eq!(hv.dense.len(), 256);
    assert!((hv.norm() - 1.0).abs() < 1e-5);

    // FnDenseEmbedder and PrecomputedDenseEmbedder (exact + sha256 + fallback).
    let fn_emb = FnDenseEmbedder::new(|t: &str| {
        if t.contains("alpha") {
            vec![1.0, 0.0]
        } else {
            vec![0.0, 1.0]
        }
    });
    assert!(fn_emb.embed("alpha").entries.is_empty());
    assert!((fn_emb.embed("alpha").cosine(&fn_emb.embed("alpha 2")) - 1.0).abs() < 1e-6);

    let hashed_text = "hashed document payload";
    let mut map = BTreeMap::new();
    map.insert("exact text".to_string(), vec![1.0, 0.0]);
    map.insert(
        format!("sha256:{}", sha256_hex_bytes(hashed_text.as_bytes())),
        vec![0.0, 1.0],
    );
    let pre = PrecomputedDenseEmbedder::from_json_str(&serde_json::to_string(&map).unwrap())
        .unwrap()
        .with_fallback(Box::new(fn_emb));
    assert!((pre.embed("exact text").cosine(&pre.embed("alpha")) - 1.0).abs() < 1e-6);
    assert!(
        (pre.embed(hashed_text)
            .cosine(&SparseVec::from_dense(&[0.0, 1.0]))
            - 1.0)
            .abs()
            < 1e-6
    );

    // End-to-end TeamMemoryIndex & search_store_with_mode using Hybrid mode.
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("hybrid.db");
    research_scenario().apply(&db_path, None).unwrap();
    let store = TeamStore::open(&db_path, "lead").unwrap();
    let res = search_store_with_mode(
        &store,
        "amended cohort C retired sampleA",
        Some(24),
        Some(24),
        RetrievalConfig::default(),
        EmbedderMode::Hybrid,
    )
    .unwrap();
    assert!(res.selected_components.iter().all(|c| c.id != "contrary"));
    assert!(res.selected_components.iter().all(|c| c.id != "first"));
    assert!(res
        .selected_components
        .iter()
        .any(|c| c.id == "fix" || c.id == "removeA"));
}
