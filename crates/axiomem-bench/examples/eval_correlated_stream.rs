//! Prints deterministic multi-arm evaluation JSON for `correlated_collab_stream.json`.
//!
//! Usage:
//!   cargo run --release -p axiomem-bench --example eval_correlated_stream -- benchmarks/datasets

use std::path::PathBuf;

use axiomem_bench::track_retrieval::evaluate_stream;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let datasets_dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../benchmarks/datasets")
        });
    let report = evaluate_stream(&datasets_dir)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
