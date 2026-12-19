# Third-Party Benchmark Dataset Notices

All vendored files under `benchmarks/datasets/` are pinned to exact upstream revisions and SHA-256 checksums in `benchmarks/datasets/MANIFEST.json`. Each dataset remains under its original upstream license (NOT superseded by Axiomem's MIT License):

1. **DCMI Metadata Terms (`ontology/dcmi/dublin_core_terms.ttl`)**
   - Source: https://www.dublincore.org/specifications/dublin-core/dcmi-terms/dublin_core_terms.ttl
   - Attribution: Dublin Core Metadata Initiative (DCMI)
   - License: Creative Commons Attribution 4.0 International (`CC-BY-4.0`)

2. **W3C PROV-O (`ontology/w3c_prov_o/prov-o.ttl`)**
   - Source: https://www.w3.org/ns/prov-o.ttl (`REC-prov-o-20130430`)
   - Attribution: World Wide Web Consortium (W3C)
   - License: W3C Software and Document Notice and License (`W3C-20150513`)

3. **CWLProv Revsort Sample (`provenance/cwl_revsort/primary.cwlprov.provn`)**
   - Source: https://github.com/ResearchObject/runcrate (`e0da7976dfc711376d84d6dcb78e48a98c306814`)
   - Attribution: ResearchObject / runcrate contributors
   - License: Apache License 2.0 (`Apache-2.0`)

4. **Workflow Run RO-Crate Examples (`provenance/cwl_revsort/ro-crate-metadata.json`, `provenance/galaxy/`, `provenance/snakemake/`, `provenance/nextflow/`)**
   - Source: https://github.com/ResearchObject/workflow-run-crate (`0.5` profile & commit `3bd2018b6046cece07d0327fb02d35cf5fd30653`)
   - Attribution: ResearchObject / Workflow Run RO-Crate community
   - License: Apache License 2.0 (`Apache-2.0`)

5. **GLAM Workbench Trove NED Periodicals Metadata (`provenance/glam/*.json`)**
   - Sources:
     - `triangle.json`: https://github.com/GLAM-Workbench/trove-ned-periodicals (`0610865`, SPDX `MIT` declared inline)
     - `current.json`, `archive.json`: https://github.com/GLAM-Workbench/trove-ned-periodicals-data (`aca35d8`, `21ffdab`, `CC-BY-4.0`)
   - Attribution: Tim Sherratt / GLAM Workbench

6. **PyCOMPSs 3.3 Workflow Provenance JSON-LD (`provenance/pycompss/matrix_provenance.json`)**
   - Source: Extracted JSON-LD metadata block from https://compss-doc.readthedocs.io/en/3.3/Sections/05_Tools/04_Workflow_Provenance.html
   - Attribution: Barcelona Supercomputing Center (BSC) / COMPSs (`bsc-wdc/compss`)
   - License: Apache License 2.0 (`Apache-2.0`)

7. **CSIRO AGIFT-CRSTH Linkset (`dirty_rdf/csiro/*.ttl`)**
   - Source: https://github.com/CSIRO-enviro-informatics/agiftcrsth-linkset (`5d5e68f356ae4a0b38a3640b560fbc0bc51ac48d`)
   - Attribution: CSIRO Environmental Informatics (Commonwealth of Australia)
   - License: Creative Commons Attribution 4.0 International (`CC-BY-4.0`)

8. **CPython `#132888` Timeline Fixture (`handoff/cpython_132888_timeline.json`)**
   - Source metadata: https://github.com/python/cpython/issues/132888, PR `#144248`, PR `#161633` (metadata dates/titles only; governance events authored by Axiomem under `MIT`).
