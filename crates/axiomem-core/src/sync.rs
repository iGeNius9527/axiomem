//! Stateless catch-up. Clients retain their own cursors. No acknowledgement
//! ever consumes an update for a different person or agent.

use serde_json::{json, Value};
use std::collections::BTreeSet;

use crate::audit::tasks_of;
use crate::store::VerifiedLog;
use crate::{require, AxiomemError, TeamStore};

impl VerifiedLog {
    fn cursor(&self, seq: usize) -> String {
        format!("{seq}:{}", self.hashes[seq])
    }

    pub(crate) fn resolve_cursor(&self, cursor: &str) -> Result<usize, AxiomemError> {
        let seq = cursor
            .split_once(':')
            .and_then(|(n, _)| n.parse::<usize>().ok())
            .filter(|&seq| seq < self.hashes.len() && self.cursor(seq) == cursor);
        seq.ok_or_else(|| {
            AxiomemError::Rejected(
                "invalid sync cursor or divergent history; check the store and the saved prefix before starting a new snapshot".into(),
            )
        })
    }
}

impl TeamStore {
    /// With no cursor, returns the current team snapshot and a bookmark.
    /// With a cursor, returns the next contiguous page of events and all net
    /// decision changes at its end, including indirect effects on other tasks.
    pub fn sync(&self, cursor: Option<&str>, limit: usize) -> Result<Value, AxiomemError> {
        require(
            (1..=100).contains(&limit),
            "sync limit must be between 1 and 100",
        )?;
        let log = self.verified_log()?;
        let head = log.events.len();
        let start = cursor.map(|token| log.resolve_cursor(token)).transpose()?;
        let from = start.unwrap_or(head);
        let end = from.saturating_add(limit).min(head);
        let mut events = Vec::new();
        let mut changes = Vec::new();
        let mut attention = Vec::new();
        if start.is_none() || from != end {
            let mut touched = BTreeSet::new();
            for event in &log.events[from..end] {
                let tasks = tasks_of(event);
                touched.extend(tasks.iter().copied());
                events.push(json!({"seq":event.seq, "id":event.id,"author":event.actor,
                    "operation":event.op,"tasks":tasks}));
            }
            let before = if start.is_some() {
                Some(log.project(self.config(), from, from)?)
            } else {
                None
            };
            let current = log.project(self.config(), end, end)?;
            for task in current.tasks.keys() {
                let then = before
                    .as_ref()
                    .filter(|world| world.tasks.contains_key(task))
                    .map(|world| world.sync_state(self.actor(), task))
                    .transpose()?;
                let now = current.sync_state(self.actor(), task)?;
                let direct = touched.contains(task.as_str());
                if direct || then.as_ref() != Some(&now) {
                    if !matches!(now["next_action"].as_str(), Some("observe" | "wait")) {
                        attention.push(task.clone());
                    }
                    changes.push(json!({
                        "task":task,"before":then,"now":now,
                        "impact":if start.is_none() {"snapshot"} else if direct {"direct"} else {"derived"}
                    }));
                }
            }
        }
        Ok(json!({
            "actor":self.actor(), "head":head, "at":end, "known":end,
            "data":{
                "from":start, "cursor":log.cursor(end), "has_more":end<head,
                "write_expected":(end==head && !self.is_read_only()?).then_some(head),
                "events":events, "changes":changes, "attention":attention
            }
        }))
    }
}
