//! A guarded transition reads every open start. Settled tasks can also be
//! selected as producers or correction targets, but their proofs already
//! live with the individual invocations. Older envelopes listed them too.
#![deny(clippy::arithmetic_side_effects)]

use super::{FrozenTaskStart, TASK_OUTPUT_BYTES, TaskRecord, WorkflowRecord};
use crate::RuntimeError;
use milkdrift_capability::{InvocationId, managed::MANAGED_BINDING_EXTENSION};
use milkdrift_persistence::WorkflowManagedExecution;
use std::collections::BTreeMap;

pub(super) enum ProofScope {
    Open,
    Historical,
}

#[derive(Default)]
pub(super) struct Proofs {
    pub(super) entered: Vec<InvocationId>,
    pub(super) managed: Vec<WorkflowManagedExecution>,
    pub(super) open_outputs: BTreeMap<InvocationId, u64>,
    pub(super) unentered_bytes: u64,
}

impl ProofScope {
    pub(super) fn project(self, record: &WorkflowRecord) -> Result<Proofs, RuntimeError> {
        let mut proofs = Proofs::default();
        for task in record.tasks.values() {
            let settled = task.state.is_settled();
            if settled && matches!(self, Self::Open) {
                continue;
            }
            if let Some(start) = &task.frozen {
                proofs.observe_managed(task, start);
                if start.entered {
                    let id = start.dispatch.request().invocation().clone();
                    if settled {
                        proofs.entered.push(id);
                    } else if proofs.open_outputs.insert(id, TASK_OUTPUT_BYTES).is_some() {
                        return Err(RuntimeError::InvalidHistory(
                            "multiple obligations share one output invocation".into(),
                        ));
                    }
                    continue;
                }
            }
            if !settled {
                proofs.unentered_bytes = proofs
                    .unentered_bytes
                    .checked_add(TASK_OUTPUT_BYTES)
                    .ok_or_else(|| {
                        RuntimeError::InvalidTransition("artifact reservation overflow".into())
                    })?;
            }
        }
        proofs.entered.extend(proofs.open_outputs.keys().cloned());
        if matches!(self, Self::Historical) {
            proofs.entered.sort();
        }
        Ok(proofs)
    }
}

impl FrozenTaskStart {
    pub(super) fn is_managed(&self) -> bool {
        self.dispatch
            .resolution()
            .descriptor_extensions()
            .keys()
            .any(|key| key.as_str() == MANAGED_BINDING_EXTENSION)
    }
}

impl Proofs {
    fn observe_managed(&mut self, task: &TaskRecord, start: &FrozenTaskStart) {
        if start.is_managed() {
            self.managed.push(WorkflowManagedExecution {
                task: task.id.clone(),
                invocation: start.dispatch.request().invocation().clone(),
                accepted_generation: start.accepted_generation,
                selection: start.dispatch.resolution().clone(),
                entered: start.entered,
                settled: task.state.is_settled(),
            });
        }
    }
}
