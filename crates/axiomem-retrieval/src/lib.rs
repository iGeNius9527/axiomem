//! Zero-LLM deterministic hierarchical memory and adaptive two-stage retrieval
//! adapted from `xMemory` (arXiv:2602.02007v4).
//!
//! # Architectural Mapping
//!
//! - **Decoupling before aggregation**: Every incoming event or fact stream is
//!   split into contiguous topical [`Segment`]s and typed [`MemoryComponent`]s
//!   retaining source pointers (`segment_id`, `detail_entry_ids`, and `#seq`
//!   Maker's Marks) before clustering into [`MemoryGroup`]s.
//! - **Fano-bounded hierarchy (Eq. 1–3)**: Active groups stay bounded by
//!   `max_group_size` (default `12`) via local similarity-graph splitting and
//!   farthest-pair bisection fallback, while singleton groups merge when Eq. (1)
//!   improves or neighbor similarity exceeds `merge_threshold`.
//! - **Non-destructive supersession**: Superseded artifacts, voided/revoked/retired
//!   evidence, and obsolete reviews are detached (`active = false`) while retained
//!   for auditability, ensuring active retrieval never leaks stale truth.
//! - **Two-stage adaptive retrieval (Eq. 4–5)**: Stage I selects complementary
//!   groups and active components with relevance-gated coverage and tail pruning;
//!   Stage II expands linked detail entries and active raw context via dual-channel
//!   lexical + anchored specificity uncertainty reduction within token budget.
//! - **Native sparse/dense/hybrid & plugin traits**: [`SparseVec`] (`EmbeddingVec`)
//!   stores sparse entries and contiguous `dense: Vec<f32>` floats. Built-in zero-LLM
//!   modes ([`EmbedderMode::{TfIdf, Dense, Hybrid}`]) pair with [`FnDenseEmbedder`],
//!   [`PrecomputedDenseEmbedder`], [`Embedder`], and [`UncertaintyEstimator`].

pub mod embed;
pub mod hierarchy;
pub mod retrieve;
pub mod team_index;

pub use embed::{
    build_idf, stem_token, tokenize, ConfiguredEmbedder, Embedder, EmbedderMode, EmbeddingVec,
    FnDenseEmbedder, HybridEmbedder, PrecomputedDenseEmbedder, SemanticHashDenseEmbedder,
    SparseVec, TfIdfCharWordEmbedder, DEFAULT_DENSE_DIMS, DEFAULT_HYBRID_DENSE_WEIGHT,
};
pub use hierarchy::{
    ComponentKind, HierarchicalMemory, HierarchyStats, MemoryComponent, MemoryGroup, RawEntry,
    RenderStyle, RetrievalConfig, Segment,
};
pub use retrieve::{
    estimate_tokens, CoverageUncertaintyEstimator, ExpandedEntry, ExpandedSegment, RetrievalResult,
    RetrievedComponent, RetrievedGroup, StopReason, UncertaintyEstimator,
};
pub use team_index::{
    search_store, search_store_with_mode, FactStreamIndex, FactTriple, TeamMemoryIndex,
};
