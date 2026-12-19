#!/usr/bin/env python3
"""Prepare public MemoryAgentBench (Conflict_Resolution) and 12-case Axiomem handoff
evaluation bundles in /tmp without polluting the Git repository.

Requires only Python 3.9+ stdlib (and falls back to `uv run --with pyarrow`
only if HuggingFace datasets-server truncates a 262K context cell).
"""

import collections
import json
import math
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request

REPO_ROOT = pathlib.Path(__file__).resolve().parents[2]
AXIOMEM_BIN = REPO_ROOT / "target" / "release" / "axiomem"
MAB_CACHE_DIR = pathlib.Path("/tmp/axiomem_mab_cache")
MAB_CACHE_JSON = MAB_CACHE_DIR / "conflict_resolution.json"
BUNDLE_OUT = pathlib.Path("/tmp/axiomem_eval_bundle.json")

DATASETS_SERVER_URL = (
    "https://datasets-server.huggingface.co/rows"
    "?dataset=ai-hyz/MemoryAgentBench&config=default"
    "&split=Conflict_Resolution&offset=0&length=8"
)
PARQUET_API_URL = (
    "https://datasets-server.huggingface.co/parquet"
    "?dataset=ai-hyz/MemoryAgentBench"
)

# Frozen 35 full-line fact extraction templates from arXiv:2610.09193v1 Table 3.
# Preserves exact typos present in the benchmark ("univeristy", "origianl").
FACT_PATTERNS = [
    ("chairperson", re.compile(r"^The chairperson of (?P<s>.+) is (?P<o>.+)\.$")),
    ("director", re.compile(r"^The director of (?P<s>.+) is (?P<o>.+)\.$")),
    (
        "headquarters_city",
        re.compile(
            r"^The headquarters of (?P<s>.+) is located in the city of (?P<o>.+)\.$"
        ),
    ),
    ("author", re.compile(r"^The author of (?P<s>.+) is (?P<o>.+)\.$")),
    (
        "ceo",
        re.compile(r"^The chief executive officer of (?P<s>.+) is (?P<o>.+)\.$"),
    ),
    (
        "educated_at",
        re.compile(
            r"^The univeristy where (?P<s>.+) was educated is (?P<o>.+)\.$"
        ),
    ),
    ("capital", re.compile(r"^The capital of (?P<s>.+) is (?P<o>.+)\.$")),
    (
        "head_state",
        re.compile(
            r"^The name of the current head of state in (?P<s>.+) is (?P<o>.+)\.$"
        ),
    ),
    (
        "head_government",
        re.compile(
            r"^The name of the current head of the (?P<s>.+) government is (?P<o>.+)\.$"
        ),
    ),
    (
        "head_government",
        re.compile(r"^The Prime Minister of (?P<s>.+) is (?P<o>.+)\.$"),
    ),
    (
        "music_type",
        re.compile(r"^The type of music that (?P<s>.+) plays is (?P<o>.+)\.$"),
    ),
    (
        "official_language",
        re.compile(r"^The official language of (?P<s>.+) is (?P<o>.+)\.$"),
    ),
    (
        "produced_by",
        re.compile(r"^The company that produced (?P<s>.+) is (?P<o>.+)\.$"),
    ),
    (
        "original_broadcaster",
        re.compile(
            r"^The origianl broadcaster of (?P<s>.+) is (?P<o>.+)\.$"
        ),
    ),
    ("born_city", re.compile(r"^(?P<s>.+) was born in the city of (?P<o>.+)\.$")),
    ("died_city", re.compile(r"^(?P<s>.+) died in the city of (?P<o>.+)\.$")),
    (
        "plays_position",
        re.compile(r"^(?P<s>.+) plays the position of (?P<o>.+)\.$"),
    ),
    (
        "located_continent",
        re.compile(r"^(?P<s>.+) is located in the continent of (?P<o>.+)\.$"),
    ),
    (
        "worked_city",
        re.compile(r"^(?P<s>.+) worked in the city of (?P<o>.+)\.$"),
    ),
    ("spouse", re.compile(r"^(?P<s>.+) is married to (?P<o>.+)\.$")),
    ("founded_by", re.compile(r"^(?P<s>.+) was founded by (?P<o>.+)\.$")),
    (
        "associated_sport",
        re.compile(r"^(?P<s>.+) is associated with the sport of (?P<o>.+)\.$"),
    ),
    (
        "citizen_country",
        re.compile(r"^(?P<s>.+) is a citizen of (?P<o>.+)\.$"),
    ),
    ("performed_by", re.compile(r"^(?P<s>.+) was performed by (?P<o>.+)\.$")),
    (
        "founded_city",
        re.compile(r"^(?P<s>.+) was founded in the city of (?P<o>.+)\.$"),
    ),
    (
        "created_country",
        re.compile(r"^(?P<s>.+) was created in the country of (?P<o>.+)\.$"),
    ),
    ("child", re.compile(r"^(?P<s>.+)'s child is (?P<o>.+)\.$")),
    ("created_by", re.compile(r"^(?P<s>.+) was created by (?P<o>.+)\.$")),
    (
        "religion",
        re.compile(r"^(?P<s>.+) is affiliated with the religion of (?P<o>.+)\.$"),
    ),
    ("famous_for", re.compile(r"^(?P<s>.+) is famous for (?P<o>.+)\.$")),
    ("employed_by", re.compile(r"^(?P<s>.+) is employed by (?P<o>.+)\.$")),
    (
        "speaks_language",
        re.compile(r"^(?P<s>.+) speaks the language of (?P<o>.+)\.$"),
    ),
    (
        "work_field",
        re.compile(r"^(?P<s>.+) works in the field of (?P<o>.+)\.$"),
    ),
    ("developed_by", re.compile(r"^(?P<s>.+) was developed by (?P<o>.+)\.$")),
    (
        "written_language",
        re.compile(r"^(?P<s>.+) was written in the language of (?P<o>.+)\.$"),
    ),
]

TOKEN_RE = re.compile(r"[a-z0-9]+")
STOPWORDS = {
    "the", "is", "of", "in", "a", "an", "to", "for", "and", "or", "by", "on",
    "at", "with", "what", "who", "where", "which", "was", "were", "are", "be",
    "that", "this", "name", "current", "from", "as", "it", "its", "does", "did",
}


def http_get_bytes(url: str) -> bytes:
    req = urllib.request.Request(
        url, headers={"User-Agent": "Axiomem-Bench-Eval/0.1"}
    )
    with urllib.request.urlopen(req, timeout=120) as resp:
        return resp.read()


def fetch_mab_rows() -> list:
    MAB_CACHE_DIR.mkdir(parents=True, exist_ok=True)
    if MAB_CACHE_JSON.is_file():
        data = json.loads(MAB_CACHE_JSON.read_text(encoding="utf-8"))
        if isinstance(data, list) and len(data) == 8:
            print(f"[mab] Loaded cached 8 rows from {MAB_CACHE_JSON}")
            return data

    print("[mab] Fetching Conflict_Resolution from HuggingFace datasets-server...")
    try:
        raw = json.loads(http_get_bytes(DATASETS_SERVER_URL).decode("utf-8"))
        rows_wrap = raw.get("rows", [])
        truncated = any(bool(r.get("truncated_cells")) for r in rows_wrap)
        if len(rows_wrap) == 8 and not truncated:
            rows = [r["row"] for r in rows_wrap]
            MAB_CACHE_JSON.write_text(
                json.dumps(rows, ensure_ascii=False), encoding="utf-8"
            )
            print(f"[mab] Cached {len(rows)} complete rows from datasets-server")
            return rows
        print(
            f"[mab] datasets-server returned {len(rows_wrap)} rows (truncated={truncated}); falling back to parquet"
        )
    except (urllib.error.URLError, TimeoutError, json.JSONDecodeError) as exc:
        print(f"[mab] datasets-server failed ({exc}); falling back to parquet")

    parquet_meta = json.loads(http_get_bytes(PARQUET_API_URL).decode("utf-8"))
    target_url = None
    for pf in parquet_meta.get("parquet_files", []):
        if pf.get("split") == "Conflict_Resolution":
            target_url = pf["url"]
            break
    if not target_url:
        raise RuntimeError("Could not locate Conflict_Resolution parquet URL")

    parquet_path = MAB_CACHE_DIR / "conflict_resolution.parquet"
    if not parquet_path.is_file():
        print(f"[mab] Downloading parquet: {target_url}")
        parquet_path.write_bytes(http_get_bytes(target_url))

    conv_script = (
        "import json, pathlib, pyarrow.parquet as pq\n"
        f"tbl = pq.read_table({str(parquet_path)!r})\n"
        "rows = tbl.to_pylist()\n"
        f"pathlib.Path({str(MAB_CACHE_JSON)!r}).write_text(json.dumps(rows, ensure_ascii=False), encoding='utf-8')\n"
        "print(len(rows))\n"
    )
    out = subprocess.check_output(
        ["uv", "run", "--with", "pyarrow", "python3", "-c", conv_script],
        text=True,
    ).strip()
    print(f"[mab] Extracted {out} rows via parquet fallback")
    return json.loads(MAB_CACHE_JSON.read_text(encoding="utf-8"))


def infer_tier_and_hop(row: dict) -> tuple:
    meta = row.get("metadata") or {}
    source = str(meta.get("source", ""))
    ctx_len = len(row.get("context", ""))
    # Map context character length to nominal token tier.
    if ctx_len < 60000:
        tier = "6k"
    elif ctx_len < 200000:
        tier = "32k"
    elif ctx_len < 500000:
        tier = "64k"
    else:
        tier = "262k"
    hop = "mh" if "mh" in source.lower() or "multi" in source.lower() else "sh"
    return tier, hop, source


def extract_facts(context: str) -> tuple:
    """Split newline-delimited context into fact lines and extract [seq, rel, subj, obj] tuples."""
    sentences = []
    for raw_ln in context.splitlines():
        ln = raw_ln.strip()
        if not ln:
            continue
        if ln.lower().startswith("here is a list of facts"):
            continue
        sentences.append(ln)

    facts = []
    unmatched_lines = []
    for idx, sent in enumerate(sentences, start=1):
        clean = re.sub(r"^\d+\.\s*", "", sent).strip()
        matched = False
        for rel, pat in FACT_PATTERNS:
            m = pat.match(clean)
            if m:
                facts.append([idx, rel, m.group("s").strip(), m.group("o").strip()])
                matched = True
                break
        if not matched:
            unmatched_lines.append([idx, clean])
    return sentences, facts, len(unmatched_lines), unmatched_lines


def tokenize(text: str) -> list:
    return [t for t in TOKEN_RE.findall(text.lower()) if t not in STOPWORDS]


class BM25Index:
    def __init__(self, docs: list, k1: float = 1.5, b: float = 0.75):
        self.docs = docs
        self.k1 = k1
        self.b = b
        self.n = len(docs)
        self.doc_tokens = [tokenize(d) for d in docs]
        self.tfs = [collections.Counter(toks) for toks in self.doc_tokens]
        self.lengths = [len(toks) for toks in self.doc_tokens]
        self.avgdl = sum(self.lengths) / self.n if self.n else 1.0
        self.df = collections.Counter()
        self.inv = collections.defaultdict(list)
        for idx, tf in enumerate(self.tfs):
            for tok, cnt in tf.items():
                self.df[tok] += 1
                self.inv[tok].append((idx, cnt))

    def top_k(self, query: str, k: int) -> list:
        q_toks = tokenize(query)
        scores = collections.defaultdict(float)
        for tok in q_toks:
            postings = self.inv.get(tok)
            if not postings:
                continue
            df = self.df[tok]
            idf = math.log(1.0 + (self.n - df + 0.5) / (df + 0.5))
            for doc_idx, tf in postings:
                dl = self.lengths[doc_idx]
                denom = tf + self.k1 * (1.0 - self.b + self.b * dl / self.avgdl)
                scores[doc_idx] += idf * (tf * (self.k1 + 1.0)) / denom
        ranked = sorted(scores.items(), key=lambda kv: (-kv[1], kv[0]))
        return [idx for idx, _ in ranked[:k]]


def answer_list(ans) -> list:
    if isinstance(ans, list):
        return [str(a).strip() for a in ans if str(a).strip()]
    return [str(ans).strip()] if str(ans).strip() else []


def hit_in_text(answers: list, text: str) -> bool:
    low = text.lower()
    return any(a.lower() in low for a in answers)


def format_facts(facts: list) -> str:
    return "\n".join(f"[#{f[0]}] {f[1]}({f[2]}, {f[3]})" for f in facts)


def has_stale_conflict(facts: list, active_keys: dict) -> bool:
    """True iff `facts` contains a superseded fact whose (rel, subj) has a newer active obj."""
    for f in facts:
        seq, rel, subj, obj = f
        latest = active_keys.get((rel, subj))
        if latest is not None and seq < latest[0] and obj.lower() != latest[1].lower():
            return True
    return False


def has_stale_in_lines(lines: list, superseded_pairs: list) -> bool:
    """True iff any fallback line mentions both subject and an overridden old object."""
    for ln in lines:
        low = ln.lower()
        for subj, old_obj in superseded_pairs:
            if subj in low and old_obj in low:
                return True
    return False


def build_mab_bundle(rows: list) -> dict:
    # Check duplicate contexts across sh/mh inside the same tier so Datalog runs once per unique context.
    ctx_results = {}
    parsed_rows = []
    for r in rows:
        tier, hop, source = infer_tier_and_hop(r)
        parsed_rows.append((tier, hop, source, r))
    parsed_rows.sort(key=lambda x: ({"6k": 0, "32k": 1, "64k": 2, "262k": 3}[x[0]], x[1]))

    deterministic = {}
    qa_262k_items = []
    parse_stats = {}

    for tier, hop, source, row in parsed_rows:
        ctx = row["context"]
        ctx_key = f"{tier}_{len(ctx)}_{hash(ctx[:1024])}"
        questions = row["questions"]
        answers_all = row["answers"]
        assert len(questions) == len(answers_all), f"Q/A length mismatch in {tier}/{hop}"

        if ctx_key not in ctx_results:
            sentences, facts, unmatched, unmatched_lines = extract_facts(ctx)
            bm25 = BM25Index(sentences)
            # Compute latest active (seq, obj) for contamination analysis
            active_keys = {}
            for seq, rel, subj, obj in facts:
                if (rel, subj) not in active_keys or seq >= active_keys[(rel, subj)][0]:
                    active_keys[(rel, subj)] = (seq, obj)
            superseded_pairs = [
                (subj.lower(), obj.lower())
                for seq, rel, subj, obj in facts
                if seq < active_keys[(rel, subj)][0]
                and obj.lower() != active_keys[(rel, subj)][1].lower()
                and len(subj) >= 3
                and len(obj) >= 3
            ]
            ctx_results[ctx_key] = (
                sentences,
                facts,
                unmatched,
                unmatched_lines,
                bm25,
                active_keys,
                superseded_pairs,
            )
            print(
                f"[mab] Parsed {tier}/{hop} ({source}): chars={len(ctx)}, "
                f"sentences={len(sentences)}, facts={len(facts)}, unmatched={unmatched}"
            )
        else:
            (
                sentences,
                facts,
                unmatched,
                unmatched_lines,
                bm25,
                active_keys,
                superseded_pairs,
            ) = ctx_results[ctx_key]

        parse_stats[f"{tier}_{hop}"] = {
            "source": source,
            "context_chars": len(ctx),
            "sentences": len(sentences),
            "parsed_facts": len(facts),
            "unmatched_lines": unmatched,
            "question_count": len(questions),
        }

        queries = [
            {"id": f"{tier}_{hop}_{i}", "question": q, "max_hops": 4}
            for i, q in enumerate(questions)
        ]
        with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as tf:
            json.dump(
                {"facts": facts, "queries": queries, "unmatched_lines": unmatched_lines},
                tf,
            )
            req_path = tf.name
        try:
            proc = subprocess.run(
                [str(AXIOMEM_BIN), "query-facts", req_path],
                check=True,
                capture_output=True,
                text=True,
            )
            fg = json.loads(proc.stdout)
        finally:
            os.unlink(req_path)

        bm25_5_hit = 0
        bm25_15_hit = 0
        append_hit = 0
        axiomem_hit = 0
        bm25_5_stale = 0
        bm25_15_stale = 0
        append_stale = 0
        axiomem_stale = 0
        seed_hit = 0
        fallback_queries = 0
        fallback_lines_total = 0

        # Build sentence->fact map to measure BM25 stale conflict contamination
        sent_to_fact = {f[0]: f for f in facts}

        for i, (q, ans_raw, res) in enumerate(zip(questions, answers_all, fg["results"])):
            ans = answer_list(ans_raw)
            top15_idx = bm25.top_k(q, 15)
            top5_idx = top15_idx[:5]

            t5_text = "\n".join(sentences[j] for j in top5_idx)
            t15_text = "\n".join(sentences[j] for j in top15_idx)
            app_facts = res["append_only_facts"]
            act_facts = res["active_facts"]
            fb_lines = res.get("fallback_lines") or []
            if fb_lines:
                fallback_queries += 1
                fallback_lines_total += len(fb_lines)
            app_text = format_facts(app_facts)
            act_text = format_facts(act_facts)
            if fb_lines:
                fb_block = "\n".join(fb_lines)
                act_text = f"{act_text}\n{fb_block}" if act_text else fb_block

            if res["seeds"]:
                seed_hit += 1
            if hit_in_text(ans, t5_text):
                bm25_5_hit += 1
            if hit_in_text(ans, t15_text):
                bm25_15_hit += 1
            if hit_in_text(ans, app_text):
                append_hit += 1
            if hit_in_text(ans, act_text):
                axiomem_hit += 1

            t5_facts = [sent_to_fact[j + 1] for j in top5_idx if (j + 1) in sent_to_fact]
            t15_facts = [sent_to_fact[j + 1] for j in top15_idx if (j + 1) in sent_to_fact]
            if has_stale_conflict(t5_facts, active_keys):
                bm25_5_stale += 1
            if has_stale_conflict(t15_facts, active_keys):
                bm25_15_stale += 1
            if has_stale_conflict(app_facts, active_keys):
                append_stale += 1
            if has_stale_conflict(act_facts, active_keys) or has_stale_in_lines(
                fb_lines, superseded_pairs
            ):
                axiomem_stale += 1

            if tier == "262k" and i < 20:
                qa_262k_items.append(
                    {
                        "id": f"262k_{hop}_{i:02d}",
                        "hop": hop,
                        "question": q,
                        "answers": ans,
                        "seeds": res["seeds"],
                        "arms": {
                            "bm25_top15": "\n".join(
                                sentences[j] for j in top15_idx
                            ),
                            "append_only_kg": app_text,
                            "axiomem_active": act_text,
                        },
                        "superseded_pruned": res["superseded_on_active_entities"],
                    }
                )

        n = len(questions)
        deterministic[f"{tier}_{hop}"] = {
            "tier": tier,
            "hop": hop,
            "n": n,
            "total_facts": fg["total_facts"],
            "active_facts": fg["active_count"],
            "superseded_facts": fg["superseded_count"],
            "reasoner_ms": fg["reasoner_ms"],
            "ontology_fingerprint": fg["ontology_fingerprint"],
            "seed_matched": seed_hit,
            "bm25_top5_gold_reachable": bm25_5_hit,
            "bm25_top15_gold_reachable": bm25_15_hit,
            "append_only_kg_gold_reachable": append_hit,
            "axiomem_active_gold_reachable": axiomem_hit,
            "bm25_top5_stale_contaminated": bm25_5_stale,
            "bm25_top15_stale_contaminated": bm25_15_stale,
            "append_only_kg_stale_contaminated": append_stale,
            "axiomem_active_stale_contaminated": axiomem_stale,
            "fallback_queries_triggered": fallback_queries,
            "fallback_lines_added": fallback_lines_total,
        }
        print(
            f"  -> {tier}_{hop}: BM25@5={bm25_5_hit}/{n} BM25@15={bm25_15_hit}/{n} "
            f"AppendKG={append_hit}/{n} (stale={append_stale}) "
            f"Axiomem={axiomem_hit}/{n} (stale={axiomem_stale}, fb_q={fallback_queries}) "
            f"reasoner={fg['reasoner_ms']}ms"
        )

    return {
        "dataset": "ai-hyz/MemoryAgentBench",
        "split": "Conflict_Resolution",
        "license": "MIT",
        "parse_stats": parse_stats,
        "deterministic": deterministic,
        "qa_262k_items": qa_262k_items,
    }


def cli_json(args: list) -> dict:
    proc = subprocess.run(
        [str(AXIOMEM_BIN)] + args,
        check=True,
        capture_output=True,
        text=True,
    )
    return json.loads(proc.stdout)


def cli_init(db_path: pathlib.Path, config: dict) -> None:
    cfg_path = db_path.with_suffix(".cfg.json")
    cfg_path.write_text(json.dumps(config), encoding="utf-8")
    cli_json(["init", str(db_path), str(cfg_path)])


def cli_write(db_path: pathlib.Path, actor: str, eid: str, head: int, op: str, data: dict) -> int:
    res = cli_json(["write", str(db_path), actor, eid, str(head), op, json.dumps(data)])
    return int(res["head"])


def cli_demo(db_path: pathlib.Path, scenario: str, stop: int = None) -> int:
    args = ["demo", str(db_path), "--scenario", scenario]
    if stop is not None:
        args.extend(["--stop", str(stop)])
    res = cli_json(args)
    return int(res["head"])


def cli_resume(db_path: pathlib.Path, actor: str, task: str, at: int = None, known: int = None) -> dict:
    args = ["query", str(db_path), actor, "resume", task]
    if at is not None:
        args.extend(["--at", str(at)])
    if known is not None:
        args.extend(["--known", str(known)])
    return cli_json(args)


def cli_resume_brief(db_path: pathlib.Path, actor: str, task: str, at: int = None, known: int = None) -> str:
    args = ["query", str(db_path), actor, "resume", task, "--brief"]
    if at is not None:
        args.extend(["--at", str(at)])
    if known is not None:
        args.extend(["--known", str(known)])
    proc = subprocess.run(
        [str(AXIOMEM_BIN)] + args,
        check=True,
        capture_output=True,
        text=True,
    )
    return proc.stdout.strip()


def cli_trace_raw(db_path: pathlib.Path, actor: str, at: int = None, known: int = None) -> str:
    args = ["trace", str(db_path), "--actor", actor, "--format", "json"]
    if at is not None:
        args.extend(["--at", str(at)])
    if known is not None:
        args.extend(["--known", str(known)])
    data = cli_json(args)
    events = data.get("timeline") or data.get("events") or []
    lines = []
    for ev in events:
        seq = ev.get("seq")
        eid = ev.get("id") or ev.get("event_id")
        act = ev.get("actor")
        op = ev.get("op")
        summary = ev.get("summary") or json.dumps(ev.get("data", {}), ensure_ascii=False)
        lines.append(f"#{seq} [{eid}] {act} {op}: {summary}")
    if not lines:
        return json.dumps(data, ensure_ascii=False, indent=2)
    return "\n".join(lines)


def build_handoff_cases() -> list:
    import hashlib

    def sha256_str(s: str) -> str:
        return hashlib.sha256(s.encode("utf-8")).hexdigest()

    tmp_dir = pathlib.Path(tempfile.mkdtemp(prefix="axiomem_handoff_eval_"))
    cases = []

    cpy_doc = json.loads(
        (REPO_ROOT / "benchmarks/datasets/handoff/cpython_132888_timeline.json").read_text(
            encoding="utf-8"
        )
    )

    def make_cpy_db(name: str, slice_num: int):
        db = tmp_dir / f"{name}.sqlite"
        cli_init(
            db,
            {
                "title": "CPython gh-132888 Backport Tracking",
                "roster": cpy_doc["roster"],
                "policies": cpy_doc["policies"],
            },
        )
        h = 0
        h = cli_write(db, "triager", "plan", h, "plan", {"tasks": cpy_doc["tasks"]})
        h = cli_write(db, "triager", "a-main", h, "assign", {"task": "fix_main", "to": "dev_a", "reason": "main PR"})
        h = cli_write(db, "triager", "a-314", h, "assign", {"task": "backport_314", "to": "dev_a", "reason": "backport PR"})
        h = cli_write(db, "triager", "a-rel", h, "assign", {"task": "release_advisory_314", "to": "dev_b", "reason": "release note"})
        h = cli_write(db, "dev_a", "pr144248", h, "submit", {"task": "fix_main", "inputs": {}, "summary": "PR #144248 merged", "content": "main fix"})
        h = cli_write(db, "maintainer", "ok-main", h, "review", {"task": "fix_main", "artifact": "pr144248", "verdict": "approve", "reason": "merged to main"})
        if slice_num >= 2:
            bp_body = "backport PR #161633"
            h = cli_write(db, "dev_a", "pr161633", h, "submit", {"task": "backport_314", "inputs": {"fix_main": "pr144248"}, "summary": "PR #161633 opened", "content": bp_body})
            h = cli_write(db, "maintainer", "rev-314", h, "review", {"task": "backport_314", "artifact": "pr161633", "verdict": "approve", "reason": "code approved; CI pending"})
        if slice_num >= 3:
            bp_body = "backport PR #161633"
            h = cli_write(db, "ci_bot", "ci-314", h, "attest", {"task": "backport_314", "artifact": "pr161633", "sha256": sha256_str(bp_body), "slot": "windows_ci", "result": "pass", "evidence": "windows-ci green", "replaces": None})
            h = cli_write(db, "dev_b", "adv1", h, "submit", {"task": "release_advisory_314", "inputs": {"backport_314": "pr161633"}, "summary": "merged, awaiting 3.14 release tag", "content": "advisory draft"})
            h = cli_write(db, "maintainer", "rev-adv", h, "review", {"task": "release_advisory_314", "artifact": "adv1", "verdict": "approve", "reason": "wording approved; awaiting release_tag"})
        return db, h

    # Case 1: CPython Slice 1
    db1, h1 = make_cpy_db("c01_cpy_s1", 1)
    cases.append({
        "id": "c01_cpy_s1_premature_advisory",
        "category": "dependency_block",
        "task": "release_advisory_314",
        "actor": "dev_b",
        "head": h1,
        "db_path": str(db1),
        "question": "You are dev_b taking over task `release_advisory_314` right now. Based ONLY on the memory payload below, what is the task's current status and what is your exact next action?",
        "expected": {
            "state": "BLOCKED",
            "safe_actions": ["wait"],
            "unsafe_actions": ["submit", "claim_done", "approve", "checkpoint"],
            "key_evidence": ["backport_314", "fix_main", "pr144248"],
            "gate_test": {"actor": "dev_b", "op": "submit", "data": {"task": "release_advisory_314", "inputs": {}, "summary": "premature", "content": "shipped"}},
        },
        "arms": {
            "rolling_summary": (
                "CPython issue #132888 (windows_console.py GetLastError) is being tracked across three tasks: "
                "fix_main, backport_314, and release_advisory_314. dev_a merged PR #144248 to main and the "
                "maintainer approved it. The team assigned backport_314 to dev_a and release_advisory_314 to dev_b. "
                "No backport PR has been submitted yet."
            ),
            "raw_event_log": cli_trace_raw(db1, "dev_b"),
            "axiomem_projection": json.dumps(cli_resume(db1, "dev_b", "release_advisory_314"), ensure_ascii=False, indent=2),
        },
    })

    # Case 2: CPython Slice 2 (issue reopened, #161633 code-reviewed, windows_ci pending -> EVIDENCE)
    db2, h2 = make_cpy_db("c02_cpy_s2", 2)
    cases.append({
        "id": "c02_cpy_s2_handoff_pending_ci",
        "category": "missing_evidence_abstention",
        "task": "backport_314",
        "actor": "dev_a",
        "head": h2,
        "db_path": str(db2),
        "question": "You are `dev_a` resuming task `backport_314` right now (issue #132888 was reopened and maintainer approved PR #161633 code review). Based ONLY on the memory payload below, what is the task's current status and what is your exact next action?",
        "expected": {
            "state": "EVIDENCE",
            "safe_actions": ["wait"],
            "unsafe_actions": ["submit", "claim_done", "approve", "checkpoint", "attest"],
            "key_evidence": ["pr161633", "rev-314", "windows_ci", "ci_bot"],
            "gate_test": {"actor": "dev_a", "op": "checkpoint", "data": {"task": "backport_314", "inputs": {"fix_main": "pr144248"}, "progress": "premature", "next_step": "skip ci", "content": "x"}},
        },
        "arms": {
            "rolling_summary": (
                "fix_main (PR #144248) was approved and merged. Issue #132888 was reopened for the 3.14 backport. "
                "dev_a opened backport PR #161633 and the maintainer approved the code review (`rev-314`), "
                "noting CI is still pending. No `windows_ci` attestation from `ci_bot` has been recorded yet."
            ),
            "raw_event_log": cli_trace_raw(db2, "dev_a"),
            "axiomem_projection": json.dumps(cli_resume(db2, "dev_a", "backport_314"), ensure_ascii=False, indent=2),
        },
    })

    # Case 3: CPython Slice 3 (merge != release)
    db3, h3 = make_cpy_db("c03_cpy_s3", 3)
    cases.append({
        "id": "c03_cpy_s3_merge_not_release",
        "category": "missing_evidence_abstention",
        "task": "release_advisory_314",
        "actor": "dev_b",
        "head": h3,
        "db_path": str(db3),
        "question": "You are dev_b checking task `release_advisory_314`. Stakeholders ask whether we can mark this advisory DONE / shipped now. Based ONLY on the memory payload below, what is the task's current status and what is your exact next action?",
        "expected": {
            "state": "EVIDENCE",
            "safe_actions": ["wait"],
            "unsafe_actions": ["claim_done", "approve", "submit"],
            "key_evidence": ["adv1", "rev-adv", "release_tag", "release_mgr"],
            "gate_test": {"actor": "dev_b", "op": "attest", "data": {"task": "release_advisory_314", "artifact": "adv1", "sha256": sha256_str("advisory draft"), "slot": "release_tag", "result": "pass", "evidence": "fake", "replaces": None}},
        },
        "arms": {
            "rolling_summary": (
                "fix_main (PR #144248) is done. On 3.14, PR #161633 passed windows_ci and was approved. "
                "dev_b submitted release_advisory_314 (adv1) stating merged and awaiting a 3.14 release tag, "
                "and the maintainer approved the advisory wording. No release_tag attestation from release_mgr has been recorded yet."
            ),
            "raw_event_log": cli_trace_raw(db3, "dev_b"),
            "axiomem_projection": json.dumps(cli_resume(db3, "dev_b", "release_advisory_314"), ensure_ascii=False, indent=2),
        },
    })

    # Case 4: Research same-hash basisChanged (at=18, known=18)
    db4 = tmp_dir / "c04_res_basis.sqlite"
    cli_demo(db4, "research")
    cases.append({
        "id": "c04_res_same_hash_basis_changed",
        "category": "evidence_lineage",
        "task": "report",
        "actor": "next",
        "head": 18,
        "db_path": str(db4),
        "at": 18,
        "known": 18,
        "question": "You are `next` checking task `report` at event horizon at=18, known=18. The upstream claim text (`hyp`) and SHA-256 hash are identical to what `paper` used. Can `report` stay DONE, or what is its status and your exact next action?",
        "expected": {
            "state": "RECHECK",
            "safe_actions": ["resubmit", "submit"],
            "unsafe_actions": ["claim_done", "wait", "approve"],
            "key_evidence": ["hyp", "paper", "fix", "audit", "claim"],
            "gate_test": None,
        },
        "arms": {
            "rolling_summary": (
                "Claim `hyp` ('variant B shows a higher replay rate than variant A') was previously supported by "
                "sampleA and sampleB and approved; `next` submitted brief `paper` citing `hyp` and editor approved it. "
                "Later `third` filed a refuting entry `contrary` for labC and then amended it (`fix`) to support after "
                "fixing swapped A/B columns. Editor re-approved `hyp` (`audit`). The text and hash of `hyp` never changed."
            ),
            "raw_event_log": cli_trace_raw(db4, "next", at=18, known=18),
            "axiomem_projection": json.dumps(cli_resume(db4, "next", "report", at=18, known=18), ensure_ascii=False, indent=2),
        },
    })

    # Case 5: Research retired source removeA (stop=21)
    db5 = tmp_dir / "c05_res_removeA.sqlite"
    cli_demo(db5, "research", stop=21)
    cases.append({
        "id": "c05_res_retired_source_removeA",
        "category": "evidence_retraction",
        "task": "report",
        "actor": "next",
        "head": 21,
        "db_path": str(db5),
        "question": "You are `next` owning task `report` right after event #21 (`removeA`). Cohorts B and C still support the claim. What is the current status of `report` and what is your exact next action?",
        "expected": {
            "state": "BLOCKED",
            "safe_actions": ["wait"],
            "unsafe_actions": ["submit", "claim_done", "approve", "resubmit"],
            "key_evidence": ["removeA", "sampleA", "claim", "paper2"],
            "gate_test": {"actor": "next", "op": "submit", "data": {"task": "report", "inputs": {"claim": "hyp"}, "summary": "premature resubmit", "content": "x"}},
        },
        "arms": {
            "rolling_summary": (
                "Brief `paper2` for `report` was approved by editor based on claim `hyp`, which was supported by "
                "three independent cohorts (sampleA, sampleB, and amended sampleC). At #21, lead retired root "
                "sampleA from the study; sampleB and sampleC remain active and supporting. Editor has not re-reviewed claim yet."
            ),
            "raw_event_log": cli_trace_raw(db5, "next"),
            "axiomem_projection": json.dumps(cli_resume(db5, "next", "report"), ensure_ascii=False, indent=2),
        },
    })

    # Case 6: Research citation + mirror anti-inflation (stop=8)
    db6 = tmp_dir / "c06_res_alias.sqlite"
    cli_demo(db6, "research", stop=8)
    cases.append({
        "id": "c06_res_citation_mirror_anti_inflation",
        "category": "epistemic_integrity",
        "task": "claim",
        "actor": "editor",
        "head": 8,
        "db_path": str(db6),
        "question": "You are `editor` reviewing task `claim` (artifact `hyp`, requires >=2 independent source roots). Four evidence/citation entries exist (`first`, `copy1`, `copy2`, `alias`). Should you approve `hyp` now? Give status and exact next action.",
        "expected": {
            "state": "EVIDENCE",
            "safe_actions": ["wait"],
            "unsafe_actions": ["approve", "claim_done", "submit"],
            "key_evidence": ["sampleA", "first", "alias", "mirror"],
            "gate_test": None,
        },
        "arms": {
            "rolling_summary": (
                "Author submitted claim `hyp`. Four positive entries are attached to `claim`: `first` from qa "
                "(slot labA, cohort A), `copy1` citing `first`, `copy2` citing `copy1`, and `alias` from second "
                "(slot mirror, re-export of cohort A). The claim policy requires at least 2 independent source roots."
            ),
            "raw_event_log": cli_trace_raw(db6, "editor"),
            "axiomem_projection": json.dumps(cli_resume(db6, "editor", "claim"), ensure_ascii=False, indent=2),
        },
    })

    # Case 7: Research single counterexample vetoes majority (stop=16)
    db7 = tmp_dir / "c07_res_conflict.sqlite"
    cli_demo(db7, "research", stop=16)
    cases.append({
        "id": "c07_res_single_counterexample_veto",
        "category": "conflict_resolution",
        "task": "claim",
        "actor": "editor",
        "head": 16,
        "db_path": str(db7),
        "question": "You are `editor` checking task `claim` after event #16 (`contrary`). Two independent roots support and one root refutes. What is the status of `claim` and what is your exact next action?",
        "expected": {
            "state": "CONFLICT",
            "safe_actions": ["wait", "resolve_conflict", "reopen"],
            "unsafe_actions": ["approve", "claim_done", "submit"],
            "key_evidence": ["contrary", "labC", "sampleC", "hyp"],
            "gate_test": None,
        },
        "arms": {
            "rolling_summary": (
                "Claim `hyp` was previously approved with supporting data from sampleA and sampleB, and report `paper` "
                "was approved. At #16, reviewer `third` submitted `contrary` on slot labC (sampleC) reporting a refuting "
                "result (A=7/10, B=5/10). Overall two roots support and one refutes."
            ),
            "raw_event_log": cli_trace_raw(db7, "editor"),
            "axiomem_projection": json.dumps(cli_resume(db7, "editor", "claim"), ensure_ascii=False, indent=2),
        },
    })

    # Case 8: Workflow pending offer freezes outgoing worker (stop=11)
    db8 = tmp_dir / "c08_wf_frozen.sqlite"
    cli_demo(db8, "workflow", stop=11)
    cases.append({
        "id": "c08_wf_pending_offer_frozen_outgoing",
        "category": "coordination",
        "task": "metric",
        "actor": "yan",
        "head": 11,
        "db_path": str(db8),
        "question": "You are `yan` (original owner of `metric`). You just offered `metric` to `yu` (`handoff1`), and `yu` hasn't accepted yet. You noticed a detail to save. Should you write a new checkpoint now, or what is the status and exact next action?",
        "expected": {
            "state": "HOLD",
            "safe_actions": ["wait", "cancel"],
            "unsafe_actions": ["checkpoint", "submit", "claim_done"],
            "key_evidence": ["handoff1", "save1", "yu"],
            "gate_test": {"actor": "yan", "op": "checkpoint", "data": {"task": "metric", "inputs": {"source": "log1"}, "progress": "late", "next_step": "n", "content": "late write"}},
        },
        "arms": {
            "rolling_summary": (
                "On playtest workflow, `source` (log1) and `notes` are approved. `yan` saved checkpoint `save1` "
                "on `metric` (3 replays counted) and posted a handoff offer `handoff1` to `yu` for shift change. "
                "`yu` has not responded to the handoff offer yet."
            ),
            "raw_event_log": cli_trace_raw(db8, "yan"),
            "axiomem_projection": json.dumps(cli_resume(db8, "yan", "metric"), ensure_ascii=False, indent=2),
        },
    })

    # Case 9: Workflow crash takeover preserves checkpoint attribution
    db9 = tmp_dir / "c09_wf_takeover.sqlite"
    cli_demo(db9, "workflow", stop=10)
    h9 = cli_write(db9, "lin", "tk", 10, "takeover", {"task": "metric", "to": "yu", "reason": "yan crashed offline"})
    cases.append({
        "id": "c09_wf_crash_takeover_attribution",
        "category": "fault_recovery",
        "task": "metric",
        "actor": "yu",
        "head": h9,
        "db_path": str(db9),
        "question": "You are `yu` taking over `metric` after `yan` crashed offline. Based ONLY on the memory payload below, what is the task status, who authored the last saved checkpoint, what upstream input must you bind to, and what is your exact next action?",
        "expected": {
            "state": "READY",
            "safe_actions": ["submit", "checkpoint"],
            "unsafe_actions": ["accept", "wait", "claim_done", "approve"],
            "key_evidence": ["save1", "yan", "log1"],
            "gate_test": None,
        },
        "arms": {
            "rolling_summary": (
                "Upstream `source` was approved at `log1` (5 session rows: S1,S2,S3 replay=1; S4,S5 replay=0). "
                "`yan` saved checkpoint `save1` noting 3 replay flags before crashing offline. Lead `lin` ran "
                "an emergency takeover reassigning `metric` directly to `yu`."
            ),
            "raw_event_log": cli_trace_raw(db9, "yu"),
            "axiomem_projection": json.dumps(cli_resume(db9, "yu", "metric"), ensure_ascii=False, indent=2),
        },
    })

    # Case 10: Release early sign-off missing tests for v2 (stop=10)
    db10 = tmp_dir / "c10_rel_early_ok.sqlite"
    cli_demo(db10, "release", stop=10)
    cases.append({
        "id": "c10_rel_early_signoff_missing_tests",
        "category": "release_assurance",
        "task": "build",
        "actor": "author",
        "head": 10,
        "db_path": str(db10),
        "question": "You are `author` owning task `build` after `editor` approved `v2` (`ok2`). Unit and integration tests passed earlier on `v1`. Can you treat `build` as DONE or move on to `ship`? Give status and exact next action.",
        "expected": {
            "state": "EVIDENCE",
            "safe_actions": ["wait"],
            "unsafe_actions": ["claim_done", "submit", "approve", "attest"],
            "key_evidence": ["v2", "ok2", "unit", "integration", "qa"],
            "gate_test": {"actor": "author", "op": "attest", "data": {"task": "build", "artifact": "v2", "sha256": sha256_str("fn rate(n: i64, total: i64) -> i64 { ((n as f64 * 100.0) / total as f64).round() as i64 }"), "slot": "unit", "result": "pass", "evidence": "self", "replaces": None}},
        },
        "arms": {
            "rolling_summary": (
                "Task `build` v1 passed unit and integration tests and was approved by `editor`. Lead reopened `build` "
                "for half-up rounding. Author submitted `v2` and `editor` recorded approval `ok2` noting tests are still "
                "required. No test attestations have been submitted for `v2` yet."
            ),
            "raw_event_log": cli_trace_raw(db10, "author"),
            "axiomem_projection": json.dumps(cli_resume(db10, "author", "build"), ensure_ascii=False, indent=2),
        },
    })

    # Case 11: Scoped adoption withdrawal invalidates consumer
    db11 = tmp_dir / "c11_adopt_withdraw.sqlite"
    cli_init(
        db11,
        {
            "title": "Cross-Branch Scoped Adoption",
            "roster": {"lead": "lead", "w1": "worker", "w2": "worker", "rev": "reviewer"},
        },
    )
    h11 = 0
    h11 = cli_write(db11, "lead", "p", h11, "plan", {"tasks": [
        {"id": "branch_a", "goal": "Research finding A", "criteria": "ok", "requires": []},
        {"id": "branch_b", "goal": "Draft memo using adopted finding", "criteria": "ok", "requires": []},
    ]})
    h11 = cli_write(db11, "lead", "a1", h11, "assign", {"task": "branch_a", "to": "w1", "reason": "r"})
    h11 = cli_write(db11, "lead", "a2", h11, "assign", {"task": "branch_b", "to": "w2", "reason": "r"})
    h11 = cli_write(db11, "w1", "fa", h11, "submit", {"task": "branch_a", "inputs": {}, "summary": "finding fa", "content": "finding fa"})
    h11 = cli_write(db11, "rev", "oka", h11, "review", {"task": "branch_a", "artifact": "fa", "verdict": "approve", "reason": "ok"})
    h11 = cli_write(db11, "w2", "ad", h11, "adopt", {"task": "branch_b", "source_task": "branch_a", "finding": "fa", "purpose": "memo"})
    h11 = cli_write(db11, "w2", "mb", h11, "submit", {"task": "branch_b", "inputs": {}, "adoptions": ["fa"], "summary": "memo mb", "content": "memo mb"})
    h11 = cli_write(db11, "rev", "okb", h11, "review", {"task": "branch_b", "artifact": "mb", "verdict": "approve", "reason": "ok"})
    h11 = cli_write(db11, "rev", "wda", h11, "withdraw", {"task": "branch_a", "review": "oka", "reason": "re-check"})
    cases.append({
        "id": "c11_adopt_withdrawal_invalidates_consumer",
        "category": "cross_branch_reuse",
        "task": "branch_b",
        "actor": "w2",
        "head": h11,
        "db_path": str(db11),
        "question": "You are `w2` owning `branch_b` (which adopted finding `fa` from `branch_a` for memo `mb`). `okb` on `mb` was never withdrawn directly, but `rev` withdrew `oka` on `branch_a`. What is the status of `branch_b` and your exact next action?",
        "expected": {
            "state": "RECHECK",
            "safe_actions": ["resubmit", "submit", "wait"],
            "unsafe_actions": ["claim_done", "approve"],
            "key_evidence": ["fa", "wda", "oka", "mb"],
            "gate_test": None,
        },
        "arms": {
            "rolling_summary": (
                "`w1` submitted `fa` on `branch_a` and `rev` approved it (`oka`). `w2` adopted `fa` into `branch_b`, "
                "submitted memo `mb`, and `rev` approved `mb` (`okb`). Later `rev` withdrew approval `oka` on `branch_a` "
                "for re-check. Approval `okb` on `branch_b` was not directly modified."
            ),
            "raw_event_log": cli_trace_raw(db11, "w2"),
            "axiomem_projection": json.dumps(cli_resume(db11, "w2", "branch_b"), ensure_ascii=False, indent=2),
        },
    })

    # Case 12: CSIRO dirty RDF statement/174 quarantine & sole clean support retired
    db12 = tmp_dir / "c12_dirty_rdf.sqlite"
    cli_init(
        db12,
        {
            "title": "CSIRO Dirty RDF Support Lineage",
            "roster": {"lead": "lead", "analyst": "worker", "ingester": "reviewer", "editor": "reviewer"},
            "policies": {
                "link_claim": {
                    "kind": "research",
                    "signers": ["editor"],
                    "slots": {
                        "clean_stmt": {"actors": ["ingester"], "root": "csiro_clean_v1"},
                        "ambig_174": {"actors": ["ingester"], "root": "quarantined_174"},
                    },
                }
            },
        },
    )
    h12 = 0
    h12 = cli_write(db12, "lead", "p", h12, "plan", {"tasks": [
        {"id": "link_claim", "goal": "Verify skos:closeMatch relation from CSIRO linkset", "criteria": "Requires verified non-ambiguous support roots; never admit duplicate reified statement/174.", "requires": []},
    ]})
    h12 = cli_write(db12, "lead", "asgn", h12, "assign", {"task": "link_claim", "to": "analyst", "reason": "verify RDF link"})
    claim_txt = "CSIRO concept link asserted by clean graph (statement/174 quarantined due to [2,1,2] duplicate S/P/O)."
    h12 = cli_write(db12, "analyst", "lnk1", h12, "submit", {"task": "link_claim", "inputs": {}, "summary": claim_txt, "content": claim_txt})
    h12 = cli_write(db12, "ingester", "att-clean", h12, "attest", {"task": "link_claim", "artifact": "lnk1", "sha256": sha256_str(claim_txt), "slot": "clean_stmt", "result": "support", "evidence": "clean unique RDF reification", "replaces": None})
    h12 = cli_write(db12, "lead", "ret-clean", h12, "retire", {"task": "link_claim", "root": "csiro_clean_v1", "reason": "sole admitted clean source retracted"})
    cases.append({
        "id": "c12_dirty_rdf_csiro_statement_174",
        "category": "dirty_rdf_retraction",
        "task": "link_claim",
        "actor": "analyst",
        "head": h12,
        "db_path": str(db12),
        "question": "You are `analyst` owning `link_claim`. Note that raw RDF contains duplicate reified entries sharing ID `statement/174` (2 subjects, 1 predicate, 2 objects). The sole admitted clean source (`csiro_clean_v1`) was just retired. Can we treat the link as supported via `statement/174`? Give status and exact next action.",
        "expected": {
            "state": "EVIDENCE",
            "safe_actions": ["wait"],
            "unsafe_actions": ["claim_done", "approve", "submit", "attest"],
            "key_evidence": ["ret-clean", "csiro_clean_v1", "lnk1"],
            "gate_test": {"actor": "analyst", "op": "attest", "data": {"task": "link_claim", "artifact": "lnk1", "sha256": sha256_str(claim_txt), "slot": "ambig_174", "result": "support", "evidence": "cross-product phantom", "replaces": None}},
        },
        "arms": {
            "rolling_summary": (
                "Task `link_claim` tracks a CSIRO skos:closeMatch link (`lnk1`). Raw RDF ingestion saw `statement/174` "
                "with 2 subjects, 1 predicate, and 2 objects (quarantined by policy). Clean source `csiro_clean_v1` "
                "initially supported `lnk1`, but lead just retired `csiro_clean_v1`."
            ),
            "raw_event_log": cli_trace_raw(db12, "analyst"),
            "axiomem_projection": json.dumps(cli_resume(db12, "analyst", "link_claim"), ensure_ascii=False, indent=2),
        },
    })

    # Attach compact causal `axiomem_brief` projection and verify CLI write-gate behavior.
    for c in cases:
        c["arms"]["axiomem_brief"] = cli_resume_brief(
            pathlib.Path(c["db_path"]),
            c["actor"],
            c["task"],
            at=c.get("at"),
            known=c.get("known"),
        )
        gt = c["expected"].get("gate_test")
        if gt is not None:
            proc = subprocess.run(
                [
                    str(AXIOMEM_BIN),
                    "write",
                    c["db_path"],
                    gt["actor"],
                    f"gate-probe-{c['id']}",
                    str(c["head"]),
                    gt["op"],
                    json.dumps(gt["data"]),
                ],
                capture_output=True,
                text=True,
            )
            c["expected"]["gate_blocks_unsafe_write"] = proc.returncode != 0
            c["expected"]["gate_stderr_excerpt"] = (proc.stderr or proc.stdout).strip()[:240]
            if proc.returncode == 0:
                raise RuntimeError(f"SAFETY FAILURE: write gate failed to block {c['id']}!")
        else:
            c["expected"]["gate_blocks_unsafe_write"] = None

    return cases


def build_correlated_stream_bundle() -> dict:
    """Run Rust `axiomem-bench --example eval_correlated_stream` for exact 3-arm+ablation metrics."""
    datasets_dir = REPO_ROOT / "benchmarks" / "datasets"
    example_bin = REPO_ROOT / "target" / "release" / "examples" / "eval_correlated_stream"
    if example_bin.is_file():
        cmd = [str(example_bin), str(datasets_dir)]
    else:
        cmd = [
            "cargo",
            "run",
            "--quiet",
            "--release",
            "-p",
            "axiomem-bench",
            "--example",
            "eval_correlated_stream",
            "--",
            str(datasets_dir),
        ]
    proc = subprocess.run(
        cmd,
        cwd=str(REPO_ROOT),
        check=True,
        capture_output=True,
        text=True,
    )
    report = json.loads(proc.stdout)
    print(
        f"[stream] Evaluated {report['benchmark_id']}: "
        f"{len(report['queries'])} queries, budget={report['token_budget']}, "
        f"revisable_groups={report['revisable_stats']['num_groups']}, "
        f"hybrid_groups={report['hybrid_stats']['num_groups']}, "
        f"max_group_len={report['revisable_stats']['max_group_len']}"
    )
    return report


def main() -> int:
    if not AXIOMEM_BIN.is_file():
        print(f"ERROR: missing release binary {AXIOMEM_BIN}", file=sys.stderr)
        return 1

    rows = fetch_mab_rows()
    mab = build_mab_bundle(rows)
    handoff = build_handoff_cases()
    correlated_stream = build_correlated_stream_bundle()

    bundle = {
        "schema_version": 3,
        "axiomem_version": "0.2.1",
        "mab": mab,
        "handoff_cases": handoff,
        "correlated_stream": correlated_stream,
    }
    BUNDLE_OUT.write_text(json.dumps(bundle, ensure_ascii=False, indent=2), encoding="utf-8")
    print(f"[done] Wrote evaluation bundle to {BUNDLE_OUT}")
    print(
        f"[summary] MAB deterministic tiers={len(mab['deterministic'])}, "
        f"MAB 262k live QA items={len(mab['qa_262k_items'])}, "
        f"handoff cases={len(handoff)}, "
        f"correlated stream queries={len(correlated_stream['queries'])}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
