//! A bounded route back to recent direct decisions. The receipt store
//! retains the exact request even after its key leaves this window.
use super::{TaskWindow, WorkflowRecord, duration};
use crate::RuntimeError;
use milkdrift_persistence::MAX_RECENT_WORKFLOW_ACCEPTANCES;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Acceptance {
    actor: String,
    key: String,
    generation: u64,
}

impl WorkflowRecord {
    pub(super) fn remember(&mut self, actor: &str, key: &str) {
        self.schema_version = duration::SCHEMA_VERSION;
        if self.recent_acceptances.len() == MAX_RECENT_WORKFLOW_ACCEPTANCES {
            self.recent_acceptances.pop_front();
        }
        self.recent_acceptances.push_back(Acceptance {
            actor: actor.to_owned(),
            key: key.to_owned(),
            generation: self.generation,
        });
    }

    pub(super) fn check_recent(&self) -> Result<(), RuntimeError> {
        let mut prior = 0;
        if self.recent_acceptances.len() > MAX_RECENT_WORKFLOW_ACCEPTANCES
            || (self.schema_version == duration::SCHEMA_VERSION)
                == self.recent_acceptances.is_empty()
            || self.recent_acceptances.iter().any(|entry| {
                let last = std::mem::replace(&mut prior, entry.generation);
                entry.actor.is_empty()
                    || entry.key.is_empty()
                    || entry.generation <= last
                    || entry.generation > self.decision_generation
            })
        {
            return Err(RuntimeError::InvalidHistory(
                "invalid recent workflow acceptances".into(),
            ));
        }
        Ok(())
    }
}

impl TaskWindow {
    /// Return the authenticated actor's recent direct request keys and
    /// acceptance generations, newest first. Reserved controls keep their
    /// receipt without drawing on ordinary history space.
    pub fn recent_acceptances<'a>(
        &'a self,
        actor: &'a str,
    ) -> impl Iterator<Item = (&'a str, u64)> {
        self.recent
            .iter()
            .rev()
            .filter(move |entry| entry.actor == actor)
            .map(|entry| (entry.key.as_str(), entry.generation))
    }
}
