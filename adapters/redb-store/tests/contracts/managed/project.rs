//! Exercise guarded project calls against real resource, task and native-claim transactions.
use super::*;
use milkdrift_blueprint::{
    ProjectEnvironment, ProjectSettings, TaskPathAccess, TaskProjectAccess, TaskProjectBinding,
    TaskProjectFolder, TaskTool,
};
use milkdrift_capability::{
    AdmissionConstraints, CapabilityCategory, CapabilityRequirement, DescriptorBuilder,
    ExecutionTrustClass, Locality,
};
use milkdrift_persistence::{NativePathClaim, NativePathClaimStore, NativePathRoot};
use serde_json::Value;

pub(super) fn worker(base: &CapabilityDescriptor) -> TestResult<CapabilityDescriptor> {
    let contract = base
        .operations()
        .values()
        .next()
        .ok_or("operation missing")?
        .clone();
    Ok(DescriptorBuilder::new(
        CapabilityId::new("managed.installation.worker")?,
        1,
        CapabilityCategory::Process,
        AdmissionConstraints::new(1, 0)?,
        Locality::Local,
    )
    .execution_trust(ExecutionTrustClass::SandboxedProcess)
    .operations(std::collections::BTreeMap::from([(
        OperationId::new("workspace.execute")?,
        contract,
    )]))
    .extensions(base.extensions().clone())
    .build()?)
}

struct Project {
    workflow: WorkflowId,
    task: TaskId,
    invocation: InvocationId,
    selection: ResolvedCapabilitySnapshot,
    claim: NativePathClaim,
    row: Value,
    direct: bool,
}

impl Project {
    fn new(store: &RedbStore, folder: &std::path::Path, direct: bool) -> TestResult<Self> {
        let worker = worker(&setup(store)?)?;
        let selection = ResolvedCapabilitySnapshot::from_descriptor(
            &worker,
            &OperationId::new("workspace.execute")?,
        )?;
        let workflow = WorkflowId::new("project")?;
        let task = TaskId::new("build")?;
        let invocation = InvocationId::new("build-request")?;
        let mut row = dispatch::row(
            &workflow,
            &task,
            &invocation,
            1,
            false,
            direct.then_some(&selection),
        );
        let root = NativePathRoot {
            requested: folder.to_owned(),
            physical: folder.canonicalize()?,
            identity: "project-folder".into(),
            write: !direct,
        };
        let folder = TaskProjectFolder {
            requested: root.requested.to_string_lossy().into_owned(),
            physical: root.physical.to_string_lossy().into_owned(),
            identity: root.identity.clone(),
        };
        let mut binding = TaskProjectBinding {
            project_id: "project:build".into(),
            generation: 2,
            paths: vec![TaskPathAccess {
                path: folder.requested.clone(),
                write: root.write,
            }],
            scopes: vec![folder.clone()],
            folder,
            access: if root.write {
                TaskProjectAccess::Write
            } else {
                TaskProjectAccess::Read
            },
            settings: ProjectSettings {
                tool_assistant: None,
                environment: ProjectEnvironment::Podman {
                    capability: selection.capability().to_string(),
                    operation: selection.operation().to_string(),
                    generation: 1,
                },
                allow_changes: root.write,
            },
            tools: Vec::new(),
        };
        let dispatch = row
            .pointer_mut("/frozen/dispatch")
            .and_then(Value::as_object_mut)
            .ok_or("missing dispatch")?;
        if !direct {
            binding.tools.push(TaskTool::Process {
                capability: CapabilityRequirement::new(selection.operation().clone())
                    .exact(selection.capability().clone()),
            });
            dispatch.insert("resolution".into(), json!({"category":{"type":"model"}}));
            dispatch.insert("maximum_tool_calls".into(), json!(2));
        }
        dispatch.insert("task_tools".into(), json!(binding.tools));
        dispatch.insert("native_path_claims".into(), json!(binding.paths));
        dispatch.insert("project_binding".into(), json!(binding));
        let claim = NativePathClaim {
            owner: format!("attempt-{task}"),
            roots: vec![root],
        };
        Ok(Self {
            workflow,
            task,
            invocation,
            selection,
            claim,
            row,
            direct,
        })
    }

    fn save(&self, store: &RedbStore, row: &Value) -> TestResult {
        let mut next = change(store, &self.workflow)?;
        let entered = row.pointer("/frozen/entered") == Some(&Value::Bool(true));
        let settled = row.get("ended_at").is_some_and(|end| !end.is_null());
        next.snapshot.activity.task_count = 1;
        next.snapshot.managed_executions.clear();
        if self.direct && !settled {
            next.snapshot
                .managed_executions
                .push(WorkflowManagedExecution {
                    task: self.task.clone(),
                    invocation: self.invocation.clone(),
                    accepted_generation: 1,
                    selection: self.selection.clone(),
                    entered,
                    settled: false,
                });
        }
        if entered && !settled {
            next.snapshot
                .open_outputs
                .insert(self.invocation.clone(), 1024);
        } else {
            next.snapshot.open_outputs.clear();
        }
        next.snapshot.entered_invocations = next.snapshot.open_outputs.keys().cloned().collect();
        next.task_rows.insert(self.task.clone(), row.clone());
        store.commit_workflow(next)?;
        Ok(())
    }

    fn start(&mut self, store: &RedbStore) -> TestResult {
        self.save(store, &self.row)?;
        *self
            .row
            .pointer_mut("/frozen/entered")
            .ok_or("missing entry")? = true.into();
        if !self.direct {
            self.row
                .get_mut("frozen")
                .and_then(Value::as_object_mut)
                .ok_or("missing start")?
                .insert("steps".into(), json!({"reservation":{},"entries":[]}));
        }
        assert!(
            self.save(store, &self.row).is_err(),
            "entry needs the exact native claim"
        );
        store.claim_native_paths(&self.claim)?;
        self.save(store, &self.row)
    }

    fn step(&mut self, store: &RedbStore, step: Value) -> TestResult {
        let mut row = self.row.clone();
        row.pointer_mut("/frozen/steps/entries")
            .and_then(Value::as_array_mut)
            .ok_or("missing entries")?
            .push(step);
        self.save(store, &row)?;
        self.row = row;
        Ok(())
    }

    fn settle(&self, store: &RedbStore) -> TestResult {
        let mut row = self.row.clone();
        dispatch::stop(&mut row)?;
        self.save(store, &row)
    }

    fn contender(&self, write: bool) -> TestResult<NativePathClaim> {
        let mut root = self.claim.roots.first().ok_or("missing root")?.clone();
        root.write = write;
        root.requested = root.requested.join("alias");
        Ok(NativePathClaim {
            owner: "host-process".into(),
            roots: vec![root],
        })
    }
}

#[test]
fn direct_project_reader_blocks_host_writer_until_proven_stop_and_settlement() -> TestResult {
    let db = TempDir::new()?;
    let folder = TempDir::new()?;
    let store = RedbStore::open(db.path())?;
    let mut project = Project::new(&store, folder.path(), true)?;
    let mut stale = project.row.clone();
    *stale
        .pointer_mut("/frozen/dispatch/project_binding/settings/environment/generation")
        .ok_or("missing generation")? = json!(2);
    assert!(project.save(&store, &stale).is_err());
    let id = managed_use_id(&project.invocation);
    assert!(store.managed_use(&id)?.is_none());
    project.start(&store)?;
    assert!(store.release_native_paths(&project.claim.owner).is_err());
    store.enter_managed_use(&id, 1, &format!("mdtask-{id}"))?;
    store.claim_native_paths(&project.contender(false)?)?;
    store.release_native_paths("host-process")?;
    assert!(project.settle(&store).is_err());
    drop(store);
    let store = RedbStore::open(db.path())?;
    store.verify_managed_integrity()?;
    assert!(matches!(
        store.claim_native_paths(&project.contender(true)?),
        Err(PersistenceError::NativePathContention)
    ));
    assert!(
        store
            .quiesce_managed_use(&id, 1, &stopped("different"))
            .is_err()
    );
    assert!(project.settle(&store).is_err());
    store.quiesce_managed_use(&id, 1, &stopped(&id))?;
    assert!(store.release_native_paths(&project.claim.owner).is_err());
    project.settle(&store)?;
    assert!(store.managed_use(&id)?.is_none());
    store.release_native_paths(&project.claim.owner)?;
    store.claim_native_paths(&project.contender(true)?)?;
    Ok(())
}

#[test]
fn model_step_acquires_one_worker_hold_and_keeps_parent_claim_on_interrupted_cleanup() -> TestResult
{
    let db = TempDir::new()?;
    let folder = TempDir::new()?;
    let store = RedbStore::open(db.path())?;
    let mut project = Project::new(&store, folder.path(), false)?;
    project.start(&store)?;
    assert!(store.release_native_paths(&project.claim.owner).is_err());
    let turn = json!({"kind":"provider"});
    project.step(&store, turn.clone())?;
    let tool = json!({"kind":{"process":{"index":0}},"capability":project.selection.capability(),
        "revision":1,"selection_digest":project.selection.digest()});
    let id = managed_use_id(&task_tool_invocation(&project.invocation, 1)?);
    let mut changed = tool.clone();
    *changed.get_mut("selection_digest").ok_or("digest")? = json!("wrong");
    assert!(project.step(&store, changed).is_err());
    assert!(store.managed_use(&id)?.is_none());
    project.step(&store, tool.clone())?;
    let hold = store.managed_use(&id)?.ok_or("missing worker use")?;
    assert!(matches!(
        hold.execution,
        ManagedExecution::TaskTool { call: 1, .. }
    ));
    assert!(hold.entry_committed);
    store.enter_managed_use(&id, 1, &format!("mdtask-{id}"))?;
    assert!(project.step(&store, turn.clone()).is_err());
    assert!(project.settle(&store).is_err());
    store.quiesce_managed_use(&id, 1, &stopped(&id))?;
    assert!(store.managed_use(&id)?.is_none());
    project.step(&store, turn)?;
    project.step(&store, tool)?;
    let id = managed_use_id(&task_tool_invocation(&project.invocation, 2)?);
    store.enter_managed_use(&id, 1, &format!("mdtask-{id}"))?;
    let fields = project.row.as_object_mut().ok_or("row")?;
    fields.insert("stop_requested".into(), true.into());
    fields.insert("state".into(), "uncertain".into());
    project.save(&store, &project.row)?;
    drop(store);

    let store = RedbStore::open(db.path())?;
    store.verify_managed_integrity()?;
    assert!(store.release_native_paths(&project.claim.owner).is_err());
    assert!(project.settle(&store).is_err());
    assert!(matches!(
        store.claim_native_paths(&project.contender(false)?),
        Err(PersistenceError::NativePathContention)
    ));
    assert!(store.release_managed_use(&id, 1).is_err());
    let resolve = command(
        &store,
        "fence",
        ManagedAction::Resolve {
            use_id: id.clone(),
            expected_claim: 1,
        },
    )?;
    store.begin_managed_resolution(
        &resolve,
        &authority(&resolve, AuthorityOperation::AdministerCapabilities)?,
    )?;
    drop(store);
    let store = RedbStore::open(db.path())?;
    store.verify_managed_integrity()?;
    assert!(store.quiesce_managed_use(&id, 1, &stopped(&id)).is_err());
    assert!(project.settle(&store).is_err());
    store.quiesce_managed_use(&id, 2, &stopped(&id))?;
    assert!(store.managed_use(&id)?.is_none());
    assert!(store.release_native_paths(&project.claim.owner).is_err());
    assert_eq!(
        store.native_path_claim(&project.claim.owner)?,
        Some(project.claim.clone())
    );
    assert!(matches!(
        store.claim_native_paths(&project.contender(true)?),
        Err(PersistenceError::NativePathContention)
    ));
    Ok(())
}
