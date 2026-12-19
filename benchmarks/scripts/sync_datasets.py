#!/usr/bin/env python3
"""Fetch, verify, and manifest pinned open-source datasets for Axiomem benchmarks.

Uses Python 3.9+ standard library only. Never modifies files outside
`benchmarks/datasets/`.
"""

from __future__ import annotations

import argparse
import hashlib
import html
import json
import re
import sys
import urllib.request
from pathlib import Path
from typing import Dict, List, Optional

ROOT = Path(__file__).resolve().parents[1]
DATASETS_DIR = ROOT / "datasets"
MANIFEST_PATH = DATASETS_DIR / "MANIFEST.json"

UPSTREAM_FILES: List[Dict[str, Optional[str]]] = [
    {
        "path": "ontology/dcmi/dublin_core_terms.ttl",
        "track": "ontology",
        "dataset": "dcmi-terms",
        "url": "https://www.dublincore.org/specifications/dublin-core/dcmi-terms/dublin_core_terms.ttl",
        "pinned_revision": "dcmi-terms-official",
        "license": "CC-BY-4.0",
        "expected_sha256": "13df401072dd7015bf9d75162f3e41c8138075304b7b9cc1aa1e9c16db976797",
        "extract": None,
    },
    {
        "path": "ontology/w3c_prov_o/prov-o.ttl",
        "track": "ontology",
        "dataset": "w3c-prov-o",
        "url": "https://www.w3.org/ns/prov-o.ttl",
        "pinned_revision": "REC-prov-o-20130430",
        "license": "W3C-20150513",
        "expected_sha256": "7d203989f67b38bc",  # prefix verified below if full hash unset
        "extract": None,
    },
    {
        "path": "provenance/cwl_revsort/primary.cwlprov.provn",
        "track": "provenance",
        "dataset": "cwl-revsort",
        "url": "https://raw.githubusercontent.com/ResearchObject/runcrate/e0da7976dfc711376d84d6dcb78e48a98c306814/tests/data/revsort-run-1/metadata/provenance/primary.cwlprov.provn",
        "pinned_revision": "e0da7976dfc711376d84d6dcb78e48a98c306814",
        "license": "Apache-2.0",
        "expected_sha256": "1c6c449eef8543d951fe5d7505cc267c994056f335e18b92561ddf9fb2a0a368",
        "extract": None,
    },
    {
        "path": "provenance/cwl_revsort/ro-crate-metadata.json",
        "track": "provenance",
        "dataset": "cwl-revsort",
        "url": "https://www.researchobject.org/workflow-run-crate/profiles/0.5/provenance_run_crate/example3/ro-crate-metadata.json",
        "pinned_revision": "workflow-run-crate-0.5-example3",
        "license": "Apache-2.0",
        "expected_sha256": "17dbccb6b8efe8a015b3fdc8d2f2da0c332aa09ebf8fc58e3eeae93577be5124",
        "extract": None,
    },
    {
        "path": "provenance/glam/triangle.json",
        "track": "provenance",
        "dataset": "glam-trove",
        "url": "https://raw.githubusercontent.com/GLAM-Workbench/trove-ned-periodicals/0610865/ro-crate-metadata.json",
        "pinned_revision": "0610865",
        "license": "MIT",
        "expected_sha256": "5cdaec1e1a47e2a0e45343d3f6353adab2112f4f3583c1e08678c62f801f9ce8",
        "extract": None,
    },
    {
        "path": "provenance/glam/current.json",
        "track": "provenance",
        "dataset": "glam-trove",
        "url": "https://raw.githubusercontent.com/GLAM-Workbench/trove-ned-periodicals-data/aca35d8/ro-crate-metadata.json",
        "pinned_revision": "aca35d8",
        "license": "CC-BY-4.0",
        "expected_sha256": "2a02135169d26f5097db2da86d75b805cb2d211b376c3fae892cb04c339bae29",
        "extract": None,
    },
    {
        "path": "provenance/glam/archive.json",
        "track": "provenance",
        "dataset": "glam-trove",
        "url": "https://raw.githubusercontent.com/GLAM-Workbench/trove-ned-periodicals-data/21ffdab/ro-crate-metadata.json",
        "pinned_revision": "21ffdab",
        "license": "CC-BY-4.0",
        "expected_sha256": "251cffb8a9186ce992360ad88fa7c3dd6ba5108759446b9128e4f9a3cb1bde99",
        "extract": None,
    },
    {
        "path": "provenance/pycompss/matrix_provenance.json",
        "track": "provenance",
        "dataset": "pycompss-matrix",
        "url": "https://compss-doc.readthedocs.io/en/3.3/Sections/05_Tools/04_Workflow_Provenance.html",
        "pinned_revision": "pycompss-3.3-docs",
        "license": "Apache-2.0",
        "expected_sha256": "80933ca346f916ce74c299de9b7ec3db9f5649bcb7f6b581735a3b54e7bdae27",
        "extract": "pycompss_first_json_block",
    },
    {
        "path": "provenance/galaxy/ro-crate-metadata.json",
        "track": "provenance",
        "dataset": "galaxy-collection",
        "url": "https://raw.githubusercontent.com/ResearchObject/workflow-run-crate/3bd2018b6046cece07d0327fb02d35cf5fd30653/docs/examples/draft/galaxy-collection-wf-crate/ro-crate-metadata.json",
        "pinned_revision": "3bd2018b6046cece07d0327fb02d35cf5fd30653",
        "license": "Apache-2.0",
        "expected_sha256": None,
        "extract": None,
    },
    {
        "path": "provenance/snakemake/ro-crate-metadata.json",
        "track": "provenance",
        "dataset": "snakemake-img-convert",
        "url": "https://raw.githubusercontent.com/ResearchObject/workflow-run-crate/3bd2018b6046cece07d0327fb02d35cf5fd30653/docs/examples/snakemake/crcc-img-convert/fair-crcc-img-convert-run/ro-crate-metadata.json",
        "pinned_revision": "3bd2018b6046cece07d0327fb02d35cf5fd30653",
        "license": "Apache-2.0",
        "expected_sha256": None,
        "extract": None,
    },
    {
        "path": "provenance/nextflow/ro-crate-metadata.json",
        "track": "provenance",
        "dataset": "nextflow-multistep",
        "url": "https://raw.githubusercontent.com/ResearchObject/workflow-run-crate/3bd2018b6046cece07d0327fb02d35cf5fd30653/docs/examples/draft/nf-prov-test-run-1/ro-crate-metadata.json",
        "pinned_revision": "3bd2018b6046cece07d0327fb02d35cf5fd30653",
        "license": "Apache-2.0",
        "expected_sha256": None,
        "extract": None,
    },
    {
        "path": "dirty_rdf/csiro/header.ttl",
        "track": "dirty_rdf",
        "dataset": "csiro-agiftcrsth",
        "url": "https://raw.githubusercontent.com/CSIRO-enviro-informatics/agiftcrsth-linkset/5d5e68f356ae4a0b38a3640b560fbc0bc51ac48d/header.ttl",
        "pinned_revision": "5d5e68f356ae4a0b38a3640b560fbc0bc51ac48d",
        "license": "CC-BY-4.0",
        "expected_sha256": "df38643a0b91a7a166210391718bf1d1240904aea4cd8eda29f526351d30792f",
        "extract": None,
    },
    {
        "path": "dirty_rdf/csiro/example-data-unreified.ttl",
        "track": "dirty_rdf",
        "dataset": "csiro-agiftcrsth",
        "url": "https://raw.githubusercontent.com/CSIRO-enviro-informatics/agiftcrsth-linkset/5d5e68f356ae4a0b38a3640b560fbc0bc51ac48d/example-data-unreified.ttl",
        "pinned_revision": "5d5e68f356ae4a0b38a3640b560fbc0bc51ac48d",
        "license": "CC-BY-4.0",
        "expected_sha256": "f70336cbfe4909057f4056e6860b9a68231f903f38613c28ce170fe0f6c32a40",
        "extract": None,
    },
    {
        "path": "dirty_rdf/csiro/example-data.ttl",
        "track": "dirty_rdf",
        "dataset": "csiro-agiftcrsth",
        "url": "https://raw.githubusercontent.com/CSIRO-enviro-informatics/agiftcrsth-linkset/5d5e68f356ae4a0b38a3640b560fbc0bc51ac48d/example-data.ttl",
        "pinned_revision": "5d5e68f356ae4a0b38a3640b560fbc0bc51ac48d",
        "license": "CC-BY-4.0",
        "expected_sha256": "9db94cb03622df25c470a7d513b8cbdedfb1d443b8d1cc939907bf41f8e8b0d7",
        "extract": None,
    },
    {
        "path": "dirty_rdf/csiro/data.ttl",
        "track": "dirty_rdf",
        "dataset": "csiro-agiftcrsth",
        "url": "https://raw.githubusercontent.com/CSIRO-enviro-informatics/agiftcrsth-linkset/5d5e68f356ae4a0b38a3640b560fbc0bc51ac48d/data.ttl",
        "pinned_revision": "5d5e68f356ae4a0b38a3640b560fbc0bc51ac48d",
        "license": "CC-BY-4.0",
        "expected_sha256": "c9132f228d315fb95b413a1df54808cf82475f11ae49c2ab1cd02067304dcc3c",
        "extract": None,
    },
]

LOCAL_FIXTURES: List[Dict[str, str]] = [
    {
        "path": "handoff/cpython_132888_timeline.json",
        "track": "handoff",
        "dataset": "cpython-132888",
        "url": "https://github.com/python/cpython/issues/132888",
        "pinned_revision": "issue-132888/pr-144248/pr-161633",
        "license": "MIT",
    },
    {
        "path": "handoff/multi_agent_memory_ops.json",
        "track": "handoff",
        "dataset": "multi-agent-memory-ops",
        "url": "https://github.com/iGeNius9527/axiomem",
        "pinned_revision": "axiomem-v0.1.0",
        "license": "MIT",
    },
]


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def fetch_url(url: str) -> bytes:
    req = urllib.request.Request(url, headers={"User-Agent": "Axiomem-Bench-Sync/0.1"})
    with urllib.request.urlopen(req, timeout=30) as resp:
        return resp.read()


def extract_pycompss_json(raw_html: bytes) -> bytes:
    text = raw_html.decode("utf-8")
    blocks = re.findall(r'class="highlight-json notranslate".*?<pre>(.*?)</pre>', text, re.S)
    if len(blocks) != 2:
        raise ValueError(f"Expected 2 highlight-json blocks in PyCOMPSs docs, found {len(blocks)}")
    payload = html.unescape(re.sub(r"<[^>]+>", "", blocks[0])).strip()
    # Validate JSON syntax without altering bytes so the pinned upstream digest matches.
    json.loads(payload)
    return payload.encode("utf-8")


def verify_manifest() -> int:
    if not MANIFEST_PATH.is_file():
        print(f"ERROR: manifest not found at {MANIFEST_PATH}", file=sys.stderr)
        return 1
    manifest = json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))
    files = manifest.get("files", [])
    failures = 0
    for entry in files:
        target = DATASETS_DIR / entry["path"]
        if not target.is_file():
            print(f"MISSING  {entry['path']}")
            failures += 1
            continue
        actual_bytes = target.read_bytes()
        actual_sha = sha256_bytes(actual_bytes)
        if actual_sha != entry["sha256"] or len(actual_bytes) != entry["bytes"]:
            print(f"MISMATCH {entry['path']}: got {actual_sha[:16]}... ({len(actual_bytes)} B)")
            failures += 1
        else:
            print(f"OK       {entry['path']} ({len(actual_bytes):7d} B, {entry['license']})")
    print(f"\nVerified {len(files) - failures}/{len(files)} dataset files.")
    return 0 if failures == 0 else 1


def fetch_and_manifest() -> int:
    entries: List[Dict[str, object]] = []
    for spec in UPSTREAM_FILES:
        rel_path = str(spec["path"])
        dest = DATASETS_DIR / rel_path
        dest.parent.mkdir(parents=True, exist_ok=True)
        url = str(spec["url"])
        raw = fetch_url(url)
        data = extract_pycompss_json(raw) if spec["extract"] == "pycompss_first_json_block" else raw
        actual_sha = sha256_bytes(data)
        expected = spec["expected_sha256"]
        if expected:
            if len(expected) == 64 and actual_sha != expected:
                raise RuntimeError(
                    f"SHA-256 mismatch for {rel_path}: expected {expected}, got {actual_sha}"
                )
            if len(expected) < 64 and not actual_sha.startswith(expected):
                raise RuntimeError(
                    f"SHA-256 prefix mismatch for {rel_path}: expected {expected}*, got {actual_sha}"
                )
        dest.write_bytes(data)
        print(f"FETCHED  {rel_path} ({len(data):7d} B, sha256={actual_sha[:16]}...)")
        entries.append(
            {
                "path": rel_path,
                "track": spec["track"],
                "dataset": spec["dataset"],
                "bytes": len(data),
                "sha256": actual_sha,
                "source_url": url,
                "pinned_revision": spec["pinned_revision"],
                "license": spec["license"],
            }
        )

    for local in LOCAL_FIXTURES:
        rel_path = local["path"]
        target = DATASETS_DIR / rel_path
        if not target.is_file():
            raise RuntimeError(f"Missing local fixture {target}")
        data = target.read_bytes()
        actual_sha = sha256_bytes(data)
        print(f"PINNED   {rel_path} ({len(data):7d} B, sha256={actual_sha[:16]}...)")
        entries.append(
            {
                "path": rel_path,
                "track": local["track"],
                "dataset": local["dataset"],
                "bytes": len(data),
                "sha256": actual_sha,
                "source_url": local["url"],
                "pinned_revision": local["pinned_revision"],
                "license": local["license"],
            }
        )

    manifest = {
        "schema_version": 1,
        "suite": "axiomem-bench-v1",
        "files": entries,
    }
    MANIFEST_PATH.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print(f"\nWrote {MANIFEST_PATH} with {len(entries)} entries.")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify or fetch pinned Axiomem benchmark datasets.")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--verify", action="store_true", help="Verify local files offline against MANIFEST.json")
    group.add_argument("--fetch", action="store_true", help="Download upstream files and rebuild MANIFEST.json")
    args = parser.parse_args()
    if args.fetch:
        return fetch_and_manifest()
    return verify_manifest()


if __name__ == "__main__":
    raise SystemExit(main())
