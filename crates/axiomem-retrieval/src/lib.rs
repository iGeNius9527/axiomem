//! Zero-LLM deterministic hierarchical memory and adaptive two-stage retrieval
//! adapted from `xMemory` (arXiv:2602.02007v4).
//!
//! # Architectural Mapping
//!
//! - **Decoupling before aggregation**: Every incoming event or fact stream is
//!   split into contiguous topical [`Segment`]s and typed [`MemoryComponent`]s
//!   retaining source pointers (`segment_id` and `#seq` Maker's Marks) before
//!   clustering into [`MemoryGroup`]s.
//! - **Fano-bounded hierarchy (Eq. 1–3)**: Active groups stay bounded by
//!   `max_group_size` (default `12`) via local similarity-graph splitting and
//!   farthest-pair bisection fallback, while singleton groups merge when Eq. (1)
//!   improves or neighbor similarity exceeds `merge_threshold`.
//! - **Non-destructive supersession**: Superseded artifacts, voided/revoked/retired
//!   evidence, and obsolete reviews are detached (`active = false`) while retained
//!   for auditability, ensuring active retrieval never leaks stale truth.
//! - **Two-stage adaptive retrieval (Eq. 4–5)**: Stage I selects complementary
//!   groups and active components using diversity-aware neighborhood coverage;
//!   Stage II expands linked segments and active raw entries only while marginal
//!   uncertainty reduction exceeds `min_uncertainty_reduction` within token budget.
//! - **Plugin traits**: [`Embedder`] and [`UncertaintyEstimator`] keep the crate
//!   zero-LLM by default ([`TfIdfCharWordEmbedder`], [`CoverageUncertaintyEstimator`])
//!   while allowing dense-vector or custom uncertainty adapters in ~15 lines.

pub mod embed;
pub mod hierarchy;
pub mod retrieve;
pub mod team_index;

pub use embed::{build_idf, tokenize, Embedder, SparseVec, TfIdfCharWordEmbedder};
pub use hierarchy::{
    ComponentKind, HierarchicalMemory, HierarchyStats, MemoryComponent, MemoryGroup, RawEntry,
    RetrievalConfig, Segment,
};
pub use retrieve::{
    estimate_tokens, CoverageUncertaintyEstimator, ExpandedEntry, ExpandedSegment, RetrievalResult,
    RetrievedComponent, RetrievedGroup, StopReason, UncertaintyEstimator,
};
pub use team_index::{search_store, FactStreamIndex, FactTriple, TeamMemoryIndex};
