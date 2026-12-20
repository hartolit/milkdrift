use std::collections::BTreeMap;

use milkdrift_authority::BoundaryTimeMillis;
use milkdrift_blueprint::{NodeId, TaskInputBinding, TaskInputValue};
use milkdrift_capability::{
    BoundedJson, CapabilityCategory, IdempotencyBehavior, IdempotencyKey, InputReference,
    InvocationId, InvocationRequest, InvocationValueReference, ResolvedCapabilitySnapshot,
};
use milkdrift_model::{
    ContentPart, Message, MessageRole, ModelTaskRequest, ModelTaskRequestDocument,
    SessionSelection, StructuredOutput,
};
use milkdrift_persistence::{AttemptId, LeaseId, NodeExecutionId, TimestampMillis};
use milkdrift_workspace::{RunId, WorkspaceBudget};

use super::inputs::resolve_inputs;
use super::{FrozenTaskStart, TaskRecord, TaskRuntime, TaskState, WorkflowRecord};
use crate::{CapabilityResolutionContext, ExecutionDispatch, RuntimeError};

impl WorkflowRecord {
    pub(super) fn concurrency(&self) -> u32 {
        self.limits.concurrent_tasks.min(
            self.allowance
                .concurrency
                .unwrap_or(self.limits.concurrent_tasks),
        )
    }
}

impl TaskRuntime {
    /// Selects a bounded fair page, freezes ready work and returns exactly the committed starts.
    ///
    /// # Errors
    /// Refuses invalid page bounds and returns authority, clock, synchronization or store failures.
    pub fn tick(&self, maximum: u16) -> Result<Vec<ExecutionDispatch>, RuntimeError> {
        if maximum == 0 || maximum > 200 {
            return Err(invalid("task tick bound must be 1..=200"));
        }
        self.reconcile_failed_executions(maximum)?;
        let _guard = self
            .gate
            .lock()
            .map_err(|_| invalid("task scheduler lock unavailable"))?;
        if self.is_closed() {
            return Ok(Vec::new());
        }
        let mut cursor = self
            .cursor
            .lock()
            .map_err(|_| invalid("task scheduler cursor unavailable"))?;
        if !cursor.pending.is_empty() {
            let count = cursor.pending.len().min(usize::from(maximum));
            let mut dispatches = Vec::new();
            // A prior tick can fail after committing an earlier start, or after a commit whose
            // reply was lost. Keep the whole bounded delivery slice until every read succeeds.
            for dispatch in cursor.pending.iter().take(count) {
                let workflow = milkdrift_blueprint::WorkflowId::new(dispatch.run().as_str())
                    .map_err(invalid)?;
                let task =
                    milkdrift_blueprint::TaskId::new(dispatch.node().as_str()).map_err(invalid)?;
                if self
                    .task_rows(&workflow, None, super::TaskSelection::One(&task))?
                    .is_some_and(|workflow| {
                        workflow.tasks.get(&task).is_some_and(|task| {
                            task.state == TaskState::Running
                                && task.frozen.as_ref().is_some_and(|frozen| {
                                    frozen.dispatch == *dispatch
                                        && !frozen.entered
                                        && frozen.execution_duration.is_none()
                                })
                        })
                    })
                {
                    dispatches.push(dispatch.clone());
                }
            }
            cursor.pending.drain(..count);
            return Ok(dispatches);
        }
        let round = cursor.round;
        let page = self
            .store
            .workflow_headers(cursor.after.as_deref(), maximum)?;
        cursor.after = page.next.clone();
        if cursor.after.is_none() {
            // One scalar rotates each bounded task page on the next traversal, without retaining
            // an ever-growing cursor for every workflow. Wrapping only restarts that rotation.
            cursor.round = cursor.round.wrapping_add(1);
        }
        let mut remaining = 200_usize;
        let mut headers = page.items;
        if !headers.is_empty() {
            let offset = round % headers.len();
            headers.rotate_left(offset);
        }
        let mut headers = headers.into_iter();
        while let Some(snapshot) = headers.next() {
            // A scheduling hint from an unfamiliar document cannot establish that it is idle.
            if !snapshot.activity.schedule
                && snapshot.document_version == Some(u64::from(super::duration::SCHEMA_VERSION))
            {
                continue;
            }
            // A busy or unavailable capability must leave room to examine at
            // least one candidate per later workflow. Charge every open clock
            // even after filling the dispatch slots.
            let slots = usize::from(maximum)
                .checked_sub(cursor.pending.len())
                .ok_or_else(|| invalid("scheduler exceeded its dispatch bound"))?;
            let budget = remaining
                .checked_sub(headers.len())
                .ok_or_else(|| invalid("scheduler exceeded its candidate bound"))?;
            let (mut workflow, candidates) =
                self.scheduled_workflow(&snapshot.workflow, round, budget.min(slots))?;
            remaining = remaining
                .checked_sub(candidates.len())
                .ok_or_else(|| invalid("scheduler selection exceeded its bound"))?;
            self.observe_duration(&mut workflow, self.clock.now()?)?;
            if super::policy::request_limit_stop(&mut workflow)? {
                let expected = self.advance(&mut workflow)?;
                self.save(&workflow, Some(expected), None)?;
            }
            if workflow.held() {
                continue;
            }
            let mut active = workflow
                .tasks
                .values()
                .filter(|task| matches!(task.state, TaskState::Running | TaskState::Uncertain))
                .count();
            for task_id in candidates {
                if workflow.held()
                    || cursor.pending.len() >= usize::from(maximum)
                    || active >= usize::try_from(workflow.concurrency()).map_err(invalid)?
                {
                    break;
                }
                let task = workflow
                    .tasks
                    .get(&task_id)
                    .ok_or_else(|| invalid("queued task disappeared"))?
                    .clone();
                if self.active_task_count()? >= u64::from(self.maximum_active_tasks) {
                    break;
                }
                if let Some(frozen) = &task.frozen {
                    if !frozen.entered
                        && frozen.execution_duration.is_none()
                        && !task.stop_requested
                    {
                        let dispatch = frozen.dispatch.clone();
                        // Retain the selection, but do not hand a revoked grant to preparation.
                        // Entry independently observes revocations during preparation.
                        let now = self.clock.now()?;
                        let mut request = dispatch.entry_authorization().request().clone();
                        request.evaluated_at = BoundaryTimeMillis::new(now.get());
                        let decision = self.authority.evaluate(&request)?;
                        let selected = workflow
                            .tasks
                            .get_mut(&task_id)
                            .ok_or_else(|| invalid("retained start disappeared"))?;
                        if !decision.is_allowed() || decision.request() != &request {
                            selected.state = TaskState::Failed;
                            selected.reason =
                                Some("Authority refused redispatch before preparation".into());
                            selected.ended_at = Some(now);
                            let expected = self.advance(&mut workflow)?;
                            // No preparation worker will receive this dispatch.
                            // Claim it before saving so even a lost commit reply
                            // goes through the normal bounded release retry.
                            // Reconciliation rechecks the row outside this tick.
                            let mut claim =
                                self.claim_execution(dispatch.request().invocation())?;
                            self.retain_failed_execution(dispatch, true, &mut claim)?;
                            self.save(&workflow, Some(expected), None)?;
                            continue;
                        }
                        selected.state = TaskState::Running;
                        let expected = self.advance(&mut workflow)?;
                        cursor.pending.push(dispatch);
                        self.save(&workflow, Some(expected), None)?;
                        active = active
                            .checked_add(1)
                            .ok_or_else(|| invalid("task concurrency overflow"))?;
                    }
                    continue;
                }
                let inputs = match resolve_inputs(&workflow.tasks, &workflow.inputs, &task) {
                    Ok(inputs) => inputs,
                    Err(reason) => {
                        if task.reason.as_ref() != Some(&reason) {
                            workflow
                                .tasks
                                .get_mut(&task_id)
                                .ok_or_else(|| invalid("task disappeared"))?
                                .reason = Some(reason);
                            let expected = self.advance(&mut workflow)?;
                            self.save(&workflow, Some(expected), None)?;
                        }
                        continue;
                    }
                };
                let now = self.clock.now()?;
                self.observe_duration(&mut workflow, now)?;
                if workflow.held() || super::duration::remaining(&workflow) == 0 {
                    break;
                }
                // A failed storage read must leave this candidate available.
                // Only a preparation decision can fail the task below.
                let budget = self.artifact_budget(&workflow)?;
                match self.prepare_dispatch(&workflow, &task, &inputs, now, budget) {
                    Ok(dispatch) => {
                        let selected = workflow
                            .tasks
                            .get_mut(&task_id)
                            .ok_or_else(|| invalid("task disappeared"))?;
                        selected.state = TaskState::Running;
                        selected.started_at = Some(now);
                        selected.reason = None;
                        selected.frozen = Some(FrozenTaskStart {
                            accepted_generation: workflow
                                .generation
                                .checked_add(1)
                                .ok_or_else(|| invalid("workflow generation exhausted"))?,
                            definition: task.definition,
                            inputs,
                            dispatch: dispatch.clone(),
                            entered: false,
                            execution_duration: None,
                            steps: None,
                            reports: Vec::new(),
                        });
                        let expected = self.advance(&mut workflow)?;
                        workflow.decision_generation = workflow.generation;
                        cursor.pending.push(dispatch);
                        self.save(&workflow, Some(expected), None)?;
                        active = active
                            .checked_add(1)
                            .ok_or_else(|| invalid("task concurrency overflow"))?;
                    }
                    Err(
                        error @ RuntimeError::Executor(
                            crate::ExecutorError::CapacityUnavailable(_)
                            | crate::ExecutorError::Unavailable(_),
                        ),
                    ) => {
                        let reason =
                            milkdrift_contracts::truncate_utf8(&error.to_string(), 4096).to_owned();
                        if task.reason.as_ref() != Some(&reason) {
                            workflow
                                .tasks
                                .get_mut(&task_id)
                                .ok_or_else(|| invalid("task disappeared"))?
                                .reason = Some(reason);
                            let expected = self.advance(&mut workflow)?;
                            self.save(&workflow, Some(expected), None)?;
                        }
                    }
                    Err(error) => {
                        let selected = workflow
                            .tasks
                            .get_mut(&task_id)
                            .ok_or_else(|| invalid("task disappeared"))?;
                        selected.state = TaskState::Failed;
                        selected.reason = Some(
                            milkdrift_contracts::truncate_utf8(&error.to_string(), 4096).to_owned(),
                        );
                        selected.ended_at = Some(now);
                        let expected = self.advance(&mut workflow)?;
                        self.save(&workflow, Some(expected), None)?;
                    }
                }
            }
        }
        Ok(std::mem::take(&mut cursor.pending))
    }

    fn artifact_budget(&self, workflow: &WorkflowRecord) -> Result<WorkspaceBudget, RuntimeError> {
        let mut budget = self
            .store
            .workflow_artifact_budget(&workflow.id, workflow.generation)?;
        // A converted start may predate the first publication. All open
        // attempts must agree regardless of which one publishes first.
        for start in workflow
            .tasks
            .values()
            .filter(|task| !task.state.is_settled())
            .filter_map(|task| task.frozen.as_ref())
        {
            let frozen = start.dispatch.task_artifact_budget().ok_or_else(|| {
                RuntimeError::InvalidHistory("missing task artifact budget".into())
            })?;
            if budget.get_or_insert_with(|| frozen.clone()) != frozen {
                return Err(RuntimeError::InvalidHistory(
                    "open starts disagree on the artifact workspace budget".into(),
                ));
            }
        }
        if let Some(budget) = budget {
            super::dispatch::check_budget(&budget)?;
            return Ok(budget);
        }
        // This is the existing workspace maximum, independent of how many
        // tasks the owner admits. The store reserves only unsettled outputs.
        WorkspaceBudget::new(262_144, super::TASK_OUTPUT_BYTES, 8_589_934_592).map_err(invalid)
    }

    fn prepare_dispatch(
        &self,
        workflow: &WorkflowRecord,
        task: &TaskRecord,
        inputs: &BTreeMap<String, TaskInputValue>,
        now: TimestampMillis,
        budget: WorkspaceBudget,
    ) -> Result<ExecutionDispatch, RuntimeError> {
        validate_resolved(task, inputs)?;
        let revision = super::admission::revision_identity(&serde_json::to_vec(&task.definition)?)?;
        let node = NodeId::new(task.id.as_str()).map_err(invalid)?;
        let execution = NodeExecutionId::new(format!("execution_{}", task.id)).map_err(invalid)?;
        let attempt = AttemptId::new(self.ids.next("attempt")?).map_err(invalid)?;
        let context = CapabilityResolutionContext::new(
            workflow.execution_authority.clone(),
            revision.clone(),
            node.clone(),
            execution.clone(),
            attempt.clone(),
        )
        .with_filesystem(filesystem(task)?);
        let resolved = self.executor.resolve_authorized(
            &task.definition.capability,
            &context,
            self.authority.as_ref(),
            now.get(),
        )?;
        let authorization = resolved
            .authorization()
            .ok_or_else(|| invalid("executor omitted exact selection authorization"))?
            .clone();
        let invocation = InvocationId::new(self.ids.next("invocation")?).map_err(invalid)?;
        let request = invocation_request(task, inputs, resolved.snapshot(), invocation, || {
            let (snapshot, schema) = super::model_actions::authoring_context(workflow, task)?;
            let message = Message::new(
                MessageRole::User,
                vec![ContentPart::Text { text: snapshot }],
                None,
            )
            .map_err(invalid)?;
            Ok((message, schema))
        })?;
        let lease = LeaseId::new(self.ids.next("lease")?).map_err(invalid)?;
        let expires_at = TimestampMillis::new(
            now.get()
                .checked_add(super::duration::remaining(workflow))
                .ok_or_else(|| invalid("task lease deadline overflow"))?,
        );
        let mut entry_request = authorization.request().clone();
        entry_request.evaluated_at = BoundaryTimeMillis::new(now.get());
        let entry = self.authority.evaluate(&entry_request)?;
        if !entry.is_allowed() || entry.request() != &entry_request {
            return Err(invalid("grant was revoked before task start"));
        }
        let dispatch = ExecutionDispatch::from_snapshot(
            RunId::new(workflow.id.as_str()).map_err(invalid)?,
            revision,
            node,
            execution,
            attempt,
            lease,
            expires_at,
            resolved.snapshot().clone(),
            workflow.execution_authority.clone(),
            authorization,
            entry,
            request,
        )?
        .for_task(budget, task.definition.paths.clone())
        .with_task_tools(
            task.definition.tools.clone(),
            workflow.limits.tool_calls_per_task,
        );
        if serde_json::to_vec(&dispatch)?.len() > super::capacity::MAX_DISPATCH_BYTES {
            return Err(invalid(
                "frozen external dispatch exceeds its reserved 64 KiB allowance",
            ));
        }
        Ok(dispatch)
    }
}

pub(super) fn validate_resolved(
    task: &TaskRecord,
    inputs: &BTreeMap<String, TaskInputValue>,
) -> Result<(), RuntimeError> {
    let mut resolved_definition = task.definition.clone();
    resolved_definition.inputs = inputs
        .iter()
        .map(|(name, value)| {
            (
                name.clone(),
                TaskInputBinding::Inline {
                    value: value.clone(),
                },
            )
        })
        .collect();
    resolved_definition
        .validate_supplied_inputs(&BTreeMap::new())
        .map_err(invalid)
}

pub(super) fn filesystem(
    task: &TaskRecord,
) -> Result<Vec<milkdrift_authority::FilesystemScope>, milkdrift_authority::AuthorityError> {
    task.definition
        .paths
        .iter()
        .map(|access| {
            milkdrift_authority::FilesystemScope::new(
                access.path.clone(),
                std::collections::BTreeSet::from([if access.write {
                    milkdrift_authority::AccessMode::Write
                } else {
                    milkdrift_authority::AccessMode::Read
                }]),
            )
        })
        .collect()
}

pub(super) fn invocation_request(
    task: &TaskRecord,
    inputs: &BTreeMap<String, TaskInputValue>,
    resolved: &ResolvedCapabilitySnapshot,
    invocation: InvocationId,
    authoring_context: impl FnOnce() -> Result<(Message, StructuredOutput), RuntimeError>,
) -> Result<InvocationRequest, RuntimeError> {
    let key = match resolved.operation_contract().idempotency() {
        IdempotencyBehavior::Unsupported => None,
        IdempotencyBehavior::CapabilityScoped | IdempotencyBehavior::ProviderProfileScoped => {
            Some(IdempotencyKey::new(format!("task_{}", task.id)).map_err(invalid)?)
        }
    };
    let mut invocation_inputs = Vec::new();
    if resolved.category() == &CapabilityCategory::Model {
        let mut content = task.definition.instructions.clone();
        for (name, value) in inputs {
            content.push_str(&format!("\n\nInput {name}:\n"));
            match value {
                TaskInputValue::Text { text } | TaskInputValue::TextFile { text, .. } => {
                    content.push_str(text)
                }
                TaskInputValue::Json { value } => content.push_str(&serde_json::to_string(value)?),
                TaskInputValue::Absent => content.push_str("[explicitly absent optional input]"),
                TaskInputValue::Artifact { reference } => {
                    content.push_str("[immutable named artifact supplied with this request]");
                    invocation_inputs.push(
                        InputReference::new(
                            name,
                            InvocationValueReference::Artifact {
                                reference: reference.clone(),
                            },
                        )
                        .map_err(invalid)?,
                    );
                }
            }
        }
        let message = Message::new(
            MessageRole::User,
            vec![ContentPart::Text { text: content }],
            None,
        )
        .map_err(invalid)?;
        let mut messages = vec![message];
        let structured_output = if task.definition.actions.is_some() {
            let (snapshot, schema) = authoring_context()?;
            messages.push(snapshot);
            Some(schema)
        } else {
            None
        };
        let model_task = ModelTaskRequest::new(
            messages,
            Vec::new(),
            structured_output,
            SessionSelection::Fresh,
            None,
            crate::TASK_MODEL_OUTPUT_UNITS,
            false,
            BTreeMap::new(),
        )
        .map_err(invalid)?;
        invocation_inputs.push(inline(
            milkdrift_model::MODEL_TASK_INPUT_NAME,
            serde_json::to_value(ModelTaskRequestDocument::new(model_task))?,
        )?);
    } else {
        invocation_inputs.push(inline(
            "instructions",
            serde_json::Value::String(task.definition.instructions.clone()),
        )?);
        for (name, value) in inputs {
            let input = match value {
                TaskInputValue::Text { text } | TaskInputValue::TextFile { text, .. } => {
                    inline(name, serde_json::Value::String(text.clone()))?
                }
                TaskInputValue::Json { value } => inline(name, value.clone())?,
                TaskInputValue::Absent => inline(name, serde_json::Value::Null)?,
                TaskInputValue::Artifact { reference } => InputReference::new(
                    name,
                    InvocationValueReference::Artifact {
                        reference: reference.clone(),
                    },
                )
                .map_err(invalid)?,
            };
            invocation_inputs.push(input);
        }
    }
    InvocationRequest::new(
        invocation,
        resolved.capability().clone(),
        resolved.operation().clone(),
        resolved.provider_profile().cloned(),
        key,
        invocation_inputs,
        BTreeMap::new(),
    )
    .map_err(invalid)
}

fn inline(name: &str, value: serde_json::Value) -> Result<InputReference, RuntimeError> {
    InputReference::new(
        name,
        InvocationValueReference::Inline {
            value: BoundedJson::new(value).map_err(invalid)?,
        },
    )
    .map_err(invalid)
}

fn invalid(error: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::Scheduling(error.to_string())
}
