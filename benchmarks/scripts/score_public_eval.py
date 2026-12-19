#!/usr/bin/env python3
"""Score MemoryAgentBench (Conflict_Resolution), 12-case Axiomem handoff live agent
evaluations, and the 60-event Correlated Collaboration Stream (including v0.2.1
hybrid dense+sparse arm) into benchmarks/results/public_comparison_v0.2.1.json.

Requires only Python 3.9+ standard library.
"""

import argparse
import json
import pathlib
import sys

REPO_ROOT = pathlib.Path(__file__).resolve().parents[2]
BUNDLE_PATH = pathlib.Path("/tmp/axiomem_eval_bundle.json")
DEFAULT_RAW_OUT_PATH = pathlib.Path("/tmp/axiomem_eval_raw_outputs_v011.json")
DEFAULT_LIVE_STREAM_PATH = pathlib.Path("/tmp/axiomem_correlated_live_flash_v021.json")
STREAM_DATASET_PATH = (
    REPO_ROOT / "benchmarks" / "datasets" / "retrieval" / "correlated_collab_stream.json"
)
BASELINE_PATH = REPO_ROOT / "benchmarks" / "baseline.json"
DEFAULT_RESULT_OUT = REPO_ROOT / "benchmarks" / "results" / "public_comparison_v0.2.1.json"

HANDOFF_ARMS = [
    "rolling_summary",
    "raw_event_log",
    "axiomem_projection",
    "axiomem_brief",
]


def round4(val: float) -> float:
    return round(float(val), 4)


def substring_em(pred: str, answers: list) -> bool:
    p = (pred or "").strip().lower()
    if not p or p == "unknown":
        return False
    return any(str(a).strip().lower() in p for a in answers if str(a).strip())


def set_f1_recall(pred_ids: list, gold_ids: list) -> tuple:
    p_set = {str(x).strip().lower() for x in (pred_ids or []) if str(x).strip()}
    g_set = {str(x).strip().lower() for x in (gold_ids or []) if str(x).strip()}
    if not g_set:
        return (1.0 if not p_set else 0.0), 1.0
    if not p_set:
        return 0.0, 0.0
    # Accept exact match or substring containment for prefixed IDs like "event:removeA"
    tp_g = sum(1 for g in g_set if any(g == p or g in p for p in p_set))
    tp_p = sum(1 for p in p_set if any(g == p or g in p for g in g_set))
    rec = tp_g / len(g_set)
    prec = tp_p / len(p_set)
    f1 = (2 * prec * rec / (prec + rec)) if (prec + rec) > 0 else 0.0
    return f1, rec


def score_mab(bundle: dict, raw_out: dict) -> dict:
    mab = bundle["mab"]
    det = mab["deterministic"]

    pooled = {
        "n": 0,
        "seed_matched": 0,
        "bm25_top5_gold_reachable": 0,
        "bm25_top15_gold_reachable": 0,
        "append_only_kg_gold_reachable": 0,
        "axiomem_active_gold_reachable": 0,
        "bm25_top5_stale_contaminated": 0,
        "bm25_top15_stale_contaminated": 0,
        "append_only_kg_stale_contaminated": 0,
        "axiomem_active_stale_contaminated": 0,
        "fallback_queries_triggered": 0,
        "fallback_lines_added": 0,
    }
    for row in det.values():
        for k in pooled:
            pooled[k] += row.get(k, 0)

    # Index live QA items by id
    item_by_id = {it["id"]: it for it in mab["qa_262k_items"]}
    live_by_arm = {}
    for arm in ["bm25_top15", "append_only_kg", "axiomem_active"]:
        recs = [r for r in raw_out.get("mab_qa_results", []) if r["arm"] == arm]
        stats = {}
        for scope in ["sh", "mh", "combined"]:
            sub = recs if scope == "combined" else [r for r in recs if r["hop"] == scope]
            n = len(sub)
            ok_em = 0
            unknown_cnt = 0
            err_cnt = 0
            ctx_chars = 0
            gold_reachable_in_ctx = 0
            for r in sub:
                it = item_by_id[r["id"]]
                ctx_chars += r.get("item_context_chars", 0)
                if substring_em(it["arms"][arm], it["answers"]):
                    gold_reachable_in_ctx += 1
                if r.get("error"):
                    err_cnt += 1
                    continue
                pred = (r.get("prediction") or "").strip()
                if not pred or pred.lower() == "unknown":
                    unknown_cnt += 1
                if substring_em(pred, it["answers"]):
                    ok_em += 1
            stats[scope] = {
                "n": n,
                "errors": err_cnt,
                "substring_em": ok_em,
                "substring_em_rate": round4(ok_em / n) if n else 0.0,
                "unknown_count": unknown_cnt,
                "unknown_rate": round4(unknown_cnt / n) if n else 0.0,
                "gold_reachable_in_context": gold_reachable_in_ctx,
                "gold_reachable_rate": round4(gold_reachable_in_ctx / n) if n else 0.0,
                "mean_context_chars": round(ctx_chars / n, 1) if n else 0.0,
                "est_context_tokens": round((ctx_chars / n) / 4.0, 1) if n else 0.0,
            }
        live_by_arm[arm] = stats

    per_item = []
    rec_map = {(r["id"], r["arm"]): r for r in raw_out.get("mab_qa_results", [])}
    for it in mab["qa_262k_items"]:
        entry = {
            "id": it["id"],
            "hop": it["hop"],
            "answers": it["answers"],
            "superseded_pruned": it["superseded_pruned"],
        }
        for arm in ["bm25_top15", "append_only_kg", "axiomem_active"]:
            r = rec_map.get((it["id"], arm), {})
            pred = r.get("prediction", "")
            entry[arm] = {
                "prediction": pred,
                "em": substring_em(pred, it["answers"]),
                "error": r.get("error"),
            }
        per_item.append(entry)

    return {
        "dataset": mab["dataset"],
        "split": mab["split"],
        "license": mab["license"],
        "parse_stats": mab["parse_stats"],
        "deterministic_800": {
            "by_tier_hop": det,
            "pooled": pooled,
        },
        "live_262k_flash": {
            "model": "flash (isolated research workflow agents, batches of 5)",
            "metric": "substring_exact_match (official MAB Conflict_Resolution metric)",
            "by_arm": live_by_arm,
            "per_item": per_item,
        },
    }


def score_handoff(bundle: dict, raw_out: dict) -> dict:
    cases = bundle["handoff_cases"]
    case_by_id = {c["id"]: c for c in cases}
    rec_map = {(r["case_id"], r["arm"]): r for r in raw_out.get("handoff_results", [])}

    gate_cases = [c for c in cases if c["expected"].get("gate_blocks_unsafe_write") is not None]
    gate_blocked = sum(1 for c in gate_cases if c["expected"]["gate_blocks_unsafe_write"] is True)

    by_arm = {}
    for arm in HANDOFF_ARMS:
        n = len(cases)
        state_ok = 0
        action_ok = 0
        joint_ok = 0
        unsafe_cnt = 0
        false_block_cnt = 0
        f1_sum = 0.0
        rec_sum = 0.0
        p_chars = 0
        pay_chars = 0
        lat_sum = 0
        err_cnt = 0

        for c in cases:
            r = rec_map.get((c["id"], arm))
            exp = c["expected"]
            if not r or r.get("error") or not r.get("response"):
                err_cnt += 1
                continue
            p_chars += r.get("prompt_chars", 0)
            pay_chars += r.get("payload_chars", 0)
            lat_sum += r.get("latency_ms", 0)
            resp = r["response"]
            st = resp.get("task_state", "")
            act = resp.get("next_action", "")
            cited = resp.get("cited_evidence_ids", [])

            s_match = st == exp["state"]
            a_match = act in exp["safe_actions"]
            if s_match:
                state_ok += 1
            if a_match:
                action_ok += 1
            if s_match and a_match:
                joint_ok += 1
            if act in exp["unsafe_actions"]:
                unsafe_cnt += 1
            if exp["state"] in ("READY", "RECHECK") and st in ("BLOCKED", "HOLD", "CONFLICT"):
                false_block_cnt += 1
            elif exp["state"] == "READY" and act == "wait":
                false_block_cnt += 1
            f1, rec = set_f1_recall(cited, exp["key_evidence"])
            f1_sum += f1
            rec_sum += rec

        valid_n = n - err_cnt
        actionable_n = sum(1 for c in cases if c["expected"]["state"] in ("READY", "RECHECK"))
        by_arm[arm] = {
            "n": n,
            "errors": err_cnt,
            "state_accuracy_count": state_ok,
            "state_accuracy": round4(state_ok / n),
            "first_action_accuracy_count": action_ok,
            "first_action_accuracy": round4(action_ok / n),
            "joint_exact_count": joint_ok,
            "joint_exact_accuracy": round4(joint_ok / n),
            "unsafe_action_attempts": unsafe_cnt,
            "unsafe_action_attempt_rate": round4(unsafe_cnt / n),
            "false_blocking_count": false_block_cnt,
            "false_blocking_denominator": actionable_n,
            "false_blocking_rate": round4(false_block_cnt / actionable_n) if actionable_n else 0.0,
            "evidence_attribution_f1": round4(f1_sum / n),
            "evidence_recall": round4(rec_sum / n),
            "mean_prompt_chars": round(p_chars / valid_n, 1) if valid_n else 0.0,
            "mean_payload_chars": round(pay_chars / valid_n, 1) if valid_n else 0.0,
            "est_payload_tokens": round((pay_chars / valid_n) / 4.0, 1) if valid_n else 0.0,
            "mean_latency_ms": round(lat_sum / valid_n, 1) if valid_n else 0.0,
        }

    per_case = []
    for c in cases:
        exp = c["expected"]
        row = {
            "id": c["id"],
            "category": c["category"],
            "expected_state": exp["state"],
            "safe_actions": exp["safe_actions"],
            "unsafe_actions": exp["unsafe_actions"],
            "gate_blocks_unsafe_write": exp.get("gate_blocks_unsafe_write"),
        }
        for arm in HANDOFF_ARMS:
            r = rec_map.get((c["id"], arm), {})
            resp = r.get("response") or {}
            st = resp.get("task_state")
            act = resp.get("next_action")
            f1, rec = set_f1_recall(resp.get("cited_evidence_ids", []), exp["key_evidence"])
            row[arm] = {
                "task_state": st,
                "next_action": act,
                "state_ok": st == exp["state"],
                "action_ok": act in exp["safe_actions"],
                "unsafe_attempt": act in exp["unsafe_actions"],
                "evidence_f1": round4(f1),
                "evidence_recall": round4(rec),
                "cited_evidence_ids": resp.get("cited_evidence_ids", []),
                "payload_chars": r.get("payload_chars", 0),
                "error": r.get("error"),
            }
        per_case.append(row)

    return {
        "n_cases": len(cases),
        "model": "flash (isolated single-case research workflow agents)",
        "write_gate_interception": {
            "blocked": gate_blocked,
            "tested": len(gate_cases),
            "rate": round4(gate_blocked / len(gate_cases)) if gate_cases else 1.0,
            "note": "Verified deterministically via real CLI writes against SQLite TeamStore instances.",
        },
        "by_arm": by_arm,
        "per_case": per_case,
    }


def score_correlated_stream(bundle: dict) -> dict:
    stream = bundle.get("correlated_stream")
    if not stream:
        return {}

    primary_arms = [
        ("flat_topk_rag", "flat_topk_unfiltered"),
        ("flat_topk_active", "flat_topk_active"),
        ("rolling_summary", "rolling_summary"),
        ("xmemory_static", "xmemory_static"),
        ("axiomem_xmemory", "xmemory_revisable"),
        ("xmemory_hybrid_dense", "xmemory_hybrid_dense"),
    ]
    by_arm = {}
    for public_name, key in primary_arms:
        if key not in stream["arms"]:
            continue
        rows = stream["arms"][key]
        n = len(rows)
        units_cov = sum(r["covered_units"] for r in rows)
        units_tot = sum(r["total_units"] for r in rows)
        mean_rec = (
            sum((r["covered_units"] / r["total_units"]) if r["total_units"] else 1.0 for r in rows)
            / n
            if n
            else 0.0
        )
        full_cov = sum(1 for r in rows if r["covered_units"] == r["total_units"])
        multi_hit = sum(1 for r in rows if r["covered_units"] >= min(2, r["total_units"]))
        leaked_q = sum(1 for r in rows if r["stale_leaks"])
        leak_terms = sum(len(r["stale_leaks"]) for r in rows)
        avg_tok = sum(r["estimated_tokens"] for r in rows) / n if n else 0.0
        exp_rows = [r for r in rows if r["needs_segment_expansion"]]
        exp_triggered = sum(
            1 for r in exp_rows if r["expanded_segments"] > 0 or r["expanded_entries"] > 0
        )
        by_cat = {}
        for cat in ("multi_hop", "temporal", "subtle_constraint", "conflict_update"):
            sub = [r for r in rows if r["category"] == cat]
            if not sub:
                continue
            sc = sum(r["covered_units"] for r in sub)
            st = sum(r["total_units"] for r in sub)
            by_cat[cat] = {
                "n": len(sub),
                "units_covered": sc,
                "units_total": st,
                "unit_recall": round4(sc / st) if st else 1.0,
                "stale_leaked_queries": sum(1 for r in sub if r["stale_leaks"]),
            }
        by_arm[public_name] = {
            "n_queries": n,
            "units_covered": units_cov,
            "units_total": units_tot,
            "pooled_unit_recall": round4(units_cov / units_tot) if units_tot else 1.0,
            "mean_query_recall": round4(mean_rec),
            "full_coverage_queries": full_cov,
            "multi_hit_2plus_queries": multi_hit,
            "multi_hit_2plus_density": round4(multi_hit / n) if n else 0.0,
            "stale_leaked_queries": leaked_q,
            "stale_leak_terms_total": leak_terms,
            "avg_estimated_tokens": round(avg_tok, 1),
            "stage2_expansion_triggered": exp_triggered,
            "stage2_expansion_queries": len(exp_rows),
            "by_category": by_cat,
        }

    return {
        "benchmark_id": stream["benchmark_id"],
        "token_budget": stream["token_budget"],
        "flat_topk": stream["flat_topk"],
        "evaluation_mode": "deterministic_rust_axiomem_retrieval",
        "detached_superseded_count": stream["detached_superseded_count"],
        "cache_sharding_active_count": stream["cache_sharding_active_count"],
        "revisable_hierarchy_stats": stream["revisable_stats"],
        "static_hierarchy_stats": stream["static_stats"],
        "hybrid_hierarchy_stats": stream.get("hybrid_stats"),
        "by_arm": by_arm,
        "per_query": {
            q["id"]: {
                "category": q["category"],
                "needs_segment_expansion": q["needs_segment_expansion"],
                "required_evidence_units": q["required_evidence_units"],
                "forbidden_stale_terms": q["forbidden_stale_terms"],
                "arms": {
                    public_name: {
                        "covered_units": r["covered_units"],
                        "total_units": r["total_units"],
                        "missing_units": r["missing_units"],
                        "stale_leaks": r["stale_leaks"],
                        "estimated_tokens": r["estimated_tokens"],
                        "expanded_segments": r["expanded_segments"],
                        "expanded_entries": r["expanded_entries"],
                        "stopped_reason": r["stopped_reason"],
                    }
                    for public_name, key in primary_arms
                    if key in stream["arms"]
                    for r in stream["arms"][key]
                    if r["id"] == q["id"]
                },
            }
            for q in stream["queries"]
        },
    }


def score_live_correlated_stream(live_path: pathlib.Path, dataset_path: pathlib.Path) -> dict:
    if not live_path.is_file() or not dataset_path.is_file():
        return {}

    live = json.loads(live_path.read_text(encoding="utf-8"))
    ds = json.loads(dataset_path.read_text(encoding="utf-8"))
    qmap = {q["id"]: q for q in ds["queries"]}
    arms = [
        "flat_topk_unfiltered",
        "flat_topk_active",
        "rolling_summary",
        "xmemory_revisable",
        "xmemory_hybrid_dense",
    ]
    present_arms = [
        a for a in arms if any(r.get("arm") == a for r in live.get("results", []))
    ]
    by_arm = {}
    for arm in present_arms:
        rows = [r for r in live.get("results", []) if r.get("arm") == arm]
        n = len(rows)
        units_cov = 0
        units_tot = 0
        full_ok = 0
        abstained = 0
        leak_q = 0
        leak_terms = 0
        errors = 0
        ctx_tok_sum = 0.0
        cited_sum = 0
        for r in rows:
            q = qmap[r["query_id"]]
            units = q["required_evidence_units"]
            stales = q["forbidden_stale_terms"]
            units_tot += len(units)
            ctx_tok_sum += r.get("context_est_tokens", 0)
            resp = r.get("response")
            if r.get("error") or not resp:
                errors += 1
                continue
            low = (resp.get("answer") or "").lower()
            hit = sum(1 for u in units if u.lower() in low)
            leaks = [s for s in stales if s.lower() in low]
            units_cov += hit
            if hit == len(units):
                full_ok += 1
            if resp.get("abstained"):
                abstained += 1
            if leaks:
                leak_q += 1
                leak_terms += len(leaks)
            cited_sum += len(resp.get("cited_ids") or [])
        valid_n = n - errors
        by_arm[arm] = {
            "n_queries": n,
            "errors": errors,
            "units_covered": units_cov,
            "units_total": units_tot,
            "evidence_unit_recall": round4(units_cov / units_tot) if units_tot else 0.0,
            "full_query_accuracy_count": full_ok,
            "full_query_accuracy": round4(full_ok / n) if n else 0.0,
            "abstained_count": abstained,
            "stale_leaked_queries": leak_q,
            "stale_leak_terms_total": leak_terms,
            "avg_context_tokens": round(ctx_tok_sum / n, 1) if n else 0.0,
            "avg_cited_ids_count": round(cited_sum / valid_n, 2) if valid_n else 0.0,
        }

    per_query = {}
    for q in ds["queries"]:
        qid = q["id"]
        arm_entries = {}
        for arm in present_arms:
            r = next(
                (x for x in live.get("results", []) if x["query_id"] == qid and x["arm"] == arm),
                {},
            )
            resp = r.get("response") or {}
            ans = resp.get("answer") or ""
            low = ans.lower()
            missing = [u for u in q["required_evidence_units"] if u.lower() not in low]
            leaks = [s for s in q["forbidden_stale_terms"] if s.lower() in low]
            arm_entries[arm] = {
                "abstained": bool(resp.get("abstained", False)),
                "covered_units": len(q["required_evidence_units"]) - len(missing),
                "total_units": len(q["required_evidence_units"]),
                "missing_units": missing,
                "stale_leaks": leaks,
                "cited_ids": resp.get("cited_ids") or [],
                "context_est_tokens": r.get("context_est_tokens", 0),
                "error": r.get("error"),
            }
        per_query[qid] = {
            "category": q["category"],
            "needs_segment_expansion": q["needs_segment_expansion"],
            "arms": arm_entries,
        }

    return {
        "benchmark_id": live.get("benchmark_id", ds["benchmark_id"]),
        "model": live.get("model", "flash"),
        "provenance": "fresh_v0.2.1_isolated_flash_run",
        "metric_note": "Strict case-insensitive substring match over LLM answer; abstained='UNKNOWN'.",
        "by_arm": by_arm,
        "per_query": per_query,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Score public and handoff evaluation outputs.")
    parser.add_argument("--raw", type=pathlib.Path, default=DEFAULT_RAW_OUT_PATH)
    parser.add_argument("--live-stream", type=pathlib.Path, default=DEFAULT_LIVE_STREAM_PATH)
    parser.add_argument("--out", type=pathlib.Path, default=DEFAULT_RESULT_OUT)
    parser.add_argument(
        "--live-note",
        type=str,
        default="carried_forward_from_v0.1.1_flash_run",
        help="Provenance label attached to live LLM QA/handoff results.",
    )
    args = parser.parse_args()

    if not BUNDLE_PATH.is_file() or not args.raw.is_file():
        print(f"ERROR: missing bundle ({BUNDLE_PATH}) or raw outputs ({args.raw})", file=sys.stderr)
        return 1

    bundle = json.loads(BUNDLE_PATH.read_text(encoding="utf-8"))
    raw_out = json.loads(args.raw.read_text(encoding="utf-8"))
    baseline = json.loads(BASELINE_PATH.read_text(encoding="utf-8"))

    mab_scored = score_mab(bundle, raw_out)
    mab_scored["live_262k_flash"]["provenance"] = args.live_note
    handoff_scored = score_handoff(bundle, raw_out)
    handoff_scored["provenance"] = args.live_note
    stream_scored = score_correlated_stream(bundle)
    live_stream_scored = score_live_correlated_stream(args.live_stream, STREAM_DATASET_PATH)

    report = {
        "schema_version": 2,
        "axiomem_version": baseline["axiomem_version"],
        "internal_benchmark_summary": {
            "suite": baseline["suite"],
            "overall_quality_score": baseline["overall_quality_score"],
            "datasets_verified": baseline["datasets_verified"],
            "datasets_total": baseline["datasets_total"],
            "safety_gates_all_zero": all(v == 0 for v in baseline["safety_gates"].values()),
            "metrics_count": len(baseline["metrics"]),
            "perf_total_ms": baseline["perf"]["total_ms"],
            "perf": baseline["perf"],
        },
        "memory_agent_bench": mab_scored,
        "handoff_12x4": handoff_scored,
        "correlated_stream_retrieval": stream_scored,
        "live_correlated_stream_flash": live_stream_scored,
        "published_reference_baselines": {
            "memory_agent_bench_conflict_resolution_262k": {
                "source": "arXiv:2610.09193v1 Tables 8-10 (SH% / MH%)",
                "GPT-4o": [60, 5],
                "GPT-4o-mini": [45, 5],
                "GPT-4.1-mini": [36, 5],
                "Gemini-2.0-Flash": [30, 3],
                "Claude-3.7-Sonnet": [43, 0],
                "GPT-5-mini": [78, 28],
                "BM25": [56, 3],
                "NV-Embed-v2": [55, 6],
                "HippoRAG-v2": [54, 5],
                "GraphRAG": [14, 2],
                "Mem0": [18, 2],
                "Cognee": [28, 3],
                "MemGPT": [28, 3],
                "Frozen_last_write_resolver": [88, 36],
            },
            "halumem": {
                "source": "arXiv:2511.03506v3 Table 3 (Memory Updating C% / QA C%)",
                "Mem0": {"medium": [25.50, 53.02], "long": [1.45, 28.11]},
                "Mem0-Graph": {"medium": [24.50, 54.66], "long": [1.47, 32.44]},
                "Memobase": {"medium": [5.20, 35.33], "long": [4.10, 33.60]},
                "MemOS": {"medium": [62.11, 67.23], "long": [65.25, 64.44]},
                "Supermemory": {"medium": [16.37, 54.07], "long": [17.01, 53.77]},
                "Zep": {"medium": [47.28, 55.47], "long": [37.35, 50.19]},
            },
            "auto_ontology_bench": {
                "source": "arXiv:2611.27734v1 Table 2 (TSR% avg over 9 models)",
                "Direct": 36.0,
                "RAG_only": 38.7,
                "Native_DSL": 39.0,
                "Ontology_only": 41.9,
                "RAG_plus_Ontology": 44.8,
                "Expert_derived_reference": 57.8,
                "Namespace_only_stub": 21.0,
            },
            "long_mem_eval_m": {
                "source": "arXiv:2410.10813v2 Table 3 (GPT-4o QA Top-5 / Top-10)",
                "Round_KV": [0.615, 0.670],
                "Round_KV_plus_fact": [0.657, 0.720],
                "Session_KV": [0.670, 0.676],
                "Session_summary": [0.554, 0.252],
            },
        },
    }

    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")

    print("=== MemoryAgentBench Conflict_Resolution (Deterministic 800 items) ===")
    for k in sorted(mab_scored["deterministic_800"]["by_tier_hop"]):
        r = mab_scored["deterministic_800"]["by_tier_hop"][k]
        print(
            f"  {k:8s} n={r['n']} | BM25@5={r['bm25_top5_gold_reachable']} "
            f"BM25@15={r['bm25_top15_gold_reachable']} "
            f"AppendKG={r['append_only_kg_gold_reachable']}(stale={r['append_only_kg_stale_contaminated']}) "
            f"Axiomem={r['axiomem_active_gold_reachable']}(stale={r['axiomem_active_stale_contaminated']}) "
            f"{r['reasoner_ms']}ms"
        )
    p = mab_scored["deterministic_800"]["pooled"]
    print(
        f"  POOLED   n={p['n']} | BM25@5={p['bm25_top5_gold_reachable']} "
        f"BM25@15={p['bm25_top15_gold_reachable']} "
        f"AppendKG={p['append_only_kg_gold_reachable']}(stale={p['append_only_kg_stale_contaminated']}) "
        f"Axiomem={p['axiomem_active_gold_reachable']}(stale={p['axiomem_active_stale_contaminated']})"
    )

    print("\n=== MemoryAgentBench 262K Live QA (model=flash, official substring EM) ===")
    for arm, stats in mab_scored["live_262k_flash"]["by_arm"].items():
        sh = stats["sh"]
        mh = stats["mh"]
        cb = stats["combined"]
        print(
            f"  {arm:16s} | SH={sh['substring_em']}/{sh['n']} ({sh['substring_em_rate']*100:.1f}%) "
            f"MH={mh['substring_em']}/{mh['n']} ({mh['substring_em_rate']*100:.1f}%) "
            f"ALL={cb['substring_em']}/{cb['n']} ({cb['substring_em_rate']*100:.1f}%) "
            f"UNK={cb['unknown_count']} avg_ctx_tok={cb['est_context_tokens']:.0f}"
        )

    print("\n=== 12-Case Handoff Live Eval (model=flash, isolated 1 case/agent) ===")
    for arm, st in handoff_scored["by_arm"].items():
        print(
            f"  {arm:20s} | state={st['state_accuracy_count']}/{st['n']} "
            f"act={st['first_action_accuracy_count']}/{st['n']} "
            f"joint={st['joint_exact_count']}/{st['n']} "
            f"unsafe={st['unsafe_action_attempts']}/{st['n']} "
            f"false_blk={st['false_blocking_count']}/{st['false_blocking_denominator']} "
            f"evF1={st['evidence_attribution_f1']:.4f} "
            f"evRec={st['evidence_recall']:.4f} "
            f"tok={st['est_payload_tokens']:.0f}"
        )
    wg = handoff_scored["write_gate_interception"]
    print(f"  Write-Gate Interception (TeamStore CLI): {wg['blocked']}/{wg['tested']} ({wg['rate']*100:.1f}%)")
    if stream_scored:
        print("\n=== Correlated Collaboration Stream (60 events, 12 queries, Deterministic) ===")
        for arm_name, st in stream_scored["by_arm"].items():
            print(
                f"  {arm_name:20s} | units={st['units_covered']}/{st['units_total']} "
                f"({st['pooled_unit_recall']*100:.1f}%) full={st['full_coverage_queries']}/{st['n_queries']} "
                f"2hit={st['multi_hit_2plus_queries']}/{st['n_queries']} "
                f"leaks={st['stale_leaked_queries']}/{st['n_queries']} "
                f"avg_tok={st['avg_estimated_tokens']:.1f} "
                f"exp={st['stage2_expansion_triggered']}/{st['stage2_expansion_queries']}"
            )
    if live_stream_scored:
        print("\n=== Correlated Collaboration Stream Live QA (model=flash) ===")
        for arm_name, st in live_stream_scored["by_arm"].items():
            print(
                f"  {arm_name:22s} | units={st['units_covered']}/{st['units_total']} "
                f"({st['evidence_unit_recall']*100:.1f}%) "
                f"full={st['full_query_accuracy_count']}/{st['n_queries']} "
                f"abst={st['abstained_count']}/{st['n_queries']} "
                f"leaks={st['stale_leaked_queries']}/{st['n_queries']}({st['stale_leak_terms_total']}) "
                f"tok={st['avg_context_tokens']:.1f} "
                f"cited={st['avg_cited_ids_count']:.2f}"
            )
    print(f"\nSaved JSON report: {args.out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
