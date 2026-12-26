//! A model turn and its tools share the parent's one prepaid allowance.
//! The workflow gate orders each new call against a pause or redirect without covering external I/O.
use super::{TaskRuntime, TaskState};
use crate::{ExecutionDispatch, RuntimeError};
use milkdrift_authority::{AuthorityOperation, AuthorityRequest, BoundaryTimeMillis, DecisionId};
use milkdrift_blueprint::{TaskId, TaskTool, WorkflowId};
use milkdrift_capability::{
    AdmissionBound, CapabilityCategory, CapabilityId, InvocationAdmissionEnvelope as Envelope,
    ResolvedCapabilitySnapshot,
};
use serde::{Deserialize, Serialize};

// At most seventeen turns and sixteen calls, with bounded digests instead of prompts.
pub(super) const MAX_STEP_BYTES: u64 = 65_536;

/// The host supplies the exact local boundary it is about to cross.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum StepKind {
    /// One external provider turn.
    Provider,
    /// One admitted file read under the frozen claims.
    ReadFile,
    /// One admitted file replacement under the frozen claims.
    WriteFile,
    /// One process capability from the task's ordered tool list.
    Process {
        /// Index in the frozen tool list.
        index: u32,
    },
}

/// Proposed entry supplied only by the local executor, never parsed from model content.
pub struct StepRequest<'a> {
    /// One-based position in this invocation. An accepted position cannot be used again.
    pub sequence: u32,
    /// Which part of the task's frozen allowance applies.
    pub kind: StepKind,
    /// Exact selected generation, or the parent generation for a file operation.
    pub selection: &'a ResolvedCapabilitySnapshot,
    /// BLAKE3 of the selected request bytes or canonical tool arguments.
    pub input_digest: [u8; 32],
    /// Enforceable maximum for this one step, already reserved by the parent.
    pub charge: &'a Envelope,
    /// Selected capability resources under the original execution basis.
    pub authority: &'a AuthorityRequest,
}

/// One irrevocable entry decision. Its position and parent invocation identify the step.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepEntry {
    /// Admitted operation.
    pub kind: StepKind,
    /// Selected capability identity.
    pub capability: CapabilityId,
    /// Actual selected descriptor revision.
    pub revision: u64,
    /// Digest covering the complete selected descriptor and operation.
    pub selection_digest: String,
    /// Hash of exactly the input observed by the host.
    pub input_digest: [u8; 32],
    /// Maximum drawn from this parent's reservation, never charged a second time.
    pub charge: Envelope,
}

/// Bounded history within an entered model task, including any interrupted last call.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepAccount {
    reservation: Envelope,
    /// Entry intents in call order. Each file entry consumes one tool call.
    pub entries: Vec<StepEntry>,
}

impl StepAccount {
    /// At most six reports per turn plus a receipt per tool must fit the task's report slots.
    pub const MAX_TOOL_CALLS: u32 = 16;

    pub(super) fn new(reservation: &Envelope) -> Self {
        Self {
            reservation: reservation.clone(),
            entries: Vec::new(),
        }
    }

    pub(super) fn bytes(&self) -> Result<u64, RuntimeError> {
        u64::try_from(serde_json::to_vec(self)?.len()).map_err(invalid)
    }

    pub(super) fn check(&self, dispatch: &ExecutionDispatch) -> Result<(), RuntimeError> {
        if self.entries.len() > (Self::MAX_TOOL_CALLS as usize * 2 + 1)
            || self.bytes()? > MAX_STEP_BYTES
        {
            return Err(invalid("model step record exceeds its reservation"));
        }
        let mut turns = 0u64;
        let mut processes = 0u64;
        let mut tools = 0u64;
        let mut prior_turn = false;
        for entry in &self.entries {
            if entry.charge.nested_invocations().is_some()
                || entry.revision == 0
                || entry.selection_digest.is_empty()
            {
                return Err(invalid("invalid step selection or recursive claim"));
            }
            if !matches!(entry.kind, StepKind::Process { .. })
                && (entry.capability != *dispatch.resolution().capability()
                    || entry.selection_digest != dispatch.resolution().digest()
                    || entry.revision != dispatch.resolution().descriptor_revision())
            {
                return Err(invalid("step does not belong to this model selection"));
            }
            match entry.kind {
                StepKind::Provider => {
                    if prior_turn || entry.charge.unit() != self.reservation.unit() {
                        return Err(invalid("unexpected model turn or unit"));
                    }
                    turns += 1;
                    prior_turn = true;
                }
                tool => {
                    if turns == 0 {
                        return Err(invalid("tool entry before a provider turn"));
                    }
                    tools += 1;
                    prior_turn = false;
                    match tool {
                        StepKind::ReadFile
                            if dispatch.task_tools().contains(&TaskTool::ReadFile)
                                && entry.charge == Envelope::not_applicable() => {}
                        StepKind::WriteFile
                            if dispatch.task_tools().contains(&TaskTool::WriteFile)
                                && entry.charge == Envelope::not_applicable() => {}
                        StepKind::Process { index } => {
                            let Some(TaskTool::Process { capability }) = dispatch
                                .task_tools()
                                .get(usize::try_from(index).map_err(invalid)?)
                            else {
                                return Err(invalid("process is outside the task's frozen tools"));
                            };
                            if capability
                                .exact_capability()
                                .is_some_and(|id| id != &entry.capability)
                            {
                                return Err(invalid("different process selected for frozen tool"));
                            }
                            processes += 1;
                        }
                        _ => return Err(invalid("file tool is outside the task's frozen tools")),
                    }
                }
            }
        }
        let counts = self.reservation.nested_invocations().unwrap_or_default();
        if turns.saturating_sub(1) > counts.model()
            || processes > counts.process()
            || tools > u64::from(dispatch.maximum_tool_calls().min(Self::MAX_TOOL_CALLS))
        {
            return Err(invalid("model step allowance exhausted"));
        }
        for bound in [
            Envelope::input_units,
            Envelope::output_units,
            Envelope::artifact_bytes,
            Envelope::execution_duration_ms,
        ] {
            let maximum = units(bound(&self.reservation))?;
            let spent = self.entries.iter().try_fold(0u64, |sum, e| {
                sum.checked_add(units(bound(&e.charge))?)
                    .ok_or_else(|| invalid("step usage overflow"))
            })?;
            if spent > maximum {
                return Err(invalid("step exceeds parent allowance"));
            }
        }
        let mut cost = 0u64;
        for entry in &self.entries {
            match (
                entry.charge.monetary_cost(),
                self.reservation.monetary_cost(),
            ) {
                (AdmissionBound::NotApplicable, _) => {}
                (AdmissionBound::Bounded(amount), AdmissionBound::Bounded(maximum))
                    if amount.currency() == maximum.currency() =>
                {
                    cost = cost
                        .checked_add(amount.maximum_micros())
                        .filter(|sum| *sum <= maximum.maximum_micros())
                        .ok_or_else(|| invalid("step exceeds reserved cost"))?;
                }
                _ => return Err(invalid("unreserved step cost")),
            }
        }
        Ok(())
    }
}

fn units(bound: &AdmissionBound<u64>) -> Result<u64, RuntimeError> {
    match bound {
        AdmissionBound::NotApplicable => Ok(0),
        AdmissionBound::Bounded(n) => Ok(*n),
        AdmissionBound::Unknown => Err(invalid("step requires a bounded reservation")),
    }
}

impl TaskRuntime {
    pub(super) fn enter_step(
        &self,
        workflow: &WorkflowId,
        task: &TaskId,
        dispatch: &ExecutionDispatch,
        step: &StepRequest<'_>,
    ) -> Result<bool, RuntimeError> {
        let _guard = self
            .gate
            .lock()
            .map_err(|_| invalid("step owner unavailable"))?;
        let mut record = self.attempt_workflow(workflow, task)?;
        let now = self.clock.now()?;
        self.observe_duration(&mut record, now)?;
        if record.held()
            || self.is_closed()
            || super::duration::remaining(&record) == 0
            || !record.permits_descriptor(task, dispatch.resolution())
            || !record.permits_descriptor(task, step.selection)
        {
            return Ok(false);
        }
        let current = record
            .tasks
            .get_mut(task)
            .ok_or_else(|| invalid("step task disappeared"))?;
        if current.state != TaskState::Running || current.stop_requested || current.result.is_some()
        {
            return Ok(false);
        }
        let start = current
            .frozen
            .as_mut()
            .filter(|s| s.entered && &s.dispatch == dispatch)
            .ok_or_else(|| invalid("step does not own entered task"))?;
        let account = start
            .steps
            .as_mut()
            .ok_or_else(|| invalid("no step reservation"))?;
        if step.sequence == 0
            || usize::try_from(step.sequence).map_err(invalid)? != account.entries.len() + 1
        {
            return Err(invalid("step already entered or out of sequence"));
        }
        let selected = step.selection;
        let mut request = step.authority.clone();
        let parent = dispatch.entry_authorization().request();
        if request.provenance.attempt != parent.provenance.attempt
            || request.provenance.execution != parent.provenance.execution
            || request.provenance.node != parent.provenance.node
            || request.provenance.revision != parent.provenance.revision
            || request.provenance.descriptor_revision != Some(selected.descriptor_revision())
            || request.resources.capability.as_ref() != Some(selected.capability())
            || request.resources.capability_operation.as_ref() != Some(selected.operation())
            || request
                != dispatch.execution_authority().request(
                    request.decision.clone(),
                    AuthorityOperation::InvokeCapability,
                    request.resources.clone(),
                    request.budget,
                    request.evaluated_at,
                    request.provenance.clone(),
                )?
        {
            return Err(invalid("step authority differs from the frozen execution"));
        }
        if matches!(step.kind, StepKind::Process { .. })
            && selected.category() != &CapabilityCategory::Process
        {
            return Err(invalid("tool is not a process"));
        }
        request.evaluated_at = BoundaryTimeMillis::new(now.get());
        request.decision = DecisionId::new(format!(
            "step:{}",
            blake3::hash(
                format!("{}:{}", dispatch.request().invocation(), step.sequence).as_bytes()
            )
        ))
        .map_err(invalid)?;
        let decision = self.authority.evaluate(&request)?;
        if !decision.is_allowed() || decision.request() != &request {
            return Ok(false);
        }
        account.entries.push(StepEntry {
            kind: step.kind,
            capability: selected.capability().clone(),
            revision: selected.descriptor_revision(),
            selection_digest: selected.digest().to_owned(),
            input_digest: step.input_digest,
            charge: step.charge.clone(),
        });
        account.check(dispatch)?;
        let prior = self.advance(&mut record)?;
        if record.held() || record.tasks.get(task).is_none_or(|t| t.stop_requested) {
            return Ok(false);
        }
        if let Err(error) = self.save(&record, Some(prior), None) {
            // Only this live caller can still perform the step. Recovery never replays it.
            let observed = self.attempt_workflow(workflow, task)?;
            if observed.generation == prior {
                return Ok(false);
            }
            if observed != record {
                return Err(error);
            }
        }
        Ok(true)
    }
}

fn invalid(message: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::InvalidTransition(message.to_string())
}
