//! Axiomem core library: append-only SQLite store, ontological projection,
//! domain assurance, scoped cross-branch adoption, and causal trace engine.

pub mod activity;
pub mod assurance;
pub mod audit;
pub mod demo;
pub mod error;
mod json_input;
mod observations;
pub mod schema;
pub mod store;
mod sync;
mod team;
pub mod trace;
pub mod verify;
pub mod world;

pub use activity::EventStatus;
pub use audit::AuditOptions;
pub use error::{require, AxiomemError};
pub use json_input::parse_unique_json;
pub use observations::{FactKind, FactSchema};
pub use schema::{
    check_id, check_text, classify_operation, validate_roster, CommandReceipt, Event,
    MemoryCategory, PolicyKind, ProjectConfig, Role, SlotConfig, TaskPolicy, TaskSpec,
};
pub use store::{create_configured_store, create_store, InitConfig, IntegrityReport, TeamStore};
pub use trace::{TraceFormat, TraceReport};
pub use verify::{VerificationReport, VerifyOptions};
pub use world::{AdoptionLink, AdoptionStatus, World};
