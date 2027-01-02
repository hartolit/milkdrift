//! A project association applies to subsequent proposals, including replies from earlier planners.
use super::{
    Fixture, FixtureGrant, ModelAdmissionStatus, TaskBatch, TaskChange, TaskDefinition, TaskId,
    TestResult, WorkflowCreate, WorkflowId, actor,
};
use milkdrift_authority::{AccessMode, FilesystemScope};
use milkdrift_blueprint::{
    ProjectEnvironment, ProjectSettings, TaskExecution, TaskInputValue, TaskOutputDeclaration,
    TaskPathAccess, TaskProjectAccess, TaskTool,
};
use milkdrift_capability::{PROJECT_CHECK, PROJECT_CHECK_BYTES, PROJECT_CHECK_MEDIA};
use milkdrift_persistence::{
    DaemonDisplayName, NativePathClaim, NativePathClaimStore, ProjectMutation, ProjectOperation,
    ProjectRecord, ProjectStore, WorkflowReader,
};
use serde_json::json;
use std::path::Path;

#[path = "projects/checked.rs"]
mod checked;

const WORKER: &str = "managed.fixture.worker";
pub(super) const ASSISTANT: &str = "inspection-model";

pub(super) fn assistant_resolver() -> TestResult<super::DeterministicExecutor> {
    let mut value: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../capability/tests/fixtures/descriptor-v1.json"
    ))?;
    *value
        .pointer_mut("/descriptor/identity")
        .ok_or("missing identity")? = json!(ASSISTANT);
    let document = super::CapabilityDescriptorDocument::from_json(&serde_json::to_vec(&value)?)?;
    Ok(super::DeterministicExecutor::new(document.body().clone()))
}

// Only resolve the project process. The model fixture publishes its own
// response, so a required check cannot succeed on the strength of text.
pub(super) fn worker_resolver() -> TestResult<super::DeterministicExecutor> {
    let mut value: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../capability/tests/fixtures/descriptor-v1.json"
    ))?;
    let descriptor = value.get_mut("descriptor").ok_or("missing descriptor")?;
    *descriptor.get_mut("category").ok_or("missing category")? = json!({"type":"process"});
    *descriptor.get_mut("identity").ok_or("missing identity")? = json!(WORKER);
    let operations = descriptor
        .get_mut("operations")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or("missing operations")?;
    let operation = operations
        .remove("model.generate")
        .ok_or("missing operation")?;
    operations.insert("workspace.execute".into(), operation);
    let document = super::CapabilityDescriptorDocument::from_json(&serde_json::to_vec(&value)?)?;
    Ok(super::DeterministicExecutor::new(document.body().clone()))
}

fn request(
    key: &str,
    project: &ProjectRecord,
    workflow: Option<&WorkflowId>,
) -> TestResult<ProjectOperation> {
    Ok(ProjectOperation {
        actor: actor()?.actor().clone(),
        key: key.to_owned(),
        canonical_request: serde_json::to_vec(&serde_json::json!({
            "operation": key, "project":project, "workflow":workflow,
        }))?,
        project: project.clone(),
        workflow: workflow.cloned(),
    })
}

fn register(fixture: &Fixture, root: &Path) -> TestResult<ProjectRecord> {
    register_environment(fixture, root, ProjectEnvironment::Host)
}

fn register_environment(
    fixture: &Fixture,
    root: &Path,
    environment: ProjectEnvironment,
) -> TestResult<ProjectRecord> {
    register_settings(
        fixture,
        root,
        ProjectSettings {
            environment,
            allow_changes: true,
            tool_assistant: None,
        },
    )
}

fn register_settings(
    fixture: &Fixture,
    root: &Path,
    settings: ProjectSettings,
) -> TestResult<ProjectRecord> {
    let project = ProjectRecord {
        id: "project:future".into(),
        name: DaemonDisplayName::new("Follow-up work")?,
        generation: 1,
        folder: milkdrift_capability_host::capture_native_project_root(root, true)?,
        settings,
    };
    fixture.store.mutate_project(
        request("attach", &project, None)?,
        ProjectMutation::Attach(project.clone()),
    )?;
    Ok(project)
}

fn attach(fixture: &Fixture, root: &Path, workflow: &WorkflowId) -> TestResult<ProjectRecord> {
    let project = register(fixture, root)?;
    fixture.store.mutate_project(
        request("associate", &project, Some(workflow))?,
        ProjectMutation::Associate {
            id: project.id.clone(),
            expected_generation: 1,
            workflow: workflow.clone(),
        },
    )?;
    assert_eq!(
        fixture.store.project_for_workflow(workflow)?.as_ref(),
        Some(&project)
    );
    Ok(project)
}

fn project_grant(root: &Path) -> TestResult<FixtureGrant> {
    Ok(FixtureGrant {
        paths: vec![FilesystemScope::from_canonical_host_path(
            root,
            [AccessMode::Read, AccessMode::Write].into(),
        )?],
        ..Default::default()
    })
}

fn delegate_project(
    fixture: &Fixture,
    project: &ProjectRecord,
    automatic_repair: bool,
) -> TestResult<WorkflowId> {
    let mut definition = without_files(serde_json::from_value(json!({
        "title":"Plan","instructions":"Inspect the project and report.",
        "capability":super::CapabilityRequirement::new(super::OperationId::new("model.generate")?)
    }))?);
    definition.actions = Some(super::TaskActionPolicy {
        automatic_repair,
        require_project_check: false,
    });
    let mut request: WorkflowCreate = serde_json::from_value(json!({
        "project_id":project.id,"title":"Project plan",
        "tasks":[{"alias":"plan","definition":definition}]
    }))?;
    request.limits.tool_calls_per_task = 2;
    Ok(fixture
        .control
        .create(&actor()?, "delegate", request)?
        .workflow)
}

fn quoted_fixture(
    database: &Path,
    folder: &Path,
    duration_ms: u64,
    instance: &str,
) -> TestResult<Fixture> {
    Fixture::with_grant(
        database,
        super::Arc::new(super::SystemBoundaryClock),
        super::RedbStoreConfig::new(database),
        instance,
        FixtureGrant {
            duration_ms: Some(duration_ms),
            ..project_grant(&folder.canonicalize()?)?
        },
    )
}

fn quoted_plan(
    database: &Path,
    folder: &Path,
    duration_ms: u64,
    automatic_repair: bool,
) -> TestResult<(Fixture, WorkflowId, super::ExecutionDispatch)> {
    let root = folder.canonicalize()?;
    let fixture = quoted_fixture(database, &root, duration_ms, "quoted")?;
    let project = register(&fixture, &root)?;
    let workflow = delegate_project(&fixture, &project, automatic_repair)?;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing planner")?;
    assert!(dispatch.task_tools().is_empty());
    Ok((fixture, workflow, dispatch))
}

fn check_offer(
    dispatch: &super::ExecutionDispatch,
    limit: u64,
    choices: serde_json::Value,
) -> TestResult {
    let request = super::authoring::model_request(dispatch)?;
    let schema = request
        .body()
        .structured_output()
        .ok_or("missing plan")?
        .schema()
        .value();
    if limit == 0 {
        assert_eq!(schema.get("required"), Some(&json!(["question"])));
        assert!(schema.pointer("/properties/steps").is_none());
    } else {
        let steps = schema
            .pointer("/oneOf/0/properties/steps")
            .ok_or("missing steps")?;
        assert_eq!(steps.get("maxItems"), Some(&json!(limit)));
        assert_eq!(steps.pointer("/items/properties/use/enum"), Some(&choices));
    }
    Ok(())
}

#[test]
fn project_check_needs_a_writable_worker_and_cannot_pass_on_model_text() -> TestResult {
    let database = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let root = folder.path().canonicalize()?;
    let fixture = Fixture::with_grant(
        database.path(),
        super::Arc::new(super::SystemBoundaryClock),
        super::RedbStoreConfig::new(database.path()),
        "project-check",
        project_grant(&root)?,
    )?;
    let project = register_environment(
        &fixture,
        &root,
        ProjectEnvironment::Podman {
            capability: WORKER.into(),
            operation: "workspace.execute".into(),
            generation: 1,
        },
    )?;
    let mut checked: TaskDefinition = serde_json::from_value(json!({
        "title":"Verify the result", "instructions":"Run the supplied project check.",
        "capability":super::CapabilityRequirement::new(super::OperationId::new("model.generate")?)
    }))?;
    checked.execution = TaskExecution::Project {
        expected_generation: project.generation,
    };
    let ordinary = without_files(checked.clone());
    checked.outputs.insert(
        PROJECT_CHECK.into(),
        TaskOutputDeclaration {
            required: true,
            media_type: Some(PROJECT_CHECK_MEDIA.into()),
            max_bytes: PROJECT_CHECK_BYTES,
        },
    );
    let create = |worker: &TaskDefinition| -> TestResult<WorkflowCreate> {
        Ok(serde_json::from_value(json!({
            "title":"Verified work","project_id":project.id,
            "tasks":[{"alias":"ordinary","definition":ordinary},{"alias":"verify","definition":worker}]
        }))?)
    };
    for mode in [
        "optional",
        "wrong_media",
        "too_small",
        "planner",
        "extra_command",
        "no_access",
    ] {
        let mut bad = checked.clone();
        let output = bad.outputs.get_mut(PROJECT_CHECK).ok_or("missing output")?;
        match mode {
            "optional" => output.required = false,
            "wrong_media" => output.media_type = Some("text/plain".into()),
            "too_small" => output.max_bytes = PROJECT_CHECK_BYTES - 1,
            "planner" => {
                bad.actions = Some(super::TaskActionPolicy {
                    automatic_repair: false,
                    require_project_check: false,
                })
            }
            "extra_command" => {
                bad.outputs.insert(
                    super::ExecutionDispatch::SUCCESSFUL_COMMAND.into(),
                    TaskOutputDeclaration {
                        required: true,
                        media_type: Some("application/json".into()),
                        max_bytes: 128,
                    },
                );
            }
            _ => bad = without_files(bad),
        }
        let error = fixture
            .control
            .create(&actor()?, mode, create(&bad)?)
            .err()
            .ok_or("invalid check accepted")?;
        assert!(
            error.to_string().contains("Project checks require"),
            "{mode}: {error}"
        );
    }
    let receipt = fixture
        .control
        .create(&actor()?, "verified", create(&checked)?)?;
    let mut starts = fixture.runtime.tick(2)?;
    assert_eq!(starts.len(), 2);
    let position = starts
        .iter()
        .position(super::ExecutionDispatch::project_check)
        .ok_or("missing project check")?;
    let verify = starts.swap_remove(position);
    let ordinary = starts.pop().ok_or("missing ordinary worker")?;
    assert!(!ordinary.project_check());
    assert!(ordinary.task_tools().is_empty());
    assert!(matches!(verify.task_tools(), [TaskTool::Process { .. }]));
    let id = TaskId::new(verify.node().as_str())?;
    fixture.respond(ordinary, "Ordinary answer", None)?;
    // The test executor replaces the host that would normally claim this
    // project's pinned root before permitting a Podman task to enter.
    let owner = verify.attempt().as_str().to_owned();
    fixture.store.claim_native_paths(&NativePathClaim {
        owner: owner.clone(),
        roots: vec![project.folder],
    })?;
    fixture.respond(verify, "The project passed all checks.", None)?;
    fixture.store.release_native_paths(&owner)?;
    let record = fixture
        .runtime
        .workflow(&receipt.workflow)?
        .ok_or("missing workflow")?;
    let failed = record.tasks.get(&id).ok_or("missing task")?;
    assert_eq!(failed.state, milkdrift_runtime::TaskState::Failed);
    assert!(
        failed
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains(PROJECT_CHECK))
    );
    assert_eq!(record.state, milkdrift_runtime::WorkflowState::Blocked);
    Ok(())
}

#[test]
fn worker_estimate_requires_the_same_registered_folder_and_reviewed_version() -> TestResult {
    let database = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let fixture = Fixture::open(database.path())?;
    let project = register(&fixture, folder.path())?;
    let workflow = delegate_project(&fixture, &project, true)?;
    let record = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing workflow")?;
    let planner = &record
        .tasks
        .values()
        .next()
        .ok_or("missing planner")?
        .definition;
    let estimate = super::TaskControlService::planning_project(fixture.store.clone());
    let worker = estimate(&workflow, planner).ok_or("missing worker estimate")?;
    assert!(worker.actions.is_none() && planner.tools.is_empty());
    assert_eq!(worker.tools, [TaskTool::ReadFile, TaskTool::WriteFile]);
    for different_project in [false, true] {
        let mut other = planner.clone();
        let TaskExecution::Bound { binding } = &mut other.execution else {
            return Err("unbound planner".into());
        };
        if different_project {
            binding.project_id.push_str("-other");
        } else {
            binding.folder.identity.push_str("-other");
        }
        assert!(estimate(&workflow, &other).is_none());
    }
    change_settings(&fixture, project)?;
    assert!(estimate(&workflow, planner).is_none());
    Ok(())
}

#[test]
fn plan_counts_the_current_turn_and_prices_project_workers_with_their_own_tools() -> TestResult {
    // The planner needs one turn. A worker using the project can take three
    // turns, including one after each of its two allowed calls.
    for (duration, limit, choices) in [
        (1_000, 0, json!([])),
        (3_999, 2, json!(["answer"])),
        (4_000, 1, json!(["answer", "project"])),
        (6_999, 1, json!(["answer", "project"])),
        (7_000, 2, json!(["answer", "project"])),
    ] {
        let database = tempfile::tempdir()?;
        let folder = tempfile::tempdir()?;
        let (fixture, workflow, dispatch) =
            quoted_plan(database.path(), folder.path(), duration, false)?;
        check_offer(&dispatch, limit, choices)?;

        // Two answers would fit at 6,999 ms. The frozen schema nevertheless
        // permits only one step, even if the provider ignores that constraint.
        let mode = if duration == 6_999 {
            "answer"
        } else {
            "project"
        };
        let planner = TaskId::new(dispatch.node().as_str())?;
        fixture.respond(
            dispatch,
            "Plan",
            Some(json!({"steps":[
                {"after":[],"name":"inspect","use":mode,
                 "instructions":"Inspect the project.","done_when":"The result is known."},
                {"after":["inspect"],"name":"report","use":mode,
                 "instructions":"Save the result.","done_when":"A report is available."}
            ]})),
        )?;
        fixture.process()?;
        fixture.process()?;
        let record = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("missing workflow")?;
        let decision = record.admissions.get(&planner).ok_or("missing decision")?;
        assert_eq!(record.committed_allowance.duration_ms, Some(1_000));
        if duration != 7_000 {
            assert_eq!(
                decision.status,
                ModelAdmissionStatus::Rejected,
                "{decision:?}"
            );
            assert!(decision.aliases.is_empty() && !decision.repair_allowed);
            assert_eq!(record.tasks.len(), 1);
            assert!(fixture.runtime.tick(1)?.is_empty());
            continue;
        }
        assert_eq!(
            decision.status,
            ModelAdmissionStatus::Accepted,
            "{decision:?}"
        );
        assert_eq!(decision.aliases.len(), 2);
        for id in decision.aliases.values() {
            let worker = record.tasks.get(id).ok_or("worker missing")?;
            assert!(worker.definition.tools.contains(&TaskTool::WriteFile));
            assert!(worker.frozen.is_none());
        }
    }
    Ok(())
}

#[test]
fn retry_counts_prior_spending_and_redispatches_the_frozen_offer() -> TestResult {
    let database = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let (fixture, workflow, dispatch) = quoted_plan(database.path(), folder.path(), 7_000, true)?;
    check_offer(&dispatch, 2, json!(["answer", "project"]))?;
    fixture.respond(dispatch, "Rejected", Some(json!({"steps":[]})))?;
    fixture.process()?;
    fixture.process()?;
    let retry = fixture.runtime.tick(1)?.pop().ok_or("missing retry")?;
    check_offer(&retry, 1, json!(["answer", "project"]))?;
    drop(fixture);

    let fixture = quoted_fixture(database.path(), folder.path(), 7_000, "recovered")?;
    fixture.runtime.recover()?;
    let recovered = fixture.runtime.tick(1)?.pop().ok_or("missing redispatch")?;
    assert_eq!(recovered, retry);
    let planner = TaskId::new(recovered.node().as_str())?;
    fixture.respond(
        recovered,
        "Corrected",
        Some(json!({"steps":[
            {"after":[],"name":"inspect","use":"project",
             "instructions":"Inspect the project.","done_when":"The result is known."}
        ]})),
    )?;
    fixture.process()?;
    let record = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing workflow")?;
    let decision = record.admissions.get(&planner).ok_or("missing decision")?;
    assert_eq!(
        decision.status,
        ModelAdmissionStatus::Accepted,
        "{decision:?}"
    );
    assert_eq!(record.tasks.len(), 3);
    assert_eq!(record.committed_allowance.duration_ms, Some(2_000));
    Ok(())
}

#[test]
fn typed_workers_cannot_bypass_the_budget_or_trigger_a_format_retry() -> TestResult {
    let database = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let (fixture, workflow, dispatch) = quoted_plan(database.path(), folder.path(), 6_999, true)?;
    let planner = TaskId::new(dispatch.node().as_str())?;
    let mut definition: TaskDefinition = serde_json::from_value(json!({
        "title":"Inspect","instructions":"Inspect the project.",
        "capability":super::CapabilityRequirement::new(super::OperationId::new("model.generate")?)
    }))?;
    definition.execution = TaskExecution::Project {
        expected_generation: 1,
    };
    let batch = TaskBatch {
        expected_generation: fixture.generation(&workflow, &planner)?,
        changes: vec![
            TaskChange::Add {
                alias: TaskId::new("inspect")?,
                definition: definition.clone(),
            },
            TaskChange::Add {
                alias: TaskId::new("report")?,
                definition,
            },
        ],
    };
    fixture.respond(dispatch, "Plan", Some(serde_json::to_value(batch)?))?;
    fixture.process()?;
    fixture.process()?;
    let record = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing workflow")?;
    let decision = record.admissions.get(&planner).ok_or("missing decision")?;
    assert_eq!(
        decision.status,
        ModelAdmissionStatus::Rejected,
        "{decision:?}"
    );
    assert!(
        decision
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("duration")),
        "{decision:?}"
    );
    assert!(decision.aliases.is_empty() && !decision.repair_allowed);
    assert_eq!(record.tasks.len(), 1);
    assert_eq!(record.committed_allowance.duration_ms, Some(1_000));
    assert!(fixture.runtime.tick(1)?.is_empty());
    Ok(())
}

#[test]
fn plan_uses_reviewed_defaults_and_refuses_stale_or_unavailable_project_access() -> TestResult {
    for (mode, stale, authorized) in [
        ("project", false, true),
        ("project", true, true),
        ("project", false, false),
        ("check", false, true),
    ] {
        let database = tempfile::tempdir()?;
        let folder = tempfile::tempdir()?;
        let root = folder.path().canonicalize()?;
        let grant = if authorized {
            project_grant(&root)?
        } else {
            FixtureGrant::default()
        };
        let fixture = Fixture::with_grant(
            database.path(),
            super::Arc::new(super::SystemBoundaryClock),
            super::RedbStoreConfig::new(database.path()),
            "project-plan",
            grant,
        )?;
        let project = register(&fixture, &root)?;
        let workflow = delegate_project(&fixture, &project, true)?;
        let dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing planner")?;
        let request = super::authoring::model_request(&dispatch)?;
        let context = request
            .body()
            .messages()
            .last()
            .ok_or("missing planner instructions")?;
        let [milkdrift_model::ContentPart::Text { text }] = context.parts() else {
            return Err("missing project example".into());
        };
        let example: serde_json::Value =
            serde_json::from_str(text.lines().last().ok_or("missing example")?)?;
        assert_eq!(example.pointer("/steps/0/use"), Some(&json!("project")));
        assert_eq!(example.pointer("/steps/0/after"), Some(&json!([])));
        let first = example
            .pointer("/steps/0/name")
            .ok_or("missing step name")?;
        assert_eq!(example.pointer("/steps/1/after"), Some(&json!([first])));
        assert_eq!(example.pointer("/steps/1/use"), Some(&json!("check")));
        assert!(text.contains("original goal as owner_goal"));
        assert!(!text.contains("Repeat the owner"));
        assert!(text.contains("Never guess command syntax"));
        assert!(text.contains("only when the project provides a process tool"));
        assert!(!text.contains("expected_generation"));
        let schema = request
            .body()
            .structured_output()
            .ok_or("missing plan")?
            .schema()
            .value();
        assert_eq!(
            schema.pointer("/oneOf/0/properties/steps/items/properties/use/enum"),
            Some(&json!(["answer", "project", "check"]))
        );
        let planner = TaskId::new(dispatch.node().as_str())?;
        // The workflow and project already have different versions at start.
        assert_ne!(fixture.generation(&workflow, &planner)?, project.generation);
        fixture.respond(
            dispatch,
            "Plan",
            Some(json!({"steps":[
                {"after":[],"name":"inspect","use":mode,
                 "instructions":"Inspect the project.","done_when":"The result is known."},
                {"after":["inspect"],"name":"report","use":"answer",
                 "instructions":"Explain the result.","done_when":"A report is available."}
            ]})),
        )?;
        if stale {
            change_settings(&fixture, project.clone())?;
        }
        fixture.process()?;
        let record = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("missing workflow")?;
        let decision = record.admissions.get(&planner).ok_or("missing admission")?;
        if stale || !authorized || mode == "check" {
            assert_eq!(
                decision.status,
                ModelAdmissionStatus::Rejected,
                "{decision:?}"
            );
            assert!(!decision.repair_allowed);
            assert!(decision.aliases.is_empty());
            assert_eq!(record.tasks.len(), 1);
            assert_eq!(record.admitted_model_batches, 0);
            let reason = decision.reason.as_deref().ok_or("missing refusal")?;
            if stale {
                assert!(reason.contains("project generation"), "{reason}");
            } else if !authorized {
                assert!(reason.contains("Revoked"), "{reason}");
            } else {
                assert!(
                    reason.contains("process") || reason.contains("command"),
                    "{reason}"
                );
            }
            continue;
        }
        assert_eq!(
            decision.status,
            ModelAdmissionStatus::Accepted,
            "{decision:?}"
        );
        for (alias, access) in [
            ("inspect", TaskProjectAccess::Write),
            ("report", TaskProjectAccess::None),
        ] {
            let id = decision
                .aliases
                .get(&TaskId::new(alias)?)
                .ok_or("missing alias")?;
            let worker = record.tasks.get(id).ok_or("missing task")?;
            let binding = worker
                .definition
                .execution
                .binding()
                .ok_or("missing binding")?;
            assert_eq!(binding.project_id, project.id);
            assert_eq!(binding.generation, project.generation);
            assert_eq!(binding.access, access);
            if access == TaskProjectAccess::Write {
                assert!(binding.tools.contains(&TaskTool::WriteFile));
                assert_eq!(binding.scopes, std::slice::from_ref(&binding.folder));
            } else {
                assert!(binding.paths.is_empty() && binding.tools.is_empty());
            }
        }
    }
    Ok(())
}

fn change_settings(fixture: &Fixture, mut project: ProjectRecord) -> TestResult {
    project.generation = 2;
    project.settings.allow_changes = false;
    project.folder.write = false;
    fixture.store.mutate_project(
        request("settings", &project, None)?,
        ProjectMutation::Update {
            expected_generation: 1,
            project,
        },
    )?;
    Ok(())
}

fn without_files(mut definition: TaskDefinition) -> TaskDefinition {
    definition.actions = None;
    definition.execution = TaskExecution::Explicit {
        expected_generation: 1,
        settings: ProjectSettings {
            environment: ProjectEnvironment::Host,
            allow_changes: false,
            tool_assistant: None,
        },
        access: TaskProjectAccess::None,
        tools: Vec::new(),
    };
    definition
}

fn proposal(expected_generation: u64, definition: TaskDefinition) -> TestResult<TaskBatch> {
    Ok(TaskBatch {
        expected_generation,
        changes: vec![
            TaskChange::BindInput {
                name: "decision".into(),
                value: TaskInputValue::Text {
                    text: "atomic".into(),
                },
            },
            TaskChange::Add {
                alias: TaskId::new("next")?,
                definition,
            },
        ],
    })
}

#[test]
fn automatic_empty_access_matches_preview_and_replays_original_proposal_after_restart() -> TestResult
{
    let database = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let fixture = Fixture::open(database.path())?;
    let (workflow, planner, dispatch, original) = fixture.start(false)?;
    let project = attach(&fixture, folder.path(), &workflow)?;
    let definition = without_files(original.clone());
    let preview = fixture
        .control
        .preview_project(&actor()?, &project.id, definition.clone())?;
    let batch = proposal(fixture.generation(&workflow, &planner)?, definition)?;
    fixture.respond(dispatch, "Only text", Some(serde_json::to_value(&batch)?))?;
    fixture.process()?;
    let after = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("workflow absent")?;
    assert_eq!(
        after
            .tasks
            .get(&planner)
            .ok_or("planner absent")?
            .definition,
        original
    );
    let admission = after.admissions.get(&planner).ok_or("no decision")?;
    assert_eq!(
        admission.status,
        ModelAdmissionStatus::Accepted,
        "{:?}",
        admission.reason
    );
    let next = admission
        .aliases
        .get(&TaskId::new("next")?)
        .ok_or("child absent")?;
    let child = after.tasks.get(next).ok_or("child absent")?;
    assert_eq!(child.definition, preview);
    let binding = child
        .definition
        .execution
        .binding()
        .ok_or("binding absent")?;
    assert_eq!(binding.project_id, project.id);
    assert_eq!(binding.generation, 1);
    assert_eq!(binding.access, TaskProjectAccess::None);
    assert!(binding.tools.is_empty() && binding.paths.is_empty() && binding.scopes.is_empty());
    assert!(after.inputs.contains_key("decision"));
    let key = admission.receipt_key.as_deref().ok_or("receipt absent")?;
    let owner = actor()?;
    let receipt = fixture
        .store
        .workflow_receipt(owner.actor().as_str(), key)?
        .ok_or("receipt absent")?;
    change_settings(&fixture, project)?;
    drop(fixture);

    let fixture = Fixture::open(database.path())?;
    fixture.runtime.recover()?;
    fixture.process()?;
    let replay = fixture.runtime.admit_model_batch(
        owner.actor().as_str(),
        &workflow,
        &planner,
        batch.clone(),
        false,
    )?;
    assert_eq!(replay, receipt);
    let mut changed = batch;
    changed.changes.truncate(1);
    assert!(
        fixture
            .runtime
            .admit_model_batch(owner.actor().as_str(), &workflow, &planner, changed, false)
            .is_err()
    );
    let current = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("workflow absent")?;
    assert_eq!(current.admitted_model_batches, 1);
    assert_eq!(current.tasks.len(), 2);
    assert_eq!(current.admissions.get(&planner), Some(admission));
    assert_eq!(
        current.tasks.get(next).ok_or("child absent")?.definition,
        preview
    );
    Ok(())
}

#[test]
fn automatic_project_refusals_leave_the_planner_and_other_changes_untouched() -> TestResult {
    for (case, expected) in [
        ("stale", "project generation"),
        ("inherited", "Revoked"),
        ("forged", "accepted execution bindings"),
        ("escape", "escapes its registered project"),
        ("missing", "must explicitly use"),
    ] {
        let database = tempfile::tempdir()?;
        let folder = tempfile::tempdir()?;
        let fixture = Fixture::open(database.path())?;
        let (workflow, planner, dispatch, original) = fixture.start(true)?;
        let project = attach(&fixture, folder.path(), &workflow)?;
        let mut definition = without_files(original.clone());
        match case {
            "stale" => {}
            "inherited" => {
                definition.execution = TaskExecution::Project {
                    expected_generation: 1,
                }
            }
            "forged" => {
                // Even a genuine preview is not an accepted binding the planner may submit.
                definition = fixture
                    .control
                    .preview_project(&actor()?, &project.id, definition)?;
            }
            "escape" => {
                definition.execution = TaskExecution::Explicit {
                    expected_generation: 1,
                    settings: project.settings.clone(),
                    access: TaskProjectAccess::Read,
                    tools: vec![TaskTool::ReadFile],
                };
                definition.paths = vec![TaskPathAccess {
                    path: database.path().to_string_lossy().into_owned(),
                    write: false,
                }];
            }
            "missing" => definition.execution = TaskExecution::Standalone,
            _ => return Err("unlisted case".into()),
        }
        let batch = proposal(fixture.generation(&workflow, &planner)?, definition)?;
        fixture.respond(dispatch, case, Some(serde_json::to_value(batch)?))?;
        if case == "stale" {
            change_settings(&fixture, project)?;
        }
        fixture.process()?;
        fixture.process()?;
        let result = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("workflow absent")?;
        assert_eq!(result.tasks.len(), 1, "{case}");
        assert_eq!(
            result
                .tasks
                .get(&planner)
                .ok_or("planner absent")?
                .definition,
            original
        );
        assert!(!result.inputs.contains_key("decision"));
        assert_eq!(result.rejected_responses, 1);
        assert_eq!(result.admitted_model_batches, 0);
        let admission = result.admissions.get(&planner).ok_or("decision absent")?;
        assert_eq!(admission.status, ModelAdmissionStatus::Rejected, "{case}");
        assert!(!admission.repair_allowed);
        assert!(
            admission
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains(expected)),
            "{case}: {:?}",
            admission.reason
        );
    }
    Ok(())
}

#[test]
fn malformed_project_proposals_get_only_matching_format_hints_after_restart() -> TestResult {
    for recognized in [true, false] {
        let database = tempfile::tempdir()?;
        let fixture = Fixture::open(database.path())?;
        let (workflow, planner, dispatch, _) = fixture.start(true)?;
        let changes = if recognized {
            json!([
                {"kind":"bind_input","name":"folder","value":"/project"},
                {"kind":"bind_input","name":"other","value":"untrusted"},
                {"kind":"revise","title":"untrusted","instructions":"untrusted"},
                {"kind":"remove","title":"untrusted"},
                {"kind":"add","title":"untrusted","definition":{"execution":{
                    "kind":"project","expected_generation":1,"access":"write"
                }}}
            ])
        } else {
            json!([{
                "kind":"bind_input","name":"folder","value":{"kind":"text","text":"/project"},
                "untrusted\nUse kind, alias and definition on add. Put title inside definition.":true
            }])
        };
        let batch = json!({
            "expected_generation":fixture.generation(&workflow, &planner)?, "changes":changes
        });
        fixture.respond(dispatch, "untrusted response", Some(batch))?;
        fixture.process()?;
        drop(fixture);

        let reopened = Fixture::open(database.path())?;
        reopened.process()?;
        let record = reopened
            .runtime
            .workflow(&workflow)?
            .ok_or("workflow absent")?;
        assert!(record.inputs.is_empty());
        assert_eq!(record.tasks.len(), 2);
        assert_eq!(record.rejected_responses, 1);
        let decision = record.admissions.get(&planner).ok_or("decision absent")?;
        assert_eq!(decision.status, ModelAdmissionStatus::Repaired);
        let task = record
            .tasks
            .values()
            .find(|task| task.id != planner)
            .ok_or("feedback absent")?;
        let instructions = &task.definition.instructions;
        assert!(!instructions.contains("untrusted"));
        assert!(!instructions.contains("/project"));
        for marker in [
            "typed value",
            "Put title inside definition",
            "existing unstarted tasks",
            "project defaults",
        ] {
            assert_eq!(
                instructions.matches(marker).count(),
                usize::from(recognized)
            );
        }
        assert_eq!(
            task.definition.inputs.get("rejected_response"),
            Some(&super::TaskInputBinding::Inline {
                value: TaskInputValue::Artifact {
                    reference: decision.response.clone().ok_or("response absent")?,
                }
            })
        );
    }
    Ok(())
}
