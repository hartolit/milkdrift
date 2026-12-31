use std::collections::{BTreeMap, BTreeSet};

use milkdrift_authority::{AuthorityDecisionSnapshot, ExecutionAuthorityBasis};
use milkdrift_blueprint::{
    MAX_TASK_BATCH_ACTIONS, TaskBatch, TaskChange, TaskDefinition, TaskId, TaskInputBinding,
    WorkflowAccount, WorkflowCreate, WorkflowId, validate_task_set,
};
use milkdrift_persistence::{
    MAX_RETAINED_TASK_ROWS, WorkflowCommandAcceptance, WorkflowCommandReceipt,
    WorkflowCommitOutcome,
};
use milkdrift_workspace::RunId;

use super::{TaskRecord, TaskRuntime, TaskState, WorkflowRecord, WorkflowState};
use crate::RuntimeError;

mod additions;
mod correction;
use correction::adopt_correction;
pub(super) use correction::correction_result;
mod method;
mod rebind;

#[derive(Clone, Copy)]
pub(super) enum EditOrigin<'a> {
    Method(&'a milkdrift_persistence::method::MethodActivation),
    Launch(&'a super::AssessmentRequest),
    Assessment(
        &'a TaskId,
        &'a super::AssessmentProposal,
        Option<&'a milkdrift_persistence::method::MethodActivation>,
    ),
    Direct,
    Reviewed(&'a crate::CommandAuthorityClaim),
    Model(&'a TaskId, bool),
}

pub(super) const MAX_PREVIOUS_DEFINITIONS: usize = 128;

pub(super) fn command_result(
    workflow: &WorkflowId,
    generation: u64,
    aliases: &BTreeMap<TaskId, TaskId>,
) -> serde_json::Value {
    serde_json::json!({"workflow_id":workflow,"generation":generation,"aliases":aliases})
}

impl TaskRuntime {
    /// Fetch the original acceptance so control can authorize the recorded workflow
    /// before exposing either a result or a conflict.
    ///
    /// # Errors
    /// Returns malformed identity and receipt storage failures.
    pub fn workflow_receipt(
        &self,
        actor: &str,
        key: &str,
    ) -> Result<Option<WorkflowCommandReceipt>, RuntimeError> {
        Ok(self.store.workflow_receipt(actor, key)?)
    }

    /// Validate the original public request before applying defaults. If control
    /// found a readable receipt, compare the exact envelope and destination.
    ///
    /// # Errors
    /// Refuses noncanonical envelopes and conflicting reuse.
    pub fn verify_exact(
        receipt: Option<&WorkflowCommandReceipt>,
        workflow: Option<&WorkflowId>,
        canonical_transport: &[u8],
    ) -> Result<(), RuntimeError> {
        let identity = canonical_transport_value(canonical_transport)?;
        if let Some(saved) = receipt {
            compare_receipt(saved, &canonical_request(workflow, identity)?)?;
        }
        Ok(())
    }

    /// Compare a typed edit without applying the public transport envelope's byte bound.
    ///
    /// # Errors
    /// Returns canonical encoding or conflicting request reuse failures.
    pub fn verify_edit(
        receipt: &WorkflowCommandReceipt,
        workflow: &WorkflowId,
        batch: &TaskBatch,
    ) -> Result<(), RuntimeError> {
        compare_receipt(
            receipt,
            &canonical_request(Some(workflow), serde_json::to_value(batch)?)?,
        )
    }

    /// Compare a typed creation before resolving its current project defaults.
    ///
    /// # Errors
    /// Returns canonical encoding or conflicting request reuse failures.
    pub fn verify_create(
        receipt: &WorkflowCommandReceipt,
        request: &WorkflowCreate,
    ) -> Result<(), RuntimeError> {
        compare_receipt(
            receipt,
            &canonical_request(None, serde_json::to_value(request)?)?,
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
            Some(canonical_transport_value(canonical_transport)?),
        )
    }

    /// Admits resolved content while retaining the original typed creation's receipt identity.
    /// The control owner supplies the project resolution of that same request.
    ///
    /// # Errors
    /// Returns canonical encoding or ordinary creation admission failures.
    pub fn create_resolved(
        &self,
        owner_actor: &str,
        key: &str,
        request: WorkflowCreate,
        decision: AuthorityDecisionSnapshot,
        original: &WorkflowCreate,
    ) -> Result<WorkflowCommandReceipt, RuntimeError> {
        self.create_request(
            owner_actor,
            key,
            request,
            decision,
            Some(serde_json::to_value(original)?),
        )
    }

    fn create_request(
        &self,
        owner_actor: &str,
        key: &str,
        request: WorkflowCreate,
        decision: AuthorityDecisionSnapshot,
        transport: Option<serde_json::Value>,
    ) -> Result<WorkflowCommandReceipt, RuntimeError> {
        let _guard = self
            .gate
            .lock()
            .map_err(|_| invalid("task admission lock unavailable"))?;
        let request_identity = transport.unwrap_or(serde_json::to_value(&request)?);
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
            let definition = remap_definition(task.definition, &aliases, &tasks)?;
            tasks.insert(
                id.clone(),
                TaskRecord {
                    directions: BTreeMap::new(),
                    inherited_direction: None,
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
            rebind::bind_input(&mut inputs, &mut input_bindings, name, value)?;
        }
        for task in tasks.values() {
            task.definition
                .validate_supplied_inputs(&inputs)
                .map_err(invalid)?;
        }
        let mut record = WorkflowRecord {
            admission_project_guard: None,
            steering: None,
            assessment: BTreeMap::new(),
            operations: Default::default(),
            detached_reviews: Default::default(),
            recent_acceptances: Default::default(),
            decision_generation: 1,
            feedback_basis: 0,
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
        record.remember(owner_actor, key);
        let acceptance = WorkflowCommandAcceptance {
            reserved_action: None,
            actor: owner_actor.to_owned(),
            key: key.to_owned(),
            canonical_request,
            result: command_result(&id, 1, &aliases),
        };
        for task in record.tasks.values() {
            guard_project_settings(&mut record.admission_project_guard, &task.definition)?;
            self.validate_future_definition(&record, &task.definition, None)?;
        }
        if request.project_id.as_ref() != record.admission_project_guard.as_ref().map(|(id, _)| id)
        {
            return Err(invalid(
                "initial project association differs from the accepted tasks",
            ));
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
        self.edit_request(actor, key, workflow, batch, None, EditOrigin::Direct)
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
        self.edit_request(
            actor,
            key,
            workflow,
            batch,
            Some(canonical_transport_value(canonical_transport)?),
            EditOrigin::Direct,
        )
    }

    /// Commits a single decision after Control has rechecked its evidence
    /// and exact authority. The proof covers the same grant and generation.
    ///
    /// # Errors
    /// Refuses mixed commands, conflicting keys and stale reviews.
    pub fn guide(
        &self,
        actor: &str,
        key: &str,
        workflow: &WorkflowId,
        batch: TaskBatch,
        transport: Option<&[u8]>,
        claim: &crate::CommandAuthorityClaim,
    ) -> Result<WorkflowCommandReceipt, RuntimeError> {
        if !matches!(batch.changes.as_slice(), [TaskChange::Guide { .. }]) {
            return Err(invalid("review one steering decision at a time"));
        }
        self.edit_request(
            actor,
            key,
            workflow,
            batch,
            transport.map(canonical_transport_value).transpose()?,
            EditOrigin::Reviewed(claim),
        )
    }

    /// Admits resolved edits with the original typed batch's storage-bounded receipt identity.
    ///
    /// # Errors
    /// Returns canonical encoding or ordinary edit admission failures.
    pub fn edit_resolved(
        &self,
        owner_actor: &str,
        key: &str,
        workflow: &WorkflowId,
        batch: TaskBatch,
        original: &TaskBatch,
    ) -> Result<WorkflowCommandReceipt, RuntimeError> {
        self.edit_request(
            owner_actor,
            key,
            workflow,
            batch,
            Some(serde_json::to_value(original)?),
            EditOrigin::Direct,
        )
    }
    pub(super) fn edit_request(
        &self,
        actor: &str,
        key: &str,
        workflow: &WorkflowId,
        batch: TaskBatch,
        transport: Option<serde_json::Value>,
        origin: EditOrigin<'_>,
    ) -> Result<WorkflowCommandReceipt, RuntimeError> {
        let (model_source, claim) = match origin {
            EditOrigin::Model(id, repair) => (Some((id, repair)), None),
            EditOrigin::Assessment(id, ..) => (Some((id, false)), None),
            EditOrigin::Launch(_) | EditOrigin::Direct | EditOrigin::Method(_) => (None, None),
            EditOrigin::Reviewed(claim) => (None, Some(claim)),
        };
        let _guard = self
            .gate
            .lock()
            .map_err(|_| invalid("task admission lock unavailable"))?;
        let request_identity = transport.unwrap_or(serde_json::to_value(&batch)?);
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
            && let Some(mut change) = self.prepare_rebinding(workflow, &batch, actor, key)?
        {
            change.command = Some(acceptance(
                change.snapshot.generation,
                None,
                &BTreeMap::new(),
            ));
            return receipt(self.commit(change)?);
        }
        if batch.changes.is_empty() && !matches!(origin, EditOrigin::Assessment(..))
            || batch.changes.len() > MAX_TASK_BATCH_ACTIONS
        {
            return Err(invalid("task batch must contain 1..=32 changes"));
        }
        let mut expanded = None;
        // Single controls need the named source, if any, plus every open
        // clock. New tasks can also use earlier producers as long as no
        // existing definition or corrective lineage changes.
        let mut record = match (model_source, batch.changes.as_slice()) {
            (Some(_), []) => self.assessment_workflow(workflow)?,
            (None, [TaskChange::Guide { decision, .. }]) => {
                self.direction_workflow(workflow, decision)?
            }
            (_, changes)
                if changes
                    .iter()
                    .any(|change| matches!(change, TaskChange::Guide { .. })) =>
            {
                return Err(invalid(
                    "a manual decision must be a separate direct command",
                ));
            }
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
        let mut forecast = None;
        if let Some(activation) = origin.method() {
            method::check(&record, activation, &batch)?;
        }
        if let EditOrigin::Assessment(source, proposal, _) = origin {
            record.check_proposal(source, proposal)?;
        } else if let Some((source, repair)) = model_source {
            if record.steering.is_some() {
                return Err(invalid(
                    "enrolled workflows require individual proposal review",
                ));
            }
            super::model_actions::check_admission(&record, source, &batch, repair)?;
            // Typed replies and format retries spend the same grant as
            // named plans. Replay has already returned the original receipt.
            let planner = record
                .tasks
                .get(source)
                .ok_or_else(|| invalid("missing planner"))?;
            if super::authoring::plan_schema(planner)?.is_some() {
                forecast = Some(super::planning::Forecast::new(&record));
            }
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
        let launch = matches!(origin, EditOrigin::Launch(_));
        if let EditOrigin::Launch(request) = origin {
            record.check_launch(request)?;
        }
        let substantive = batch.changes.iter().any(|change| {
            !matches!(
                change,
                TaskChange::Wait { .. } | TaskChange::Resume { .. } | TaskChange::Continue
            )
        });
        record.guard_changes(&batch.changes, launch)?;
        let mut reviewed: Vec<_> = aliases.values().cloned().collect();
        for change in batch.changes {
            match change {
                TaskChange::Guide { decision, preview } => {
                    record.apply_direction(actor, &decision, &preview, now, claim)?;
                }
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
                    guard_project_settings(&mut record.admission_project_guard, &definition)?;
                    self.validate_future_definition(&record, &definition, forecast.as_mut())?;
                    let definition = remap_definition(definition, &aliases, &record.tasks)?;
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
                            directions: record.steering.iter().map(|s| (1, s.version)).collect(),
                            inherited_direction: None,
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
                TaskChange::Revise {
                    task,
                    expected_version,
                    definition,
                } => {
                    if record
                        .tasks
                        .get(&task)
                        .is_some_and(|prior| prior.definition.execution != definition.execution)
                    {
                        guard_project_settings(&mut record.admission_project_guard, &definition)?;
                    }
                    self.validate_future_definition(&record, &definition, forecast.as_mut())?;
                    let definition = remap_definition(definition, &aliases, &record.tasks)?;
                    reviewed.push(task.clone());
                    let version = record.steering.as_ref().map(|s| s.version);
                    let value = future_task(&mut record, &task, expected_version)?;
                    if value.previous_definitions.len() >= MAX_PREVIOUS_DEFINITIONS {
                        return Err(invalid(
                            "retained task definition version capacity exhausted",
                        ));
                    }
                    value.previous_definitions.push(value.definition.clone());
                    value.definition = definition;
                    value.advance_definition(version)?;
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
                    rebind::bind_input(&mut record.inputs, &mut input_bindings, name, value)?;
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
                    record.resume_assessments()?;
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
                    record.resume_assessments()?;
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
        if !launch {
            record.check_new_work(&reviewed)?;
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
        match origin {
            EditOrigin::Launch(request) => record.launched(request, &aliases)?,
            EditOrigin::Assessment(source, proposal, _) => {
                record.accept_assessment(source, key, proposal, &aliases, &reviewed)?
            }
            EditOrigin::Model(source, repair) => {
                super::model_actions::accept_admission(&mut record, source, key, &aliases, repair)?
            }
            _ => {}
        }
        let expected = self.advance(&mut record)?;
        if record.steering.is_some()
            && record.finish_when_settled
            && record.state != WorkflowState::Completed
        {
            return Err(invalid("required work has not completed successfully"));
        }
        record.decision_generation = record.generation;
        if substantive {
            record.feedback_basis = record.generation;
        }
        if model_source.is_none() && reserved_action.is_none() && !launch {
            record.remember(actor, key);
        }
        let mut acceptance = acceptance(record.generation, reserved_action, &aliases);
        if let Some(renewal) = renewal_result {
            acceptance
                .result
                .as_object_mut()
                .ok_or_else(|| invalid("workflow command result must be an object"))?
                .insert("renewal".into(), renewal);
        }
        let activation = origin.bind_method(&aliases, record.generation, &mut acceptance)?;
        receipt(self.save_transition(
            &record,
            Some(expected),
            Some((acceptance, input_bindings)),
            activation,
        )?)
    }

    pub(super) fn replay(
        &self,
        actor: &str,
        key: &str,
        request: &[u8],
    ) -> Result<Option<WorkflowCommandReceipt>, RuntimeError> {
        let receipt = self.workflow_receipt(actor, key)?;
        if let Some(saved) = &receipt {
            compare_receipt(saved, request)?;
        }
        Ok(receipt)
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

fn compare_receipt(receipt: &WorkflowCommandReceipt, request: &[u8]) -> Result<(), RuntimeError> {
    if receipt.acceptance.canonical_request != request {
        return Err(
            milkdrift_persistence::PersistenceError::WorkflowIdempotencyConflict {
                actor: receipt.acceptance.actor.clone(),
                key: receipt.acceptance.key.clone(),
            }
            .into(),
        );
    }
    Ok(())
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
                .effective_result()?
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

pub(super) fn canonical_transport_value(bytes: &[u8]) -> Result<serde_json::Value, RuntimeError> {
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

pub(super) fn canonical_request(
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

pub(super) fn receipt(
    outcome: WorkflowCommitOutcome,
) -> Result<WorkflowCommandReceipt, RuntimeError> {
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
    retained: &BTreeMap<TaskId, TaskRecord>,
) -> Result<TaskDefinition, RuntimeError> {
    // Selection reads every named source. Check each definition now, since
    // a later revision or withdrawal can hide an expired source from the
    // final graph while keeping that intermediate definition in history.
    let resolve = |id: &TaskId| {
        if let Some(task) = aliases.get(id) {
            return Ok(task.clone());
        }
        if aliases.values().any(|allocated| allocated == id) {
            return Err(invalid("new task references must use their declared alias"));
        }
        if !retained.contains_key(id) {
            return Err(invalid(format!(
                "task {id} is absent or outside retained history"
            )));
        }
        Ok(id.clone())
    };
    definition.dependency_predicates = definition
        .dependencies
        .iter()
        .map(|id| Ok((resolve(id)?, definition.predicate(id))))
        .collect::<Result<_, RuntimeError>>()?;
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
fn guard_project_settings(
    selected: &mut Option<(String, u64)>,
    definition: &TaskDefinition,
) -> Result<(), RuntimeError> {
    if let Some(binding) = definition.execution.binding() {
        let guard = (binding.project_id.clone(), binding.generation);
        if selected.as_ref().is_some_and(|prior| prior != &guard) {
            return Err(invalid(
                "one batch cannot resolve different project settings generations",
            ));
        }
        *selected = Some(guard);
    }
    Ok(())
}
