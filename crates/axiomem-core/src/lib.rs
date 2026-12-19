//! Axiomem core library: append-only SQLite store, ontological projection,
//! domain assurance, scoped cross-branch adoption, and causal trace engine.

pub mod assurance;
pub mod demo;
pub mod error;
pub mod schema;
pub mod store;
pub mod trace;
pub mod world;

pub use error::{require, AxiomemError};
pub use schema::{
    check_id, check_text, classify_operation, validate_roster, CommandReceipt, Event,
    MemoryCategory, PolicyKind, ProjectConfig, Role, SlotConfig, TaskPolicy, TaskSpec,
};
pub use store::{create_store, InitConfig, IntegrityReport, TeamStore};
pub use trace::{TraceFormat, TraceReport};
pub use world::{AdoptionLink, AdoptionStatus, World};
