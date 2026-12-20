use std::collections::{BTreeMap, BTreeSet};

use milkdrift_authority::{AuthorityDecisionSnapshot, ExecutionAuthorityBasis};
use milkdrift_blueprint::{
    MAX_TASK_BATCH_ACTIONS, MAX_WORKFLOW_INPUTS, TaskBatch, TaskChange, TaskDefinition, TaskId,
    TaskInputBinding, TaskInputValue, WorkflowAccount, WorkflowCreate, WorkflowId,
    validate_task_set,
};
use milkdrift_persistence::{
    MAX_RETAINED_TASK_ROWS, WorkflowCommandAcceptance, WorkflowCommandReceipt,
    WorkflowCommitOutcome, WorkflowInputBinding,
};
use milkdrift_workspace::RunId;

use super::{TaskRecord, TaskRuntime, TaskState, WorkflowRecord, WorkflowState};
use crate::RuntimeError;

mod additions;
mod rebind;

pub(super) const MAX_PREVIOUS_DEFINITIONS: usize = 128;

pub(super) fn command_result(
    workflow: &WorkflowId,
    generation: u64,
    aliases: &BTreeMap<TaskId, TaskId>,
) -> serde_json::Value {
    serde_json::json!({"workflow_id":workflow,"generation":generation,"aliases":aliases})
}

impl TaskRuntime {
    /// Looks up the exact actor-scoped public request before resolving current authoring metadata.
    /// The control owner authorizes this read; an absent receipt grants no admission or execution.
    ///
    /// # Errors
    /// Refuses noncanonical envelopes, conflicting request reuse, or unavailable receipt storage.
    pub fn replay_exact(
        &self,
        actor: &str,
        key: &str,
        workflow: Option<&WorkflowId>,
        canonical_transport: &[u8],
    ) -> Result<Option<WorkflowCommandReceipt>, RuntimeError> {
        let identity = canonical_transport_value(canonical_transport)?;
        self.replay(actor, key, &canonical_request(workflow, identity)?)
    }

    /// Recovers an exact typed edit without applying the public transport envelope's byte bound.
    /// Control checks current command authority before using this preflight for retained sources.
    ///
    /// # Errors
    /// Returns canonical encoding, conflicting request reuse, or receipt storage failures.
    pub fn replay_edit(
        &self,
        actor: &str,
        key: &str,
        workflow: &WorkflowId,
        batch: &TaskBatch,
    ) -> Result<Option<WorkflowCommandReceipt>, RuntimeError> {
        self.replay(
            actor,
            key,
            &canonical_request(Some(workflow), serde_json::to_value(batch)?)?,
        )
    }

    /// Stable daemon namespace used by authorization before admission; replay allocates no IDs.
    ///
    /// # Errors
    /// Returns canonical encoding or identity construction failures.
    pub fn workflow_identity(actor: &str, key: &str) -> Result<WorkflowId, RuntimeError> {
        let bytes = serde_json::to_vec(&(actor, key))?;
        WorkflowId::new(format!("workflow_{}", blake3::hash(&bytes))).map_err(invalid)
    }

    /// Accepts complete initial work and its exact alias map in one durable transaction.
    ///
    /// # Errors
    /// Refuses malformed definitions, owner mismatch, conflicting request reuse and capacity.
    pub fn create(
        &self,
        owner_actor: &str,
        key: &str,
        request: WorkflowCreate,
        decision: AuthorityDecisionSnapshot,
    ) -> Result<WorkflowCommandReceipt, RuntimeError> {
        self.create_request(owner_actor, key, request, decision, None)
    }

    /// Preserves the exact canonical public envelope before transport defaults or uploads are resolved.
    /// The authenticated control owner supplies both representations of the same request.
    ///
    /// # Errors
    /// Refuses noncanonical/oversized transport JSON and the ordinary admission failures.
    pub fn create_exact(
        &self,
        owner_actor: &str,
        key: &str,
        request: WorkflowCreate,
        decision: AuthorityDecisionSnapshot,
        canonical_transport: &[u8],
    ) -> Result<WorkflowCommandReceipt, RuntimeError> {
        self.create_request(
            owner_actor,
            key,
            request,
            decision,
            Some(canonical_transport),
        )
    }

    fn create_request(
        &self,
        owner_actor: &str,
        key: &str,
        request: WorkflowCreate,
        decision: AuthorityDecisionSnapshot,
        transport: Option<&[u8]>,
    ) -> Result<WorkflowCommandReceipt, RuntimeError> {
        let _guard = self
            .gate
            .lock()
            .map_err(|_| invalid("task admission lock unavailable"))?;
        let request_identity = transport
            .map(canonical_transport_value)
            .transpose()?
            .unwrap_or(serde_json::to_value(&request)?);
        let canonical_request = canonical_request(None, request_identity)?;
        if let Some(receipt) = self.replay(owner_actor, key, &canonical_request)? {
            return Ok(receipt);
        }
        if self.is_closed() {
            return Err(invalid("task admission is closed"));
        }
        if request.title.trim().is_empty()
            || request.title.len() > 256
            || request.description.len() > 4096
            || request.tasks.len() > MAX_TASK_BATCH_ACTIONS
            || request.tasks.is_empty()
        {
            return Err(invalid(
                "workflow needs a bounded title and 1..=32 initial tasks",
            ));
        }
        if decision.request().actor.as_str() != owner_actor {
            return Err(invalid(
                "workflow owner differs from authenticated start decision",
            ));
        }
        let id = Self::workflow_identity(owner_actor, key)?;
        let revision = revision_identity(&canonical_request)?;
        let execution_authority = ExecutionAuthorityBasis::from_start_decision(
            &decision,
            id.clone(),
            RunId::new(id.as_str()).map_err(invalid)?,
            revision,
        )?;
        let now = self.clock.now()?;
        let aliases = request
            .tasks
            .iter()
            .map(|task| {
                Ok((
                    task.alias.clone(),
                    TaskId::new(self.ids.next("task")?).map_err(invalid)?,
                ))
            })
            .collect::<Result<BTreeMap<_, _>, RuntimeError>>()?;
        if aliases.len() != request.tasks.len() {
            return Err(invalid("new task aliases must be unique"));
        }
        let mut tasks = BTreeMap::new();
        for task in request.tasks {
            let id = aliases
                .get(&task.alias)
                .ok_or_else(|| invalid("task alias missing"))?
                .clone();
            let definition = remap_definition(task.definition, &aliases)?;
            tasks.insert(
                id.clone(),
                TaskRecord {
                    legacy_planner: false,
                    id,
                    version: 1,
                    definition,
                    previous_definitions: Vec::new(),
                    removed: false,
                    state: TaskState::Queued,
                    reason: None,
                    created_at: now,
                    started_at: None,
                    ended_at: None,
                    stop_requested: false,
                    cancellation_sent: false,
                    frozen: None,
                    result: None,
                    adopted_correction: None,
                },
            );
        }
        validate_task_set(&definitions(&tasks), &request.limits, |_, _| None).map_err(invalid)?;
        let mut inputs = BTreeMap::new();
        let mut input_bindings = Vec::new();
        for (name, value) in request.inputs {
            bind_input(&mut inputs, &mut input_bindings, name, value)?;
        }
        for task in tasks.values() {
            task.definition
                .validate_supplied_inputs(&inputs)
                .map_err(invalid)?;
        }
        let record = WorkflowRecord {
            decision_generation: 1,
            admissions: BTreeMap::new(),
            admitted_model_batches: 0,
            rejected_responses: 0,
            schema_version: super::duration::SCHEMA_VERSION,
            id: id.clone(),
            title: request.title,
            description: request.description,
            generation: 1,
            owner_actor: owner_actor.to_owned(),
            created_at: now,
            updated_at: now,
            state: WorkflowState::Waiting,
            inputs,
            account: WorkflowAccount::initial(&request.limits).map_err(invalid)?,
            limits: request.limits,
            finish_when_settled: request.finish_when_settled,
            pause: None,
            wait_question: None,
            model_admission_wait: None,
            admitted_tasks: u64::try_from(tasks.len()).map_err(invalid)?,
            tasks: super::WorkflowTasks::initial(tasks),
            execution_authority,
            authority_generation: None,
            active_execution_ms: 0,
            allowance: decision.evaluated_budget(),
            committed_allowance: milkdrift_authority::AuthorityBudget::default(),
            spending_currency: None,
        };
        let acceptance = WorkflowCommandAcceptance {
            reserved_action: None,
            actor: owner_actor.to_owned(),
            key: key.to_owned(),
            canonical_request,
            result: command_result(&id, 1, &aliases),
        };
        for task in record.tasks.values() {
            self.validate_future_definition(&record, &task.definition)?;
        }
        receipt(self.save(&record, None, Some((acceptance, input_bindings)))?)
    }

    /// Applies a checked future-work batch. The caller authorizes the operation,
    /// including separate renewal authority for a change to the cumulative account.
    ///
    /// # Errors
    /// Refuses stale generations/versions, invalid references, started-task edits and storage failures.
    pub fn edit(
        &self,
        actor: &str,
        key: &str,
        workflow: &WorkflowId,
        batch: TaskBatch,
    ) -> Result<WorkflowCommandReceipt, RuntimeError> {
        self.edit_request(actor, key, workflow, batch, None, None)
    }

    /// Binds replay to the original canonical public edit, including explicit defaults.
    ///
    /// # Errors
    /// Refuses noncanonical/oversized transport JSON and the ordinary edit failures.
    pub fn edit_exact(
        &self,
        actor: &str,
        key: &str,
        workflow: &WorkflowId,
        batch: TaskBatch,
        canonical_transport: &[u8],
    ) -> Result<WorkflowCommandReceipt, RuntimeError> {
        self.edit_request(actor, key, workflow, batch, Some(canonical_transport), None)
    }

    pub(super) fn edit_request(
        &self,
        actor: &str,
        key: &str,
        workflow: &WorkflowId,
        batch: TaskBatch,
        transport: Option<&[u8]>,
        model_source: Option<(&TaskId, bool)>,
    ) -> Result<WorkflowCommandReceipt, RuntimeError> {
        let _guard = self
            .gate
            .lock()
            .map_err(|_| invalid("task admission lock unavailable"))?;
        let request_identity = transport
            .map(canonical_transport_value)
            .transpose()?
            .unwrap_or(serde_json::to_value(&batch)?);
        let canonical_request = canonical_request(Some(workflow), request_identity)?;
        if let Some(receipt) = self.replay(actor, key, &canonical_request)? {
            return Ok(receipt);
        }
        if self.is_closed()
            && batch
                .changes
                .iter()
                .any(|change| !matches!(change, TaskChange::Stop { .. }))
        {
            return Err(invalid(
                "task edits are closed during shutdown; stop remains available",
            ));
        }
        let acceptance = |generation, reserved_action, aliases: &BTreeMap<TaskId, TaskId>| {
            WorkflowCommandAcceptance {
                reserved_action,
                actor: actor.to_owned(),
                key: key.to_owned(),
                canonical_request,
                result: command_result(workflow, generation, aliases),
            }
        };
        if model_source.is_none()
            && let Some(mut change) = self.prepare_rebinding(workflow, &batch)?
        {
            change.command = Some(acceptance(
                change.snapshot.generation,
                None,
                &BTreeMap::new(),
            ));
            return receipt(self.commit(change)?);
        }
        if batch.changes.is_empty() || batch.changes.len() > MAX_TASK_BATCH_ACTIONS {
            return Err(invalid("task batch must contain 1..=32 changes"));
        }
        let mut expanded = None;
        // Single controls need the named source, if any, plus every open
        // clock. New tasks can also use earlier producers as long as no
        // existing definition or corrective lineage changes.
        let mut record = match (model_source, batch.changes.as_slice()) {
            (
                None,
                [
                    TaskChange::Wait { .. }
                    | TaskChange::Resume { .. }
                    | TaskChange::Continue
                    | TaskChange::Renew { .. }
                    | TaskChange::Finish,
                ],
            ) => self.control_workflow(workflow, None)?,
            (_, changes)
                if changes
                    .iter()
                    .any(|change| matches!(change, TaskChange::Renew { .. })) =>
            {
                return Err(invalid(
                    "renewal must be a separate command and cannot come from a model",
                ));
            }
            (None, [TaskChange::Stop { task } | TaskChange::DismissAdmission { task }]) => {
                self.control_workflow(workflow, Some(task))?
            }
            (source, changes) => match additions::predecessors(changes) {
                Some(previous) => {
                    self.addition_workflow(workflow, source.map(|(task, _)| task), &previous)?
                }
                None => {
                    let (record, subjects) =
                        self.edit_workflow(workflow, source.map(|(task, _)| task), changes)?;
                    expanded = Some(subjects);
                    record
                }
            },
        };
        if let Some((source, repair)) = model_source {
            super::model_actions::check_admission(&record, source, &batch, repair)?;
        } else {
            // Progress and redispatch do not change a pause or stop decision.
            // Renewal must still name the generation of the observed spending.
            let control_only = matches!(
                batch.changes.as_slice(),
                [TaskChange::Wait { .. }
                    | TaskChange::Resume { .. }
                    | TaskChange::Continue
                    | TaskChange::Stop { .. }]
            );
            if batch.expected_generation > record.generation
                || batch.expected_generation < record.decision_generation
                || !control_only && batch.expected_generation != record.generation
            {
                return Err(stale_generation(
                    batch.expected_generation,
                    record.generation,
                ));
            }
        }
        // The actor chooses a replay key. Only the first standalone control
        // for its target may draw on that target's reserved receipt.
        let reserved_action = match (model_source, batch.changes.as_slice()) {
            (None, [TaskChange::Stop { task }])
                if record
                    .tasks
                    .get(task)
                    .is_some_and(|task| !task.stop_requested && !task.state.is_settled()) =>
            {
                Some(format!("stop:{workflow}:{task}"))
            }
            (None, [TaskChange::DismissAdmission { task }]) => {
                Some(format!("dismiss:{workflow}:{task}"))
            }
            _ => None,
        };
        let mut aliases = BTreeMap::new();
        for change in &batch.changes {
            if let TaskChange::Add { alias, .. } = change
                && (aliases
                    .insert(alias.clone(), self.unused_task_id(&record, &aliases)?)
                    .is_some()
                    || self.task_exists(&record, alias)?)
            {
                return Err(invalid(
                    "new aliases must be unique and cannot name existing tasks",
                ));
            }
        }
        let now = self.clock.now()?;
        if batch.changes.iter().any(|change| {
            matches!(
                change,
                TaskChange::SetLimits { .. } | TaskChange::Renew { .. }
            )
        }) {
            // A worker can consume the last millisecond before its next heartbeat.
            // Honor the old deadline even when this command authorizes more time.
            super::duration::accrue(&mut record, now)?;
            super::duration::request_limit_stop(&mut record);
        }
        let mut input_bindings = Vec::new();
        let mut renewal_result = None;
        for change in batch.changes {
            match change {
                TaskChange::DismissAdmission { task } => {
                    let admission = record
                        .admissions
                        .get_mut(&task)
                        .ok_or_else(|| invalid("model admission does not exist"))?;
                    let source = record
                        .tasks
                        .get(&task)
                        .ok_or_else(|| invalid("model source does not exist"))?;
                    if source.legacy_planner {
                        if !source.requires_review(admission) {
                            return Err(invalid(
                                "legacy proposal must be settled and awaiting individual review",
                            ));
                        }
                    } else if admission.status != super::ModelAdmissionStatus::Rejected {
                        return Err(invalid("only a rejected model admission can be dismissed"));
                    }
                    admission.status = super::ModelAdmissionStatus::Dismissed;
                    super::model_actions::clear_owned_wait(&mut record, &task);
                }
                TaskChange::SetLimits { limits } => {
                    super::policy::change_limits(&mut record, limits)?
                }
                TaskChange::Renew { renewal } => {
                    let before = record.account;
                    super::policy::renew(&mut record, actor, &renewal)?;
                    let mut approval = serde_json::json!({
                        "actor": actor,
                        "before": before,
                        "after": record.account,
                        "request": renewal,
                    });
                    if let Some(grant) = &renewal.grant {
                        let previous = self.bind_execution_grant(&mut record, grant, now)?;
                        approval
                            .as_object_mut()
                            .ok_or_else(|| invalid("invalid renewal result"))?
                            .insert("previous_grant".into(), serde_json::to_value(previous)?);
                    }
                    renewal_result = Some(approval);
                }
                TaskChange::Add { alias, definition } => {
                    self.validate_future_definition(&record, &definition)?;
                    let id = aliases
                        .get(&alias)
                        .ok_or_else(|| invalid("missing allocated alias"))?
                        .clone();
                    record.admitted_tasks = record
                        .admitted_tasks
                        .checked_add(1)
                        .ok_or_else(|| invalid("admitted task accounting overflow"))?;
                    if record.admitted_tasks > record.limits.tasks {
                        return Err(invalid("cumulative workflow task capacity exhausted"));
                    }
                    record.tasks.insert(
                        id.clone(),
                        TaskRecord {
                            legacy_planner: false,
                            id,
                            version: 1,
                            definition: remap_definition(definition, &aliases)?,
                            previous_definitions: Vec::new(),
                            removed: false,
                            state: TaskState::Queued,
                            reason: None,
                            created_at: now,
                            started_at: None,
                            ended_at: None,
                            stop_requested: false,
                            cancellation_sent: false,
                            frozen: None,
                            result: None,
                            adopted_correction: None,
                        },
                    );
                }
                TaskChange::Revise {
                    task,
                    expected_version,
                    definition,
                } => {
                    self.validate_future_definition(&record, &definition)?;
                    let value = future_task(&mut record, &task, expected_version)?;
                    if value.previous_definitions.len() >= MAX_PREVIOUS_DEFINITIONS {
                        return Err(invalid(
                            "retained task definition version capacity exhausted",
                        ));
                    }
                    value.previous_definitions.push(value.definition.clone());
                    value.definition = remap_definition(definition, &aliases)?;
                    value.version = value
                        .version
                        .checked_add(1)
                        .ok_or_else(|| invalid("task version exhausted"))?;
                    value.reason = None;
                }
                TaskChange::Remove {
                    task,
                    expected_version,
                } => {
                    let task = future_task(&mut record, &task, expected_version)?;
                    task.removed = true;
                    task.state = TaskState::Stopped;
                    task.ended_at = Some(now);
                    task.reason = Some("unstarted obligation removed by an authorized edit".into());
                }
                TaskChange::BindInput { name, value } => {
                    bind_input(&mut record.inputs, &mut input_bindings, name, value)?;
                }
                TaskChange::Stop { task } => {
                    let task = record
                        .tasks
                        .get_mut(&task)
                        .ok_or_else(|| invalid("stop task does not exist"))?;
                    if !task.state.is_settled() {
                        task.stop_requested = true;
                        if task.frozen.is_none() {
                            task.state = TaskState::Stopped;
                            task.ended_at = Some(now);
                            task.reason = Some("stopped before task start".into());
                        }
                    }
                }
                TaskChange::AdoptCorrection {
                    task,
                    correction,
                    redirects,
                } => {
                    let correction = aliases.get(&correction).unwrap_or(&correction);
                    adopt_correction(&mut record, &task, correction, &redirects)?;
                }
                TaskChange::Continue => {
                    if record.pause.is_some() {
                        return Err(invalid("resume must identify the current pause"));
                    }
                    super::policy::resume(&mut record)?;
                }
                TaskChange::Resume { pause_generation } => {
                    if record.pause.as_ref().map(|p| p.generation) != Some(pause_generation)
                        || pause_generation > record.generation
                    {
                        return Err(RuntimeError::InvalidTransition(
                            "pause is absent or superseded".into(),
                        ));
                    }
                    record.pause = None;
                }
                TaskChange::Wait { question } => {
                    if question.trim().is_empty() || question.len() > 4096 {
                        return Err(invalid("wait question is empty or oversized"));
                    }
                    if record.pause.is_some() {
                        return Err(invalid(
                            "answer the current pause before requesting another",
                        ));
                    }
                    record.pause = Some(super::WorkflowPause {
                        generation: record
                            .generation
                            .checked_add(1)
                            .ok_or_else(|| invalid("pause generation exhausted"))?,
                        question,
                    });
                }
                TaskChange::Finish => record.finish_when_settled = true,
            }
        }
        if let Some(mut graph) = expanded {
            graph.subjects.extend(aliases.values().cloned());
            // Check affected consumers and all paths back to the edit.
            // Other selected tasks supply clocks without expanding this graph.
            validate_selected(&record, |id| graph.subjects.contains(id), &graph.boundary)
                .map_err(invalid)?;
            // Withdrawal drops a task from the prospective graph. Its last
            // correction link still has to resolve in the retained history,
            // including when this batch revised both ends before removal.
            for (id, task) in &record.tasks {
                if task.removed
                    && graph.subjects.contains(id)
                    && task.definition.corrective_of.is_some()
                {
                    super::policy::lineage_root(&record, id).map_err(|_| {
                        invalid("withdrawn correction contains a cycle or names an absent task")
                    })?;
                }
            }
            if !input_bindings.is_empty()
                && let Some(prior) = record.tasks.baseline.as_deref_mut()
            {
                prior.rebind_inputs(&record.inputs);
            }
        } else if !aliases.is_empty() {
            additions::validate(&record, &aliases)?;
        }
        if let Some((source, repair)) = model_source {
            super::model_actions::accept_admission(&mut record, source, key, &aliases, repair)?;
        }
        let expected = self.advance(&mut record)?;
        record.decision_generation = record.generation;
        let mut acceptance = acceptance(record.generation, reserved_action, &aliases);
        if let Some(renewal) = renewal_result {
            acceptance
                .result
                .as_object_mut()
                .ok_or_else(|| invalid("workflow command result must be an object"))?
                .insert("renewal".into(), renewal);
        }
        receipt(self.save(&record, Some(expected), Some((acceptance, input_bindings)))?)
    }

    fn replay(
        &self,
        actor: &str,
        key: &str,
        request: &[u8],
    ) -> Result<Option<WorkflowCommandReceipt>, RuntimeError> {
        if let Some(receipt) = self.store.workflow_receipt(actor, key)? {
            if receipt.acceptance.canonical_request != request {
                return Err(
                    milkdrift_persistence::PersistenceError::WorkflowIdempotencyConflict {
                        actor: actor.to_owned(),
                        key: key.to_owned(),
                    }
                    .into(),
                );
            }
            return Ok(Some(receipt));
        }
        Ok(None)
    }

    fn unused_task_id(
        &self,
        record: &WorkflowRecord,
        aliases: &BTreeMap<TaskId, TaskId>,
    ) -> Result<TaskId, RuntimeError> {
        for _ in 0..=MAX_RETAINED_TASK_ROWS {
            let id = TaskId::new(self.ids.next("task")?).map_err(invalid)?;
            if !aliases.values().any(|value| value == &id) && !self.task_exists(record, &id)? {
                return Ok(id);
            }
        }
        Err(invalid(
            "task identity source cannot allocate an unused identity",
        ))
    }
}

pub(super) fn validate_graph(
    record: &WorkflowRecord,
) -> Result<(), milkdrift_blueprint::TaskDefinitionError> {
    validate_selected(record, |_| true, &BTreeSet::new())
}

fn validate_selected(
    record: &WorkflowRecord,
    selected: impl Fn(&TaskId) -> bool,
    boundary: &BTreeSet<TaskId>,
) -> Result<(), milkdrift_blueprint::TaskDefinitionError> {
    let graph = record
        .tasks
        .iter()
        .filter(|(id, task)| selected(id) && !task.removed)
        .map(|(id, task)| (id.clone(), task.definition.clone()))
        .collect();
    milkdrift_blueprint::validate_task_edits(
        &graph,
        &record.limits,
        boundary,
        |producer, output| {
            record
                .tasks
                .get(producer)?
                .result
                .as_ref()?
                .outputs
                .get(output)
        },
    )?;
    for task in record
        .tasks
        .values()
        .filter(|task| selected(&task.id) && task.frozen.is_none() && !task.removed)
    {
        task.definition.validate_supplied_inputs(&record.inputs)?;
    }
    Ok(())
}

fn stale_generation(expected: u64, actual: u64) -> RuntimeError {
    RuntimeError::InvalidTransition(format!(
        "stale workflow generation: expected {expected}, actual {actual}"
    ))
}

fn bind_input(
    inputs: &mut BTreeMap<String, TaskInputValue>,
    bindings: &mut Vec<WorkflowInputBinding>,
    name: String,
    value: TaskInputValue,
) -> Result<(), RuntimeError> {
    let binding = WorkflowInputBinding { name, value };
    binding.validate().map_err(invalid)?;
    if inputs.len() >= MAX_WORKFLOW_INPUTS && !inputs.contains_key(&binding.name) {
        return Err(invalid(format!(
            "a workflow can have at most {MAX_WORKFLOW_INPUTS} supplied input names"
        )));
    }
    // Future tasks see the final value. A diff of that map would lose
    // intermediate and repeated bindings in this same accepted command.
    inputs.insert(binding.name.clone(), binding.value.clone());
    bindings.push(binding);
    Ok(())
}

pub(super) fn correction_result<'a>(
    record: &'a WorkflowRecord,
    original: &TaskRecord,
    correction: &TaskId,
) -> Result<&'a super::TaskResult, RuntimeError> {
    let replacement = record
        .tasks
        .get(correction)
        .ok_or_else(|| invalid("corrective task does not exist"))?;
    if replacement.state != TaskState::Completed
        || replacement.definition.corrective_of.as_ref() != Some(&original.id)
        || replacement.adopted_correction.is_some()
    {
        return Err(invalid(
            "adoption requires successful explicitly linked correction without an adoption chain",
        ));
    }
    let result = replacement
        .result
        .as_ref()
        .ok_or_else(|| invalid("successful correction lacks immutable result"))?;
    if let Some(reason) = super::output_contract_failure(&original.definition, &result.outputs) {
        return Err(invalid(format!(
            "correction does not satisfy original outputs: {reason}"
        )));
    }
    Ok(result)
}

fn adopt_correction(
    record: &mut WorkflowRecord,
    original_id: &TaskId,
    correction: &TaskId,
    redirects: &[milkdrift_blueprint::TaskBindingRedirect],
) -> Result<(), RuntimeError> {
    if redirects.len() > milkdrift_blueprint::MAX_CORRECTION_REDIRECTS || original_id == correction
    {
        return Err(invalid(
            "correction redirects exceed their bound or form a cycle",
        ));
    }
    let original = record
        .tasks
        .get(original_id)
        .ok_or_else(|| invalid("corrected task does not exist"))?;
    if !matches!(original.state, TaskState::Failed | TaskState::Stopped)
        || original.adopted_correction.is_some()
    {
        return Err(invalid(
            "adoption requires a settled failed/stopped task without an existing adoption",
        ));
    }
    let outputs = correction_result(record, original, correction)?
        .outputs
        .clone();
    let original_declarations = original.definition.outputs.clone();
    let original_outputs = original
        .result
        .as_ref()
        .map(|result| result.outputs.clone())
        .unwrap_or_default();
    let mut changed = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for redirect in redirects {
        if !seen.insert((redirect.consumer.clone(), redirect.input.clone())) {
            return Err(invalid(
                "correction redirects the same input more than once",
            ));
        }
        let consumer = future_task(record, &redirect.consumer, redirect.expected_version)?;
        let Some(TaskInputBinding::TaskOutput { task, output, .. }) =
            consumer.definition.inputs.get_mut(&redirect.input)
        else {
            return Err(invalid(
                "correction redirect must name an existing task-output binding",
            ));
        };
        if task != original_id || !outputs.contains_key(output) {
            return Err(invalid(
                "correction redirect names another source or an absent replacement output",
            ));
        }
        // A historical producer may have published this named result without declaring it.
        // Its observed length is not a replacement ceiling; its media type and the task output
        // allowance are the prospective contract. Empty declarations never bypass this check.
        validate_redirect_output(
            &original_declarations,
            &original_outputs,
            output,
            outputs
                .get(output)
                .ok_or_else(|| invalid("replacement output disappeared"))?,
        )?;
        if changed.insert(redirect.consumer.clone()) {
            if consumer.previous_definitions.len() >= MAX_PREVIOUS_DEFINITIONS {
                return Err(invalid("retained task definition capacity exhausted"));
            }
            consumer
                .previous_definitions
                .push(consumer.definition.clone());
        }
        if let Some(TaskInputBinding::TaskOutput { task, .. }) =
            consumer.definition.inputs.get_mut(&redirect.input)
        {
            *task = correction.clone();
        }
        consumer.definition.dependencies.insert(correction.clone());
    }
    for id in changed {
        let consumer = record
            .tasks
            .get_mut(&id)
            .ok_or_else(|| invalid("redirected consumer disappeared"))?;
        if !consumer.definition.inputs.values().any(|binding| matches!(binding, TaskInputBinding::TaskOutput { task, .. } | TaskInputBinding::SettledOutcome { task } if task == original_id)) {
            consumer.definition.dependencies.remove(original_id);
        }
        consumer.version = consumer
            .version
            .checked_add(1)
            .ok_or_else(|| invalid("task version exhausted"))?;
        consumer.reason = None;
    }
    record
        .tasks
        .get_mut(original_id)
        .ok_or_else(|| invalid("corrected task disappeared"))?
        .adopted_correction = Some(correction.clone());
    Ok(())
}

fn validate_redirect_output(
    declarations: &BTreeMap<String, milkdrift_blueprint::TaskOutputDeclaration>,
    original_outputs: &BTreeMap<String, milkdrift_capability::ArtifactReference>,
    output: &str,
    replacement: &milkdrift_capability::ArtifactReference,
) -> Result<(), RuntimeError> {
    if let Some(contract) = declarations.get(output) {
        return contract.validate_reference(replacement).map_err(invalid);
    }
    let original = original_outputs
        .get(output)
        .ok_or_else(|| invalid("redirected source lacks a retained named output"))?;
    let media_type = original
        .media_type()
        .ok_or_else(|| invalid("redirected source lacks retained media type"))?;
    let contract = milkdrift_blueprint::TaskOutputDeclaration {
        required: true,
        media_type: Some(media_type.into()),
        max_bytes: milkdrift_blueprint::MAX_TASK_OUTPUT_BYTES,
    };
    contract.validate_reference(original).map_err(invalid)?;
    contract.validate_reference(replacement).map_err(invalid)
}

fn canonical_transport_value(bytes: &[u8]) -> Result<serde_json::Value, RuntimeError> {
    if bytes.is_empty() || bytes.len() > 1_000_000 {
        return Err(invalid(
            "canonical public request exceeds its bounded receipt allowance",
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(bytes)?;
    if !value.is_object() || serde_json::to_vec(&value)? != bytes {
        return Err(invalid("public request must be a canonical JSON object"));
    }
    Ok(value)
}

fn canonical_request(
    workflow: Option<&WorkflowId>,
    request: serde_json::Value,
) -> Result<Vec<u8>, RuntimeError> {
    Ok(serde_json::to_vec(&match workflow {
        Some(workflow) => {
            serde_json::json!({"operation":"edit_workflow","workflow":workflow,"batch":request})
        }
        None => serde_json::json!({"operation":"create_workflow","request":request}),
    })?)
}

fn receipt(outcome: WorkflowCommitOutcome) -> Result<WorkflowCommandReceipt, RuntimeError> {
    match outcome {
        WorkflowCommitOutcome::Applied(Some(receipt)) | WorkflowCommitOutcome::Replay(receipt) => {
            Ok(receipt)
        }
        WorkflowCommitOutcome::Applied(None) => Err(RuntimeError::InvalidHistory(
            "external task acceptance omitted its receipt".into(),
        )),
    }
}

fn future_task<'a>(
    record: &'a mut WorkflowRecord,
    task: &TaskId,
    expected_version: u64,
) -> Result<&'a mut TaskRecord, RuntimeError> {
    let task = record
        .tasks
        .get_mut(task)
        .ok_or_else(|| invalid("task does not exist"))?;
    if task.version != expected_version || task.frozen.is_some() || task.state != TaskState::Queued
    {
        return Err(RuntimeError::InvalidTransition(
            "task version changed or task already started".into(),
        ));
    }
    Ok(task)
}

fn definitions(tasks: &BTreeMap<TaskId, TaskRecord>) -> BTreeMap<TaskId, TaskDefinition> {
    tasks
        .iter()
        .filter(|(_, task)| !task.removed)
        .map(|(id, task)| (id.clone(), task.definition.clone()))
        .collect()
}

fn remap_definition(
    mut definition: TaskDefinition,
    aliases: &BTreeMap<TaskId, TaskId>,
) -> Result<TaskDefinition, RuntimeError> {
    // A reference names an alias in this command or an earlier task. A
    // missing predecessor cannot become valid by guessing the next ID.
    let resolve = |id: &TaskId| {
        if let Some(task) = aliases.get(id) {
            return Ok(task.clone());
        }
        if aliases.values().any(|allocated| allocated == id) {
            return Err(invalid("new task references must use their declared alias"));
        }
        Ok(id.clone())
    };
    definition.dependencies = definition
        .dependencies
        .iter()
        .map(resolve)
        .collect::<Result<_, _>>()?;
    for binding in definition.inputs.values_mut() {
        if let TaskInputBinding::TaskOutput { task, .. }
        | TaskInputBinding::SettledOutcome { task } = binding
        {
            *task = resolve(task)?;
        }
    }
    if let Some(task) = &mut definition.corrective_of {
        *task = resolve(task)?;
    }
    Ok(definition)
}

pub(super) fn revision_identity(
    bytes: &[u8],
) -> Result<milkdrift_blueprint::RevisionId, RuntimeError> {
    Ok(serde_json::from_value(serde_json::Value::String(format!(
        "rev_{}",
        blake3::hash(bytes)
    )))?)
}
fn invalid(error: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::InvalidCommand(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::validate_redirect_output;
    use milkdrift_blueprint::TaskOutputDeclaration;
    use milkdrift_capability::ArtifactReference;
    use std::collections::BTreeMap;

    #[test]
    fn historical_redirect_uses_retained_media_and_finite_allowance_not_original_length()
    -> Result<(), Box<dyn std::error::Error>> {
        let reference = |media: &str, bytes| {
            ArtifactReference::new(
                "retained-report",
                "0".repeat(64),
                Some(media.into()),
                Some(bytes),
            )
        };
        let original = BTreeMap::from([("report".into(), reference("text/plain", 3)?)]);
        for (media, bytes, accepted) in [
            ("text/plain", 40, true),
            ("text/plain", 2_097_152, true),
            ("text/plain", 2_097_153, false),
            ("text/markdown", 3, false),
        ] {
            assert_eq!(
                validate_redirect_output(
                    &BTreeMap::new(),
                    &original,
                    "report",
                    &reference(media, bytes)?
                )
                .is_ok(),
                accepted
            );
        }
        let declarations = BTreeMap::from([(
            "report".into(),
            TaskOutputDeclaration {
                required: true,
                media_type: Some("text/plain".into()),
                max_bytes: 8,
            },
        )]);
        assert!(
            validate_redirect_output(
                &declarations,
                &original,
                "report",
                &reference("text/plain", 9)?
            )
            .is_err()
        );
        assert!(
            validate_redirect_output(
                &BTreeMap::new(),
                &original,
                "missing",
                &reference("text/plain", 3)?
            )
            .is_err()
        );
        Ok(())
    }
}
