//! A reviewer chooses a number from its own frozen menu. An edit to the
//! library or the queue cannot redirect that number to another activation.
use super::{AssessmentRequest, digest, invalid};
use crate::{ModelResponseSource, RuntimeError};
use milkdrift_blueprint::{TaskChange, TaskInputBinding, TaskInputValue};
use milkdrift_persistence::method::{MAX_REVIEW_METHODS, MethodCatalog, MethodStore, MethodUse};
use serde::{Deserialize, Serialize};

pub(super) const INPUT: &str = "method_choices";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Offers {
    revision: u64,
    choices: Vec<Choice>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    choice: usize,
    id: String,
    version: u64,
    purpose: String,
}

pub(super) fn numbers(binding: &TaskInputBinding) -> Result<Vec<usize>, RuntimeError> {
    let TaskInputBinding::Inline {
        value: TaskInputValue::Text { text },
    } = binding
    else {
        return Err(invalid("missing review method choices"));
    };
    let offers: Offers = serde_json::from_str(text)?;
    Ok(offers
        .choices
        .into_iter()
        .map(|offer| offer.choice)
        .collect())
}

impl AssessmentRequest {
    /// Include only uses offered by this workflow's owner to this objective reviewer.
    /// No bindings or template content are shared with the reviewer.
    ///
    /// # Errors
    /// Refuses a menu or combined review input outside the context budget.
    pub fn offer_methods(&mut self, store: &dyn MethodStore) -> Result<(), RuntimeError> {
        let Some((version, reviewer)) = &self.objective else {
            return Ok(());
        };
        let catalog = store.method_catalog()?;
        let mut choices = Vec::new();
        for entry in catalog.queued.values().filter(|entry| {
            entry.workflow == self.id
                && entry.direction == *version
                && !entry.automatic
                && entry.reviewer.as_ref() == Some(reviewer)
                && &entry.actor == self.authority.actor()
                && entry.grant_digest == self.authority.grant_digest().as_str()
        }) {
            if choices.len() == MAX_REVIEW_METHODS {
                return Err(invalid(
                    "Offer at most eight queued methods to this reviewer. Withdraw or edit the other uses.",
                ));
            }
            choices.push(Choice {
                choice: choices.len().saturating_add(1),
                id: entry.id.clone(),
                version: entry.version,
                purpose: entry.purpose.clone(),
            });
        }
        if !choices.is_empty() {
            self.attach(Offers {
                revision: catalog.revision,
                choices,
            })?;
        }
        Ok(())
    }

    pub(super) fn attach(&mut self, offers: Offers) -> Result<(), RuntimeError> {
        let [TaskChange::Add { definition, .. }] = self.batch.changes.as_mut_slice() else {
            return Err(invalid("missing review task"));
        };
        let text = serde_json::to_string(&offers)?;
        if definition.inputs.len() >= 32 || text.len() > 8192 || self.choices.is_some() {
            return Err(invalid(
                "Reduce the evidence or method choices for this assessment.",
            ));
        }
        self.key = format!("assessment:{}", digest(&(&self.key, &text))?);
        definition.inputs.insert(
            INPUT.into(),
            TaskInputBinding::Inline {
                value: TaskInputValue::Text { text },
            },
        );
        self.choices = Some(offers);
        Ok(())
    }
}

impl ModelResponseSource {
    /// Resolve a one-based method choice against the review's frozen input.
    /// Control checks the consumer, effects and current template before admission.
    ///
    /// # Errors
    /// Refuses another source, missing choice or a changed library or queue.
    pub fn method_choice<'a>(
        &self,
        catalog: &'a MethodCatalog,
        choice: usize,
    ) -> Result<&'a MethodUse, RuntimeError> {
        let option = self.frozen_choice(catalog.revision, choice)?;
        let entry = catalog
            .queued
            .get(&option.id)
            .ok_or_else(|| invalid("This method is no longer queued."))?;
        self.check_entry(&option, entry)?;
        Ok(entry)
    }

    fn frozen_choice(&self, revision: u64, choice: usize) -> Result<Choice, RuntimeError> {
        let Some(TaskInputValue::Text { text }) = self
            .task
            .frozen
            .as_ref()
            .filter(|start| self.assessment && start.assessment)
            .and_then(|start| start.inputs.get(INPUT))
        else {
            return Err(invalid("This review was not offered any methods."));
        };
        let offers: Offers = serde_json::from_str(text)?;
        if offers.revision != revision {
            return Err(invalid(
                "The method library or queue changed. Review the current uses before continuing.",
            ));
        }
        offers
            .choices
            .into_iter()
            .find(|c| c.choice == choice)
            .ok_or_else(|| invalid("Choose a method from the current assessment."))
    }

    pub(super) fn verify_choice(
        &self,
        revision: u64,
        choice: usize,
        entry: &MethodUse,
    ) -> Result<(), RuntimeError> {
        self.check_entry(&self.frozen_choice(revision, choice)?, entry)
    }

    fn check_entry(&self, option: &Choice, entry: &MethodUse) -> Result<(), RuntimeError> {
        let grant = self.execution_authority()?;
        if entry.id == option.id
            && entry.version == option.version
            && entry.workflow == self.id
            && &entry.actor == grant.actor()
            && entry.grant_digest == grant.grant_digest().as_str()
            && entry.reviewer.as_deref().is_some_and(|id| {
                self.task
                    .definition
                    .capability
                    .exact_capability()
                    .is_some_and(|c| c.as_str() == id)
            })
            && !entry.automatic
        {
            Ok(())
        } else {
            Err(invalid(
                "The offered method selection changed. Review the current uses before continuing.",
            ))
        }
    }
}
