use axiomem_ontology::OntologyError;
use thiserror::Error;

/// Unified error type for Axiomem storage, validation, and reasoning operations.
#[derive(Debug, Error)]
pub enum AxiomemError {
    #[error("rejected: {0}")]
    Rejected(String),
    #[error("ontology error: {0}")]
    Ontology(#[from] OntologyError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Ensures a precondition holds, otherwise returns [`AxiomemError::Rejected`].
pub fn require(ok: bool, reason: impl Into<String>) -> Result<(), AxiomemError> {
    if ok {
        Ok(())
    } else {
        Err(AxiomemError::Rejected(reason.into()))
    }
}
