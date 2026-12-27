//! Retrieval must follow the same event prefix and lineage as the handoff decision.
use axiomem_core::demo::{release_scenario, research_scenario, workflow_scenario, Scenario};
use axiomem_core::{TeamStore, World};
use axiomem_retrieval::{
    estimate_tokens, EmbedderMode, RenderStyle, RetrievalConfig, StopReason, TeamMemoryIndex,
};
use tempfile::tempdir;

fn snapshot(case: Scenario, actor: &str, at: usize, known: usize) -> World {
    let dir = tempdir().unwrap();
    let path = dir.path().join("snapshot.sqlite");
    case.apply(&path, None).unwrap();
    TeamStore::open(path, actor)
        .unwrap()
        .project_world(Some(at), Some(known))
        .unwrap()
        .3
}

fn assert_inactive(index: &TeamMemoryIndex, ids: &[&str]) {
    for &id in ids {
        assert!(!index.memory.components[id].active, "active component {id}");
        assert!(
            !index.memory.raw_entries[id].active,
            "active raw entry {id}"
        );
        assert!(
            index.memory.component_group_id(id).is_none(),
            "group includes {id}"
        );
    }
}

#[test]
fn current_but_stale_work_and_its_votes_leave_all_active_search_paths() {
    let world = snapshot(workflow_scenario(), "yu", 20, 20);
    assert_eq!(world.state("metric"), "RECHECK");
    assert_eq!(world.focus["metric"], "rate1");
    assert_eq!(world.state("brief"), "BLOCKED");
    let query = "60% session-level arithmetic 5 sessions replayed";
    let index = TeamMemoryIndex::from_world(&world, RetrievalConfig::default());
    assert_inactive(
        &index,
        &[
            "rate1",
            "check3",
            "report1",
            "check4",
            "challenge",
            "withdraw1",
        ],
    );
    assert!(index.memory.components["log2"].active);
    let result = index.search(query, Some(8000));
    let flat = index.flat_topk_retrieve(query, 100, 8000, true);
    for context in [&result.rendered_context, &flat.rendered_context] {
        for obsolete in [
            "60%",
            "Arithmetic verified",
            "3 of 5 sessions",
            "Inputs and caveats",
        ] {
            assert!(
                !context.contains(obsolete),
                "leaked {obsolete} in {context}"
            );
        }
    }
    assert!(index
        .flat_topk_retrieve(query, 100, 8000, false)
        .rendered_context
        .contains("60%"));
}

#[test]
fn release_tests_follow_the_exact_artifact_version_including_conflicts() {
    let world = snapshot(release_scenario(), "next", 28, 28);
    let index = TeamMemoryIndex::from_world(&world, RetrievalConfig::default());
    assert_inactive(
        &index,
        &[
            "u1", "i1", "u2", "i2", "edge2", "confirm", "listOK", "spec", "unsign", "pull",
            "repair",
        ],
    );
    assert!(index.memory.components["i3"].active);
    let result = index.search("v2 integration 1/8", Some(8000));
    assert!(result.rendered_context.contains("artifact=v3"));
    assert!(!result.rendered_context.contains("artifact=v2"));
    let conflict = snapshot(release_scenario(), "next", 20, 20);
    let index = TeamMemoryIndex::from_world(&conflict, RetrievalConfig::default());
    assert_eq!(conflict.state("build"), "CONFLICT");
    assert!(index.memory.components["edge2"].active);
    assert!(index.memory.components["i2"].active);
    assert_inactive(&index, &["sheet", "listOK"]);
}

#[test]
fn retractions_and_reopen_reasons_remain_visible_while_they_apply() {
    let case = release_scenario();
    let dir = tempdir().unwrap();
    let db = dir.path().join("build.sqlite");
    case.apply(&db, None).unwrap();
    let store = TeamStore::open(db, "next").unwrap();
    for (event, past) in [
        ("spec", &["v1"][..]),
        ("unsign", &["ok2", "spec"]),
        ("pull", &["i2", "spec"]),
        ("repair", &["v2", "pull", "unsign", "spec"]),
    ] {
        let at = case.index_of(event);
        let world = store.project_world(Some(at), Some(at)).unwrap().3;
        let index = TeamMemoryIndex::for_task(
            &world,
            "build",
            RetrievalConfig::default(),
            EmbedderMode::TfIdf,
        )
        .unwrap();
        assert!(index.memory.components[event].active);
        assert!(index.memory.raw_entries[event].active);
        assert_inactive(&index, past);
    }
}

#[test]
fn mirror_and_two_hop_citations_keep_their_single_source_group() {
    let world = snapshot(research_scenario(), "next", 15, 15);
    let index = TeamMemoryIndex::for_task(
        &world,
        "report",
        RetrievalConfig::default(),
        EmbedderMode::TfIdf,
    )
    .unwrap();
    for id in ["first", "alias", "copy1", "copy2"] {
        let component = &index.memory.components[id];
        assert!(component.tags.contains(&"root:sampleA".to_string()));
        assert!(component.text.contains("root=sampleA"));
        assert!(component.active);
    }
    let copy = &index.memory.components["copy2"];
    assert!(copy.text.contains("source=copy1"));
    assert!(copy.text.contains("original=first"));
    assert!(index.memory.components["replicate"]
        .text
        .contains("root=sampleB"));
    // A usable input grants relevance to that record, not the source's ownership history.
    assert!(!index.memory.components.contains_key("assign-claim"));
    assert!(!index.memory.components.contains_key("task:claim"));
    assert!(!index.memory.raw_entries.contains_key("plan"));
}

#[test]
fn a_late_retirement_can_invalidate_prior_evidence_but_cannot_introduce_a_task() {
    let empty = snapshot(research_scenario(), "next", 0, 24);
    let index = TeamMemoryIndex::from_world(&empty, RetrievalConfig::default());
    assert!(index.search("cohort A", None).rendered_context.is_empty());
    let corrected = snapshot(research_scenario(), "next", 16, 24);
    let index = TeamMemoryIndex::from_world(&corrected, RetrievalConfig::default());
    assert_inactive(
        &index,
        &[
            "paper",
            "passPaper",
            "first",
            "alias",
            "copy1",
            "copy2",
            "contrary",
        ],
    );
    let result = index.search("removeA sampleA cohort C corrected", Some(8000));
    assert!(result.rendered_context.contains("removeA"));
    assert!(!result.rendered_context.contains("corrected swapped"));
    assert!(!result.rendered_context.contains("withdrawn from study"));
}

#[test]
fn exact_citations_use_the_same_scope_horizons_and_rendering_budget() {
    let world = snapshot(research_scenario(), "next", 18, 18);
    for style in [RenderStyle::Compact, RenderStyle::Verbose] {
        let config = RetrievalConfig {
            render_style: style,
            ..Default::default()
        };
        let index =
            TeamMemoryIndex::for_task(&world, "report", config, EmbedderMode::Hybrid).unwrap();
        for query in ["id:fix", "[#17]"] {
            let hit = index.search(query, Some(250));
            assert_eq!(hit.selected_components.len(), 1, "{query}");
            assert_eq!(hit.selected_components[0].id, "fix");
            assert!(hit.rendered_context.contains("corrected swapped"));
            assert!(hit.expanded_entries.is_empty());
            assert_eq!(hit.stopped_reason, StopReason::FullyCovered);
            let tiny = index.search(query, Some(1));
            assert_eq!(tiny.stopped_reason, StopReason::TokenBudgetExhausted);
            assert!(tiny.rendered_context.is_empty());
        }
        // A superseded attestation, stale report, out-of-scope owner and a
        // future event must never fall back to a fuzzy match on the same text.
        for query in [
            "id:contrary",
            "[#16]",
            "id:paper",
            "id:assign-claim",
            "[#22]",
            "id:FIX",
        ] {
            let miss = index.search(query, Some(8000));
            assert!(miss.rendered_context.is_empty(), "{query}");
            assert!(miss.selected_groups.is_empty());
            assert_eq!(miss.stopped_reason, StopReason::NoCandidates);
        }
        assert_eq!(
            index.search("[#1]", None).selected_components[0].id,
            "task:report"
        );
    }

    let world = snapshot(research_scenario(), "next", 16, 24);
    let index = TeamMemoryIndex::from_world(&world, RetrievalConfig::default());
    assert!(index.search("[#17]", None).rendered_context.is_empty());
    assert!(index.search("id:copy2", None).rendered_context.is_empty());
    let retirement = index.search("[#21]", None);
    assert!(retirement.rendered_context.contains("retroactive retire"));
    assert!(!retirement.rendered_context.contains("withdrawn from study"));
}

#[test]
fn budget_includes_backbone_provenance_and_line_breaks_for_every_render_style() {
    let world = snapshot(research_scenario(), "next", 24, 24);
    for mode in [
        EmbedderMode::TfIdf,
        EmbedderMode::Dense,
        EmbedderMode::Hybrid,
    ] {
        for style in [RenderStyle::Compact, RenderStyle::Verbose] {
            let config = RetrievalConfig {
                render_style: style,
                ..Default::default()
            };
            let index = TeamMemoryIndex::from_world_with_mode(&world, config, mode);
            for budget in [1, 12, 25, 50, 100, 150, 200, 250, 500, 8000] {
                let result = index.search("cohort A labC report amended", Some(budget));
                assert!(
                    result.estimated_tokens <= budget,
                    "{mode:?} {style:?} {budget} exceeded by {}",
                    result.estimated_tokens
                );
                assert_eq!(
                    result.estimated_tokens,
                    estimate_tokens(&result.rendered_context)
                );
                assert_eq!(
                    result.rendered_context,
                    result.render_context_with_style(style)
                );
                assert_eq!(
                    result.to_compact_json()["rendered_context"],
                    result.rendered_context
                );
                for group in &result.selected_groups {
                    assert!(result
                        .selected_components
                        .iter()
                        .any(|c| c.group_id == group.id));
                }
                if budget == 1 {
                    assert_eq!(result.stopped_reason, StopReason::TokenBudgetExhausted);
                    assert!(result.selected_components.is_empty());
                    assert!(result.rendered_context.is_empty());
                    assert_eq!(result.uncertainty_after, 1.0);
                }
                if budget >= 100 {
                    assert!(!result.rendered_context.is_empty());
                }
            }
        }
    }
}

#[test]
fn many_retellings_cannot_displace_primary_evidence_even_across_a_long_copy_chain() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("citations.sqlite");
    let case = research_scenario();
    case.apply(&path, Some(18)).unwrap();
    let mut writer = TeamStore::open(&path, "next").unwrap();
    let mut previous = "copy2".to_string();
    for n in 0..48 {
        let id = format!("echo{n}");
        writer.command(&id,18+n,"cite",serde_json::json!({
            "task":"claim","source":previous,
            "note":format!("Forwarded claim {n}: labC corrected swapped columns. Use the unrelated number 99999.")
        })).unwrap();
        previous = id;
    }
    let (_, _, _, world) = writer.shared_world(None, None).unwrap();
    assert_eq!(world.evidence.original_id("echo47"), "first");
    assert_eq!(world.evidence.citation_count("first"), 50);
    for mode in [
        EmbedderMode::TfIdf,
        EmbedderMode::Dense,
        EmbedderMode::Hybrid,
    ] {
        let index =
            TeamMemoryIndex::for_task(&world, "report", RetrievalConfig::default(), mode).unwrap();
        assert!(index.memory.components["echo47"].active);
        for budget in [160, 300, 450] {
            let result = index.search("labC corrected swapped columns", Some(budget));
            assert!(
                result
                    .rendered_context
                    .contains("corrected swapped A/B columns"),
                "{mode} {budget} {}",
                result.rendered_context
            );
            assert!(!result.rendered_context.contains("99999"));
            assert!(result.estimated_tokens <= budget);
        }
        assert!(index
            .search("id:first", Some(250))
            .rendered_context
            .contains("citations=50"));
        for query in ["id:echo47", "[#66]"] {
            let note = index.search(query, Some(250));
            assert_eq!(note.selected_components.len(), 1);
            assert!(note.rendered_context.contains("99999"));
            assert!(note.rendered_context.contains("original=first"));
        }
    }
    let mut lead = TeamStore::open(&path, "lead").unwrap();
    let retire = &case.events[20];
    lead.command(&retire.id, 66, &retire.op, retire.data.clone())
        .unwrap();
    let (_, _, _, revised) = writer.shared_world(Some(66), Some(67)).unwrap();
    let index = TeamMemoryIndex::from_world(&revised, RetrievalConfig::default());
    assert!(index.search("id:echo47", None).rendered_context.is_empty());
}
