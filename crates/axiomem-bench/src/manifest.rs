use std::fs;
use std::path::Path;

use axiomem_ontology::sha256_hex_bytes;
use serde::{Deserialize, Serialize};

use crate::BenchError;

/// Top-level manifest describing pinned benchmark datasets.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatasetManifest {
    pub schema_version: u32,
    pub suite: String,
    pub files: Vec<DatasetEntry>,
}

/// One pinned file entry in `benchmarks/datasets/MANIFEST.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatasetEntry {
    pub path: String,
    pub track: String,
    pub dataset: String,
    pub bytes: usize,
    pub sha256: String,
    pub source_url: String,
    pub pinned_revision: String,
    pub license: String,
}

/// Result of verifying all files listed in `MANIFEST.json`.
#[derive(Debug, Clone)]
pub struct ManifestVerification {
    pub suite: String,
    pub total_files: usize,
    pub verified_files: usize,
    pub mismatches: Vec<String>,
}

/// Loads `MANIFEST.json` and verifies byte lengths and SHA-256 checksums of every dataset file.
pub fn verify_manifest(datasets_dir: &Path) -> Result<ManifestVerification, BenchError> {
    let manifest_path = datasets_dir.join("MANIFEST.json");
    let raw = fs::read_to_string(&manifest_path)?;
    let manifest: DatasetManifest = serde_json::from_str(&raw)?;

    let mut verified_files = 0usize;
    let mut mismatches = Vec::new();
    for entry in &manifest.files {
        let target = datasets_dir.join(&entry.path);
        match fs::read(&target) {
            Ok(bytes) => {
                let actual_sha = sha256_hex_bytes(&bytes);
                if bytes.len() == entry.bytes && actual_sha == entry.sha256 {
                    verified_files += 1;
                } else {
                    mismatches.push(format!(
                        "{}: expected {} ({} B), got {} ({} B)",
                        entry.path,
                        &entry.sha256[..12],
                        entry.bytes,
                        &actual_sha[..12],
                        bytes.len()
                    ));
                }
            }
            Err(err) => {
                mismatches.push(format!("{}: read error ({err})", entry.path));
            }
        }
    }

    Ok(ManifestVerification {
        suite: manifest.suite,
        total_files: manifest.files.len(),
        verified_files,
        mismatches,
    })
}
