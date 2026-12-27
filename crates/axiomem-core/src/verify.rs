//! Read-only verification. Historical content equality and present usability
//! answer different questions, and both can change independently of a cursor.

use axiomem_ontology::sha256_hex_bytes;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;

use crate::store::VerifiedLog;
use crate::{check_id, require, AxiomemError, IntegrityReport, ProjectConfig, World};

/// Additional checks for a human or trusted host, all scoped to a single log.
#[derive(Debug, Clone, Copy, Default)]
pub struct VerifyOptions<'a> {
    /// A cursor saved separately after a trusted read.
    pub anchor: Option<&'a str>,
    /// Revalidate each event against its own preceding world (expensive).
    pub replay: bool,
    /// Compare exact UTF-8 bytes with a checkpoint or submission, even if stale.
    pub record: Option<(&'a str, &'a [u8])>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VerificationReport {
    #[serde(flatten)]
    pub integrity: IntegrityReport,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchored_at: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replayed_events: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<Value>,
}

impl VerifiedLog {
    pub(crate) fn verify(
        &self,
        config: &ProjectConfig,
        options: VerifyOptions<'_>,
    ) -> Result<VerificationReport, AxiomemError> {
        let head = self.events.len();
        let anchored_at = options
            .anchor
            .map(|token| self.resolve_cursor(token))
            .transpose()?;
        if options.replay {
            let mut seen = BTreeSet::new();
            for (i, event) in self.events.iter().enumerate() {
                check_id(&event.id)?;
                require(seen.insert(&event.id), "duplicate event ID")?;
                let world = World::from_project(config, &self.events[..i], &[])?;
                world
                    .validate(&event.actor, &event.op, &event.data)
                    .map_err(|e| {
                        AxiomemError::Rejected(format!(
                            "replay rejected event #{} ({}): {e}",
                            event.seq, event.id
                        ))
                    })?;
            }
        }
        let record = if let Some((id, supplied)) = options.record {
            check_id(id)?;
            let world = self.project(config, head, head)?;
            let event = world
                .records
                .get(id)
                .ok_or_else(|| AxiomemError::Rejected(format!("unknown record '{id}'")))?;
            require(
                event.data["content"].as_str().map(str::as_bytes) == Some(supplied),
                format!("content mismatch for record '{id}'"),
            )?;
            let mut result = json!({
                "id": id, "seq": event.seq, "event_hash": self.hashes[event.seq],
                "task": event.data["task"], "author": event.actor, "matches": true,
                "sha256": sha256_hex_bytes(supplied), "status": world.event_status(event),
                "usable": world.is_usable_record(id)
            });
            if let Some(identity) = world.identity(&event.actor) {
                result["identity"] = identity;
            }
            Some(result)
        } else {
            None
        };

        Ok(VerificationReport {
            integrity: IntegrityReport {
                valid: true,
                project: config.title.clone(),
                format: config.format,
                ontology_id: config.rules().id().to_owned(),
                event_count: head,
                head_hash: self.head_hash().to_owned(),
                triggers_present: 4,
            },
            anchored_at,
            replayed_events: options.replay.then_some(head),
            record,
        })
    }
}
