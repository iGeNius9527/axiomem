//! Shared lifecycle rules for active context and historical verification.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{AdoptionStatus, Event, World};

/// Whether an event still belongs in the working context. Even an active
/// event can be a draft, an objection or a failed test. Only
/// [World::is_usable_record] grants permission to consume a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventStatus {
    Active,
    Superseded,
    Closed,
    Stale,
    Withdrawn,
    Obsolete,
    Voided,
    Orphaned,
    NeedsReview,
    StaleBasis,
}

impl EventStatus {
    pub fn is_active(self) -> bool {
        self == Self::Active
    }
}

impl World {
    /// Resolve an assertion to the exact record it describes. Copies inherit
    /// their original primary's record, even across multiple citation hops.
    pub fn record_of<'a>(&'a self, e: &'a Event) -> Option<&'a str> {
        match e.op.as_str() {
            "checkpoint" | "submit" => Some(&e.id),
            "review" | "attest" => e.data.get("artifact")?.as_str(),
            "cite" => self
                .evidence
                .primary
                .get(self.evidence.original_id(&e.id))?
                .data
                .get("artifact")?
                .as_str(),
            _ => None,
        }
    }

    /// Compute disposition in this projection, never from the live head
    /// when looking back at an earlier horizon.
    pub fn event_status(&self, e: &Event) -> EventStatus {
        use EventStatus::*;
        let task = e.data.get("task").and_then(Value::as_str).unwrap_or("");
        match e.op.as_str() {
            "plan" | "retire" => Active,
            "assign" | "takeover" | "accept" => {
                if self.owner.get(task).is_some_and(|(_, id)| id == &e.id) {
                    Active
                } else {
                    Superseded
                }
            }
            "offer" => {
                if self.offers.get(task).is_some_and(|offer| offer.id == e.id) {
                    Active
                } else {
                    Closed
                }
            }
            "review" if self.removed.contains_key(&e.id) => Withdrawn,
            "review" if self.evidence.obsolete_vote(e) => Obsolete,
            "attest" if self.evidence.voided.contains_key(&e.id) => Voided,
            "cite"
                if self
                    .evidence
                    .voided
                    .contains_key(self.evidence.original_id(&e.id)) =>
            {
                Orphaned
            }
            "checkpoint" | "submit" | "review" | "attest" | "cite" => match self.record_of(e) {
                Some(id) if self.is_fresh_record(task, id) => Active,
                Some(id) if self.focus.get(task).is_some_and(|focus| focus == id) => Stale,
                _ => Superseded,
            },
            // Correction events remain in the log forever. Their narrative
            // belongs in working context only for the current fresh version.
            "withdraw" | "revoke" => {
                let (key, entries) = if e.op == "withdraw" {
                    ("review", &self.reviews)
                } else {
                    ("evidence", &self.evidence.primary)
                };
                if e.data
                    .get(key)
                    .and_then(Value::as_str)
                    .and_then(|id| entries.get(id))
                    .and_then(|item| self.record_of(item))
                    .is_some_and(|id| self.is_fresh_record(task, id))
                {
                    Active
                } else {
                    Closed
                }
            }
            "reopen" if self.active_reopen(task).is_some_and(|last| last.id == e.id) => Active,
            "adopt" => {
                match self
                    .adoptions
                    .values()
                    .find(|link| link.event_id == e.id)
                    .map(|link| self.adoption_status(link))
                {
                    Some(AdoptionStatus::Active) => Active,
                    Some(AdoptionStatus::NeedsReview) => NeedsReview,
                    Some(AdoptionStatus::StaleBasis) => StaleBasis,
                    _ => Superseded,
                }
            }
            _ => Closed,
        }
    }
}
