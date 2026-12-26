//! Substitute one observation without asking the production writer to change
//! an accepted fact. All reads still cross the generation guard.
use super::{StoredTaskRuntime, TaskRecord, TestResult, start_runtime, task_store};
use milkdrift_authority::AuthorityEvaluator;
use milkdrift_blueprint::{TaskId, TaskInputValue, WorkflowId};
use milkdrift_persistence::{
    PersistenceError, SchedulingBudget, SchedulingRead, StoredTaskPage, TimestampMillis,
    WorkflowAdmissionSelection, WorkflowCommandReceipt, WorkflowCommit, WorkflowCommitOutcome,
    WorkflowDeadline, WorkflowDependency, WorkflowExpiryCandidate, WorkflowExpiryProjection,
    WorkflowHeader, WorkflowHeaders, WorkflowPage, WorkflowReader, WorkflowSettlement,
    WorkflowSnapshot, WorkflowStorageUsage, WorkflowStore, WorkflowWake, WorkflowWakeReason,
    WorkflowWakes,
};
use milkdrift_redb_store::RedbStore;
use milkdrift_runtime::ManualClock;
use milkdrift_workspace::WorkspaceBudget;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

pub(super) fn fixture(
    root: &std::path::Path,
    authority: Arc<dyn AuthorityEvaluator>,
    clock: Arc<ManualClock>,
    maximum: u32,
) -> TestResult<(StoredTaskRuntime, Arc<ReadFaults>)> {
    let store = task_store(root, &clock)?;
    let faults = Arc::new(ReadFaults::new(store.clone()));
    Ok((
        start_runtime(store, faults.clone(), authority, clock, maximum)?,
        faults,
    ))
}

type ReadHook = Box<dyn Fn(&WorkflowId, u64) -> TestResult + Send + Sync>;

#[derive(Clone, Copy, Default)]
enum HeaderVersion {
    #[default]
    Stored,
    Replace(Option<u64>),
}

pub(in super::super) struct ReadFaults {
    store: Arc<RedbStore>,
    fault: Mutex<Option<(WorkflowId, TaskId, Value)>>,
    document: Mutex<Option<Value>>,
    header_version: Mutex<HeaderVersion>,
    hide_output_credit: AtomicBool,
    decisions: Mutex<Option<BTreeMap<TaskId, Value>>>,
    decision_reads: Mutex<Vec<Vec<TaskId>>>,
    lineage_reads: Mutex<Vec<TaskId>>,
    hidden_lineage: Mutex<Option<TaskId>>,
    dependents: Mutex<Option<Vec<TaskId>>>,
    settlement_page: Mutex<Option<Vec<WorkflowSettlement>>>,
    artifact_budget: Mutex<Option<WorkspaceBudget>>,
    reads: Mutex<BTreeMap<TaskId, usize>>,
    input_reads: AtomicUsize,
    expired_pages: AtomicUsize,
    expiry_candidate: Mutex<Option<WorkflowExpiryCandidate>>,
    scheduling: Mutex<(usize, u64)>,
    after_page: Option<ReadHook>,
    after_task: Option<ReadHook>,
}

impl ReadFaults {
    pub(super) fn replace_header_version(&self, version: Option<u64>) -> TestResult {
        *self
            .header_version
            .lock()
            .map_err(|_| "header fault poisoned")? = HeaderVersion::Replace(version);
        Ok(())
    }

    pub(in super::super) fn new(store: Arc<RedbStore>) -> Self {
        Self {
            store,
            fault: Mutex::default(),
            document: Mutex::default(),
            header_version: Mutex::default(),
            hide_output_credit: AtomicBool::default(),
            decisions: Mutex::default(),
            decision_reads: Mutex::default(),
            lineage_reads: Mutex::default(),
            hidden_lineage: Mutex::default(),
            dependents: Mutex::default(),
            settlement_page: Mutex::default(),
            artifact_budget: Mutex::default(),
            reads: Mutex::default(),
            input_reads: AtomicUsize::default(),
            expired_pages: AtomicUsize::default(),
            expiry_candidate: Mutex::default(),
            scheduling: Mutex::default(),
            after_page: None,
            after_task: None,
        }
    }

    pub(super) fn write_after_page(&mut self, write: ReadHook) {
        self.after_page = Some(write);
    }

    pub(super) fn write_after_task(&mut self, write: ReadHook) {
        self.after_task = Some(write);
    }

    pub(super) fn replace_on_read(&self, id: &WorkflowId, task: &TaskRecord) -> TestResult {
        *self.fault.lock().map_err(|_| "read fault poisoned")? =
            Some((id.clone(), task.id.clone(), serde_json::to_value(task)?));
        Ok(())
    }

    pub(super) fn clear(&self) -> TestResult {
        *self.fault.lock().map_err(|_| "read fault poisoned")? = None;
        Ok(())
    }

    pub(super) fn next_dependents(&self, rows: Vec<TaskId>) -> TestResult {
        *self
            .dependents
            .lock()
            .map_err(|_| "dependency fault poisoned")? = Some(rows);
        Ok(())
    }

    pub(super) fn next_settlements(&self, rows: Vec<WorkflowSettlement>) -> TestResult {
        *self
            .settlement_page
            .lock()
            .map_err(|_| "settlement fault poisoned")? = Some(rows);
        Ok(())
    }

    pub(super) fn next_artifact_budget(&self, budget: WorkspaceBudget) -> TestResult {
        *self
            .artifact_budget
            .lock()
            .map_err(|_| "budget fault poisoned")? = Some(budget);
        Ok(())
    }

    pub(in super::super) fn next_document(&self, value: Value) -> TestResult {
        *self
            .document
            .lock()
            .map_err(|_| "document fault poisoned")? = Some(value);
        Ok(())
    }

    pub(super) fn hide_output_credit(&self) {
        self.hide_output_credit.store(true, Ordering::SeqCst);
    }

    pub(super) fn next_decisions(&self, rows: BTreeMap<TaskId, Value>) -> TestResult {
        *self
            .decisions
            .lock()
            .map_err(|_| "decision fault poisoned")? = Some(rows);
        Ok(())
    }

    pub(super) fn take_lineage_reads(&self) -> TestResult<Vec<TaskId>> {
        let mut reads = self
            .lineage_reads
            .lock()
            .map_err(|_| "lineage reads poisoned")?;
        Ok(std::mem::take(&mut *reads))
    }

    pub(super) fn hide_lineage(&self, id: &TaskId) -> TestResult {
        *self
            .hidden_lineage
            .lock()
            .map_err(|_| "lineage fault poisoned")? = Some(id.clone());
        Ok(())
    }

    pub(super) fn take_decision_reads(&self) -> TestResult<Vec<Vec<TaskId>>> {
        let mut reads = self
            .decision_reads
            .lock()
            .map_err(|_| "decision reads poisoned")?;
        Ok(std::mem::take(&mut *reads))
    }

    // Both point and page reads pass through inject. Count rows at that
    // boundary so a scan cannot hide behind one call to the store.
    pub(super) fn take_reads(&self) -> TestResult<BTreeMap<TaskId, usize>> {
        let mut reads = self
            .reads
            .lock()
            .map_err(|_| "task read counter poisoned")?;
        Ok(std::mem::take(&mut *reads))
    }

    pub(super) fn input_reads(&self) -> usize {
        self.input_reads.load(Ordering::Relaxed)
    }

    pub(super) fn expired_pages(&self) -> usize {
        self.expired_pages.load(Ordering::Relaxed)
    }

    pub(super) fn next_expiry_candidate(&self, candidate: WorkflowExpiryCandidate) -> TestResult {
        *self
            .expiry_candidate
            .lock()
            .map_err(|_| "expiry fault poisoned")? = Some(candidate);
        Ok(())
    }

    pub(super) fn take_scheduling_charge(&self) -> TestResult<(usize, u64)> {
        let mut charged = self
            .scheduling
            .lock()
            .map_err(|_| "scheduling counter poisoned")?;
        Ok(std::mem::take(&mut *charged))
    }

    fn measure<T>(
        &self,
        budget: &mut SchedulingBudget,
        read: impl FnOnce(&mut SchedulingBudget) -> Result<T, PersistenceError>,
    ) -> Result<T, PersistenceError> {
        let prior = (budget.rows(), budget.bytes());
        let result = read(budget);
        let invalid = || PersistenceError::Corruption("bad scheduling counter".into());
        let mut charged = self.scheduling.lock().map_err(|_| invalid())?;
        charged.0 = charged
            .0
            .checked_add(prior.0.checked_sub(budget.rows()).ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        charged.1 = charged
            .1
            .checked_add(prior.1.checked_sub(budget.bytes()).ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        result
    }

    fn inject_snapshot(&self, snapshot: &mut WorkflowSnapshot) -> Result<(), PersistenceError> {
        let fault = self
            .document
            .lock()
            .map_err(|_| PersistenceError::Corruption("document fault poisoned".into()))?
            .take();
        if let Some(document) = fault {
            snapshot.document = document;
        }
        if self.hide_output_credit.load(Ordering::SeqCst) {
            snapshot.unentered_output_bytes = 0;
        }
        Ok(())
    }

    fn inject_task(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        task: &TaskId,
        value: &mut Value,
    ) -> Result<(), PersistenceError> {
        self.inject(workflow, task, value)?;
        if let Some(write) = &self.after_task {
            write(workflow, generation)
                .map_err(|error| PersistenceError::Corruption(error.to_string()))?;
        }
        Ok(())
    }

    fn inject_page(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        page: &mut StoredTaskPage,
    ) -> Result<(), PersistenceError> {
        for (task, value) in &mut page.items {
            self.inject(workflow, task, value)?;
        }
        if let Some(write) = &self.after_page {
            write(workflow, generation)
                .map_err(|error| PersistenceError::Corruption(error.to_string()))?;
        }
        Ok(())
    }

    fn inject(
        &self,
        id: &WorkflowId,
        task: &TaskId,
        value: &mut Value,
    ) -> Result<(), PersistenceError> {
        {
            let mut reads = self
                .reads
                .lock()
                .map_err(|_| PersistenceError::Corruption("task read counter poisoned".into()))?;
            let count = reads.entry(task.clone()).or_default();
            *count = count
                .checked_add(1)
                .ok_or_else(|| PersistenceError::Corruption("task read counter overflow".into()))?;
        }
        let fault = self
            .fault
            .lock()
            .map_err(|_| PersistenceError::Corruption("read fault poisoned".into()))?;
        if let Some((workflow, target, damaged)) = fault.as_ref()
            && workflow == id
            && target == task
        {
            value.clone_from(damaged);
        }
        Ok(())
    }
}

impl WorkflowReader for ReadFaults {
    fn workflow_expired_task(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        task: &TaskId,
    ) -> Result<Option<Value>, PersistenceError> {
        self.store.workflow_expired_task(workflow, generation, task)
    }

    fn workflow_expired_tasks(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        after: Option<&TaskId>,
        limit: u16,
    ) -> Result<StoredTaskPage, PersistenceError> {
        self.expired_pages.fetch_add(1, Ordering::Relaxed);
        self.store
            .workflow_expired_tasks(workflow, generation, after, limit)
    }

    fn workflow_closed_lineage(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        root: &TaskId,
    ) -> Result<u32, PersistenceError> {
        self.lineage_reads
            .lock()
            .map_err(|_| PersistenceError::Corruption("lineage reads poisoned".into()))?
            .push(root.clone());
        let count = self
            .store
            .workflow_closed_lineage(workflow, generation, root)?;
        let mut hidden = self
            .hidden_lineage
            .lock()
            .map_err(|_| PersistenceError::Corruption("lineage fault poisoned".into()))?;
        if hidden.as_ref() == Some(root) {
            *hidden = None;
            return Err(PersistenceError::Corruption(
                "missing closed lineage".into(),
            ));
        }
        Ok(count)
    }

    fn workflow_admissions(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        selection: WorkflowAdmissionSelection<'_>,
    ) -> Result<BTreeMap<TaskId, Value>, PersistenceError> {
        let rows = self
            .store
            .workflow_admissions(workflow, generation, selection)?;
        let rows = self
            .decisions
            .lock()
            .map_err(|_| PersistenceError::Corruption("decision fault poisoned".into()))?
            .take()
            .unwrap_or(rows);
        self.decision_reads
            .lock()
            .map_err(|_| PersistenceError::Corruption("decision reads poisoned".into()))?
            .push(rows.keys().cloned().collect());
        Ok(rows)
    }

    fn workflow_inputs(
        &self,
        workflow: &WorkflowId,
        generation: u64,
    ) -> Result<BTreeMap<String, TaskInputValue>, PersistenceError> {
        self.input_reads.fetch_add(1, Ordering::Relaxed);
        self.store.workflow_inputs(workflow, generation)
    }

    fn workflow_tasks(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        after: Option<&TaskId>,
        limit: u16,
    ) -> Result<StoredTaskPage, PersistenceError> {
        let mut page = self
            .store
            .workflow_tasks(workflow, generation, after, limit)?;
        self.inject_page(workflow, generation, &mut page)?;
        Ok(page)
    }

    fn workflow_receipt(
        &self,
        actor: &str,
        key: &str,
    ) -> Result<Option<WorkflowCommandReceipt>, PersistenceError> {
        self.store.workflow_receipt(actor, key)
    }
}

impl WorkflowStore for ReadFaults {
    fn preview_workflow_retention(
        &self,
        period_seconds: Option<u32>,
        project: fn(
            WorkflowExpiryCandidate,
        ) -> Result<Option<WorkflowExpiryProjection>, PersistenceError>,
    ) -> Result<milkdrift_persistence::WorkflowRetentionPreview, PersistenceError> {
        self.store
            .preview_workflow_retention(period_seconds, project)
    }

    fn next_workflow_expiry(&self) -> Result<Option<TimestampMillis>, PersistenceError> {
        self.store.next_workflow_expiry()
    }

    fn collect_due_workflow_task(
        &self,
        preserve: &[(&WorkflowId, u64)],
        project: fn(
            WorkflowExpiryCandidate,
        ) -> Result<Option<WorkflowExpiryProjection>, PersistenceError>,
    ) -> Result<bool, PersistenceError> {
        self.store.collect_due_workflow_task(preserve, project)
    }

    fn collect_workflow_task(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        task: &TaskId,
        project: fn(
            WorkflowExpiryCandidate,
        ) -> Result<Option<WorkflowExpiryProjection>, PersistenceError>,
    ) -> Result<bool, PersistenceError> {
        let candidate = self
            .expiry_candidate
            .lock()
            .map_err(|_| PersistenceError::Corruption("expiry fault poisoned".into()))?
            .take();
        if let Some(candidate) = candidate {
            // Challenge the real projection with damaged evidence without
            // handing that evidence to the writer.
            if &candidate.snapshot.workflow != workflow
                || candidate.snapshot.generation != generation
                || &candidate.task != task
            {
                return Err(PersistenceError::Corruption(
                    "unexpected expiry selection".into(),
                ));
            }
            return project(candidate).map(|_| false);
        }
        self.store
            .collect_workflow_task(workflow, generation, task, project)
    }

    fn scheduling_snapshot(
        &self,
        id: &WorkflowId,
        budget: &mut SchedulingBudget,
    ) -> Result<SchedulingRead<Option<WorkflowSnapshot>>, PersistenceError> {
        let mut result = self.measure(budget, |turn| self.store.scheduling_snapshot(id, turn))?;
        if let SchedulingRead::Ready(Some(snapshot)) = &mut result {
            self.inject_snapshot(snapshot)?;
        }
        Ok(result)
    }

    fn scheduling_task(
        &self,
        id: &WorkflowId,
        generation: u64,
        task: &TaskId,
        budget: &mut SchedulingBudget,
    ) -> Result<SchedulingRead<Option<Value>>, PersistenceError> {
        let mut result = self.measure(budget, |turn| {
            self.store.scheduling_task(id, generation, task, turn)
        })?;
        if let SchedulingRead::Ready(Some(value)) = &mut result {
            self.inject_task(id, generation, task, value)?;
        }
        Ok(result)
    }

    fn scheduling_page(
        &self,
        id: &WorkflowId,
        generation: u64,
        after: Option<&TaskId>,
        limit: u16,
        budget: &mut SchedulingBudget,
    ) -> Result<SchedulingRead<StoredTaskPage>, PersistenceError> {
        let mut result = self.measure(budget, |turn| {
            self.store
                .scheduling_page(id, generation, after, limit, turn)
        })?;
        if let SchedulingRead::Ready(page) = &mut result {
            self.inject_page(id, generation, page)?;
        }
        Ok(result)
    }

    fn scheduling_inputs(
        &self,
        snapshot: &WorkflowSnapshot,
        after: Option<&str>,
        budget: &mut SchedulingBudget,
    ) -> Result<SchedulingRead<BTreeMap<String, TaskInputValue>>, PersistenceError> {
        if after.is_none() {
            self.input_reads.fetch_add(1, Ordering::Relaxed);
        }
        self.measure(budget, |turn| {
            self.store.scheduling_inputs(snapshot, after, turn)
        })
    }

    fn workflow_wakes(
        &self,
        reason: WorkflowWakeReason,
        through: TimestampMillis,
        after: Option<&(TimestampMillis, WorkflowId)>,
        limit: u16,
    ) -> Result<WorkflowWakes, PersistenceError> {
        self.store.workflow_wakes(reason, through, after, limit)
    }

    fn next_workflow_wake(
        &self,
        reason: WorkflowWakeReason,
    ) -> Result<Option<TimestampMillis>, PersistenceError> {
        self.store.next_workflow_wake(reason)
    }

    fn reschedule_workflow_wake(
        &self,
        wake: &WorkflowWake,
        due: Option<TimestampMillis>,
    ) -> Result<(), PersistenceError> {
        self.store.reschedule_workflow_wake(wake, due)
    }

    fn active_workflow_starts(&self) -> Result<u64, PersistenceError> {
        self.store.active_workflow_starts()
    }

    fn workflow_artifact_budget(
        &self,
        workflow: &WorkflowId,
        generation: u64,
    ) -> Result<Option<WorkspaceBudget>, PersistenceError> {
        let saved = self.store.workflow_artifact_budget(workflow, generation)?;
        let mut replacement = self
            .artifact_budget
            .lock()
            .map_err(|_| PersistenceError::Corruption("budget fault poisoned".into()))?;
        Ok(replacement.take().or(saved))
    }

    fn workflow_dependents(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        target: WorkflowDependency<'_>,
        after: Option<&TaskId>,
        limit: u16,
    ) -> Result<Vec<TaskId>, PersistenceError> {
        let saved = self
            .store
            .workflow_dependents(workflow, generation, target, after, limit)?;
        let mut fault = self
            .dependents
            .lock()
            .map_err(|_| PersistenceError::Corruption("dependency fault poisoned".into()))?;
        Ok(fault.take().unwrap_or(saved))
    }

    fn workflow_deadlines(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        selection: WorkflowDeadline,
        after: Option<&(TimestampMillis, TaskId)>,
        limit: u16,
    ) -> Result<Vec<(TimestampMillis, TaskId)>, PersistenceError> {
        self.store
            .workflow_deadlines(workflow, generation, selection, after, limit)
    }

    fn workflow_settlements(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        after: Option<&TaskId>,
        limit: u16,
    ) -> Result<Vec<WorkflowSettlement>, PersistenceError> {
        let rows = self
            .store
            .workflow_settlements(workflow, generation, after, limit)?;
        let mut replacement = self
            .settlement_page
            .lock()
            .map_err(|_| PersistenceError::Corruption("settlement fault poisoned".into()))?;
        Ok(replacement.take().unwrap_or(rows))
    }

    fn acknowledge_workflow_settlement(
        &self,
        settlement: &WorkflowSettlement,
    ) -> Result<(), PersistenceError> {
        self.store.acknowledge_workflow_settlement(settlement)
    }

    fn workflow_task(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        task: &TaskId,
    ) -> Result<Option<Value>, PersistenceError> {
        let mut row = self.store.workflow_task(workflow, generation, task)?;
        if let Some(value) = &mut row {
            self.inject_task(workflow, generation, task, value)?;
        }
        Ok(row)
    }

    fn workflow_pending_releases(
        &self,
        workflow: &WorkflowId,
        generation: u64,
    ) -> Result<u32, PersistenceError> {
        self.store.workflow_pending_releases(workflow, generation)
    }
    fn workflow_storage_usage(&self) -> Result<WorkflowStorageUsage, PersistenceError> {
        self.store.workflow_storage_usage()
    }
    fn workflow_header(&self, id: &WorkflowId) -> Result<Option<WorkflowHeader>, PersistenceError> {
        let mut header = self.store.workflow_header(id)?;
        if let Some(header) = &mut header
            && let HeaderVersion::Replace(version) = *self
                .header_version
                .lock()
                .map_err(|_| PersistenceError::Corruption("header fault poisoned".into()))?
        {
            header.document_version = version;
        }
        Ok(header)
    }
    fn workflow_headers(
        &self,
        after: Option<&str>,
        limit: u16,
    ) -> Result<WorkflowHeaders, PersistenceError> {
        self.store.workflow_headers(after, limit)
    }
    fn workflow(
        &self,
        workflow: &WorkflowId,
    ) -> Result<Option<WorkflowSnapshot>, PersistenceError> {
        let mut snapshot = self.store.workflow(workflow)?;
        if let Some(snapshot) = snapshot.as_mut() {
            self.inject_snapshot(snapshot)?;
        }
        Ok(snapshot)
    }
    fn workflows(&self, after: Option<&str>, limit: u16) -> Result<WorkflowPage, PersistenceError> {
        self.store.workflows(after, limit)
    }
    fn commit_workflow(
        &self,
        commit: WorkflowCommit,
    ) -> Result<WorkflowCommitOutcome, PersistenceError> {
        self.store.commit_workflow(commit)
    }
}
