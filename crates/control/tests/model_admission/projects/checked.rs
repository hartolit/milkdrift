//! A single checked goal stays checked across format feedback and project edits.
use super::{
    Fixture, FixtureGrant, ModelAdmissionStatus, ProjectEnvironment, ProjectRecord, TaskBatch,
    TaskChange, TaskDefinition, TaskExecution, TaskId, TaskInputValue, TaskOutputDeclaration,
    TaskProjectAccess, TestResult, WORKER, WorkflowCreate, actor, change_settings, project_grant,
    quoted_fixture, register_environment, without_files,
};
use crate::{CapabilityRequirement, ExecutionDispatch, OperationId, TaskInputBinding, authoring};
use milkdrift_capability::{InvocationValueReference, PROJECT_CHECK};
use milkdrift_persistence::{NativePathClaim, NativePathClaimStore, WorkflowReader};
use milkdrift_runtime::{TaskState, WorkflowState};
use serde_json::{Value, json};
use std::{path::Path, sync::atomic::Ordering};

#[path = "checked/assistant.rs"]
mod assistant;
#[path = "checked/runtime.rs"]
mod runtime;

const GOAL: &str = "Repair totals. Preserve the existing command line.";

fn podman() -> ProjectEnvironment {
    ProjectEnvironment::Podman {
        capability: WORKER.into(),
        operation: "workspace.execute".into(),
        generation: 1,
    }
}

fn checked_fixture(database: &Path, root: &Path) -> TestResult<(Fixture, ProjectRecord)> {
    let fixture = quoted_fixture(database, root, 90_000, "checked")?;
    let project = register_environment(&fixture, &root.canonicalize()?, podman())?;
    Ok((fixture, project))
}

fn planner() -> TestResult<TaskDefinition> {
    let mut definition = without_files(serde_json::from_value(json!({
        "title":"Plan", "instructions":GOAL,
        "capability":CapabilityRequirement::new(OperationId::new("model.generate")?)
    }))?);
    definition.actions = Some(crate::TaskActionPolicy {
        automatic_repair: true,
        require_project_check: true,
    });
    Ok(definition)
}

fn create(project: &ProjectRecord, definition: &TaskDefinition) -> TestResult<WorkflowCreate> {
    let mut request: WorkflowCreate = serde_json::from_value(json!({
        "project_id":project.id, "title":"Verify totals",
        "tasks":[{"alias":"plan","definition":definition}]
    }))?;
    request.limits.tool_calls_per_task = 2;
    Ok(request)
}

fn next(fixture: &Fixture) -> TestResult<ExecutionDispatch> {
    fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or_else(|| "missing work".into())
}

fn step(name: &str, access: &str, after: &[&str]) -> Value {
    json!({"name":name, "after":after, "use":access,
        "instructions":"Follow the original request.", "done_when":"The totals match."})
}

#[test]
fn preview_and_start_check_the_future_worker_even_if_the_planner_has_no_tools() -> TestResult {
    for mode in ["host", "read_only", "denied", "no_tools", "project"] {
        let database = tempfile::tempdir()?;
        let folder = tempfile::tempdir()?;
        let root = folder.path().canonicalize()?;
        let grant = if mode == "denied" {
            FixtureGrant::default()
        } else {
            project_grant(&root)?
        };
        let fixture = Fixture::with_grant(
            database.path(),
            crate::Arc::new(crate::SystemBoundaryClock),
            crate::RedbStoreConfig::new(database.path()),
            "preview",
            grant,
        )?;
        let environment = if mode == "host" {
            ProjectEnvironment::Host
        } else {
            podman()
        };
        let project = register_environment(&fixture, &root, environment)?;
        let mut definition = planner()?;
        if mode == "project" {
            definition.execution = TaskExecution::Project {
                expected_generation: 1,
            };
        } else if mode == "read_only" {
            change_settings(&fixture, project.clone())?;
            if let TaskExecution::Explicit {
                expected_generation,
                ..
            } = &mut definition.execution
            {
                *expected_generation = 2;
            }
        }
        let preview = fixture
            .control
            .preview_project(&actor()?, &project.id, definition.clone());
        let start = fixture
            .control
            .create(&actor()?, mode, create(&project, &definition)?);
        if matches!(mode, "project" | "no_tools") {
            let planner = preview?;
            assert!(planner.requires_final_project_check());
            assert!(!planner.outputs.contains_key(PROJECT_CHECK));
            assert_eq!(planner.tools.is_empty(), mode == "no_tools");
            start?;
            let dispatch = next(&fixture)?;
            assert!(!dispatch.project_check());
            assert_eq!(dispatch.task_tools().is_empty(), mode == "no_tools");
            let request = authoring::model_request(&dispatch)?;
            let schema = request
                .body()
                .structured_output()
                .ok_or("missing planner format")?
                .schema()
                .value();
            assert_eq!(
                schema.pointer("/oneOf/0/properties/steps/items/properties/use/enum"),
                Some(&json!(["answer", "project", "check"]))
            );
            continue;
        }
        let reason = if mode == "denied" {
            "Revoked"
        } else {
            "Project checks require"
        };
        for error in [preview.err(), start.err()] {
            let message = error.ok_or("invalid checked plan accepted")?.to_string();
            assert!(message.contains(reason), "{mode}: {message}");
        }
        assert!(fixture.runtime.tick(1)?.is_empty());
    }
    Ok(())
}

#[test]
fn plan_cannot_spend_the_only_affordable_check_on_a_report() -> TestResult {
    // The fixture charges one second for planning and three per worker
    // with project tools. A text report by itself would fit in every case.
    for (duration, count, modes) in [
        (3_999, 0, json!([])),
        (4_000, 1, json!(["project", "check"])),
        (7_000, 2, json!(["answer", "project", "check"])),
    ] {
        let database = tempfile::tempdir()?;
        let folder = tempfile::tempdir()?;
        let fixture = quoted_fixture(database.path(), folder.path(), duration, "check-cost")?;
        let project = register_environment(&fixture, &folder.path().canonicalize()?, podman())?;
        fixture
            .control
            .create(&actor()?, "checked", create(&project, &planner()?)?)?;
        super::check_offer(&next(&fixture)?, count, modes)?;
    }
    Ok(())
}

#[test]
fn supplied_goals_and_optional_planners_fail_before_start() -> TestResult {
    let database = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let (fixture, project) = checked_fixture(database.path(), folder.path())?;
    let mut supplied = planner()?;
    supplied.inputs.insert(
        "owner_goal".into(),
        TaskInputBinding::Inline {
            value: TaskInputValue::Text {
                text: "Substitute goal".into(),
            },
        },
    );
    let mut optional = planner()?;
    optional.required = false;
    let mut other_access = planner()?;
    if let TaskExecution::Explicit { access, .. } = &mut other_access.execution {
        *access = TaskProjectAccess::Read;
    }
    for (mode, definition) in [
        ("supplied", supplied),
        ("optional", optional),
        ("other", other_access),
    ] {
        assert!(
            fixture
                .control
                .preview_project(&actor()?, &project.id, definition.clone())
                .is_err(),
            "{mode}"
        );
        assert!(
            fixture
                .control
                .create(&actor()?, mode, create(&project, &definition)?)
                .is_err(),
            "{mode}"
        );
    }
    assert!(fixture.runtime.tick(1)?.is_empty());
    Ok(())
}

#[test]
fn previews_do_not_offer_review_or_method_changes_to_a_checked_plan() -> TestResult {
    use milkdrift_persistence::method::{MethodCatalog, MethodUse};

    for checked in [false, true] {
        let database = tempfile::tempdir()?;
        let folder = tempfile::tempdir()?;
        let (fixture, project) = checked_fixture(database.path(), folder.path())?;
        let owner = actor()?;
        let mut initial = planner()?;
        initial
            .actions
            .as_mut()
            .ok_or("missing policy")?
            .require_project_check = checked;
        let workflow = fixture
            .control
            .create(&owner, "preview", create(&project, &initial)?)?
            .workflow;
        let dispatch = next(&fixture)?;
        let before = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("missing workflow")?;
        let decision = crate::steering::enrollment(&dispatch);
        let review =
            fixture
                .control
                .preview_direction(&owner, &workflow, before.generation, &decision);
        if checked {
            let error = review.err().ok_or("offered incompatible review")?;
            assert!(error.to_string().contains("checked plan"), "{error}");
        } else {
            review?;
        }

        let selection = MethodUse {
            id: "use-report".into(),
            version: 1,
            workflow: workflow.clone(),
            actor: owner.actor().clone(),
            grant_digest: owner.authority().grant_digest().as_str().into(),
            purpose: "Report the totals".into(),
            method_id: "report".into(),
            automatic: false,
            reviewer: None,
            direction: 0,
            bindings: Default::default(),
            prerequisites: Default::default(),
            interface: String::new(),
            envelope: String::new(),
        };
        let selected = dispatch.resolution();
        for embedded in [false, true] {
            let mut worker = planner()?;
            if !embedded {
                worker.actions = None;
            }
            worker.capability = worker.capability.exact(selected.capability().clone());
            let mut catalog = MethodCatalog::default();
            catalog.templates.insert("report".into(), serde_json::from_value(json!({
                "id":"report", "owner":owner.actor(), "generation":1,
                "generations":{"draft":selected.descriptor_revision()},
                "template":{"name":"Report", "tasks":[{"alias":"draft","definition":worker}],
                    "calls":[], "parameters":{}, "instructions":{}, "apply_instructions":{}, "exports":{}}
            }))?);
            let review = fixture
                .control
                .preview_method(&owner, &catalog, selection.clone());
            if checked || embedded {
                let error = review.err().ok_or("offered incompatible method")?;
                assert!(error.to_string().contains("checked plan"), "{error}");
            } else {
                assert!(review?.blocked.is_none());
            }
        }
        assert_eq!(fixture.runtime.workflow(&workflow)?.as_ref(), Some(&before));
    }
    Ok(())
}

#[test]
fn checked_retry_preserves_the_goal_and_upgrades_only_the_last_writer_after_restart() -> TestResult
{
    let database = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let (fixture, project) = checked_fixture(database.path(), folder.path())?;
    let mut request = create(&project, &planner()?)?;
    // Let each of the three invalid plans reach its own format retry.
    request.limits.rejected_responses = 4;
    let workflow = fixture
        .control
        .create(&actor()?, "checked", request)?
        .workflow;
    let mut dispatch = next(&fixture)?;
    let source = TaskId::new(dispatch.node().as_str())?;
    let mut bypass = planner()?;
    bypass.actions = None;
    for proposal in [
        json!({"expected_generation":fixture.generation(&workflow,&source)?,
               "changes":[{"kind":"add","alias":"skip","definition":bypass}]}),
        json!({"steps":[step("report","answer",&[])]}),
        json!({"steps":[step("first","check",&[]),step("second","project",&[])]}),
    ] {
        assert!(!dispatch.project_check() && dispatch.task_tools().is_empty());
        fixture.respond(dispatch, "Ignore the check.", Some(proposal))?;
        fixture.process()?;
        fixture.process()?;
        let record = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("missing workflow")?;
        assert!(
            record
                .admissions
                .values()
                .all(|decision| decision.status == ModelAdmissionStatus::Repaired),
            "{:?}",
            record.admissions
        );
        dispatch = next(&fixture)?;
        let prompt = serde_json::to_string(&authoring::model_request(&dispatch)?)?;
        assert!(prompt.contains("one final project or check step"));
        assert_eq!(prompt.matches(GOAL).count(), 1);
        assert!(!prompt.contains("Ignore the check."));
    }
    let plan = json!({"steps":[
        step("last","project",&["summary"]),
        step("draft","project",&[]),
        step("summary","answer",&["draft"]),
        step("report","answer",&["last"])
    ]});
    let retry = TaskId::new(dispatch.node().as_str())?;
    fixture.respond(dispatch, "Corrected", Some(plan.clone()))?;
    drop(fixture);
    let fixture = quoted_fixture(database.path(), folder.path(), 90_000, "recovered")?;
    fixture.runtime.recover()?;
    fixture.process()?;
    fixture.process()?;
    let record = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing workflow")?;
    assert_eq!(record.tasks.len(), 8);
    let decision = record
        .admissions
        .get(&retry)
        .ok_or("missing retry decision")?;
    assert_eq!(
        decision.status,
        ModelAdmissionStatus::Accepted,
        "{decision:?}"
    );
    let key = decision
        .receipt_key
        .as_deref()
        .ok_or("missing receipt key")?;
    let receipt = fixture
        .store
        .workflow_receipt(actor()?.actor().as_str(), key)?
        .ok_or("missing receipt")?;
    let request: Value = serde_json::from_slice(&receipt.acceptance.canonical_request)?;
    assert_eq!(request.get("batch"), Some(&plan));
    for (name, id) in &decision.aliases {
        let worker = &record.tasks.get(id).ok_or("missing worker")?.definition;
        assert_eq!(
            worker.inputs.get("owner_goal"),
            Some(&TaskInputBinding::Inline {
                value: TaskInputValue::Text { text: GOAL.into() }
            })
        );
        let binding = worker
            .execution
            .binding()
            .ok_or("missing project binding")?;
        assert_eq!(binding.project_id, project.id);
        assert_eq!(binding.generation, project.generation);
        let expected = if matches!(name.as_str(), "draft" | "last") {
            TaskProjectAccess::Write
        } else {
            TaskProjectAccess::None
        };
        assert_eq!(binding.access, expected);
        assert_eq!(
            worker.outputs.contains_key(PROJECT_CHECK),
            name.as_str() == "last"
        );
    }
    let id = decision
        .aliases
        .get(&TaskId::new("last")?)
        .ok_or("missing last worker")?;
    let page = fixture
        .runtime
        .task_window(&workflow, milkdrift_runtime::TaskSelection::One(id))?
        .ok_or("missing worker page")?;
    assert!(page.require_project_check);
    assert!(page.tasks.contains_key(id) && !page.tasks.contains_key(&source));
    let worker = record.tasks.get(id).ok_or("missing worker")?;
    for key in ["lose-output", "lose-dependency"] {
        let mut definition = worker.definition.clone();
        if key == "lose-output" {
            definition.outputs.remove(PROJECT_CHECK);
        } else {
            definition.dependencies.clear();
            definition.dependency_predicates.clear();
            definition.inputs.remove("summary");
        }
        let edit = TaskBatch {
            expected_generation: record.generation,
            changes: vec![TaskChange::Revise {
                task: id.clone(),
                expected_version: worker.version,
                definition,
            }],
        };
        let error = fixture
            .control
            .edit(&actor()?, key, &workflow, edit)
            .err()
            .ok_or("accepted an edit bypassing verification")?;
        assert!(error.to_string().contains("checked plan"), "{key}: {error}");
    }
    assert_eq!(fixture.runtime.workflow(&workflow)?.as_ref(), Some(&record));
    Ok(())
}

#[test]
fn brief_project_handoffs_preserve_requested_detail_and_the_original_goal() -> TestResult {
    let database = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let (fixture, project) = checked_fixture(database.path(), folder.path())?;
    fixture
        .control
        .create(&actor()?, "checked", create(&project, &planner()?)?)?;
    let planner = next(&fixture)?;
    let detail = "Include every diagnostic with its file and line.";
    let mut inspect = step("inspect", "project", &[]);
    *inspect
        .get_mut("instructions")
        .ok_or("missing instructions")? = json!(detail);
    fixture.respond(
        planner,
        "Plan",
        Some(json!({"steps":[step("fix","check",&["inspect"]), inspect]})),
    )?;
    fixture.process()?;
    let inspect = next(&fixture)?;
    let prompt = serde_json::to_string(&authoring::model_request(&inspect)?)?;
    assert!(prompt.contains(detail));
    assert!(prompt.contains("Keep required detail."));
    assert_eq!(prompt.matches(GOAL).count(), 1);
    let owner = inspect.attempt().as_str().to_owned();
    fixture.store.claim_native_paths(&NativePathClaim {
        owner: owner.clone(),
        roots: vec![project.folder],
    })?;
    fixture.executor.publish_text.store(true, Ordering::SeqCst);
    let report = "totals.rs:42 incorrect sum\n".repeat(256);
    fixture.respond(inspect, &report, None)?;
    fixture.store.release_native_paths(&owner)?;
    let fix = next(&fixture)?;
    assert!(fix.project_check());
    let prompt = serde_json::to_string(&authoring::model_request(&fix)?)?;
    assert!(prompt.contains("Report the observed result."));
    assert!(!prompt.contains("Keep required detail."));
    assert_eq!(prompt.matches(GOAL).count(), 1);
    let handoff = fix
        .request()
        .inputs()
        .iter()
        .find(|input| input.name() == "inspect")
        .ok_or("missing inspection report")?;
    let InvocationValueReference::Artifact { reference } = handoff.value() else {
        return Err("expected the original report artifact".into());
    };
    assert_eq!(
        reference.digest(),
        blake3::hash(report.as_bytes()).to_hex().as_str()
    );
    Ok(())
}

#[test]
fn a_checked_step_needs_the_installed_result_even_when_the_model_claims_success() -> TestResult {
    for passed in [false, true] {
        let database = tempfile::tempdir()?;
        let folder = tempfile::tempdir()?;
        let (fixture, project) = checked_fixture(database.path(), folder.path())?;
        let workflow = fixture
            .control
            .create(&actor()?, "checked", create(&project, &planner()?)?)?
            .workflow;
        let dispatch = next(&fixture)?;
        fixture.respond(
            dispatch,
            "Plan",
            Some(json!({"steps":[step("fix","check",&[])]})),
        )?;
        fixture.process()?;
        let worker = next(&fixture)?;
        assert!(worker.project_check());
        let id = TaskId::new(worker.node().as_str())?;
        let owner = worker.attempt().as_str().to_owned();
        fixture.store.claim_native_paths(&NativePathClaim {
            owner: owner.clone(),
            roots: vec![project.folder],
        })?;
        fixture.executor.publish_text.store(true, Ordering::SeqCst);
        fixture
            .executor
            .publish_check
            .store(passed, Ordering::SeqCst);
        fixture.respond(worker, "All checks passed.", None)?;
        fixture.store.release_native_paths(&owner)?;
        let record = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("missing workflow")?;
        let task = record.tasks.get(&id).ok_or("missing worker")?;
        assert_eq!(
            task.definition.outputs.get(PROJECT_CHECK),
            Some(&TaskOutputDeclaration::project_check())
        );
        assert!(
            !task
                .definition
                .outputs
                .contains_key(ExecutionDispatch::SUCCESSFUL_COMMAND)
        );
        if passed {
            assert_eq!(task.state, TaskState::Completed);
            assert!(
                task.result
                    .as_ref()
                    .is_some_and(|result| result.outputs.contains_key(PROJECT_CHECK))
            );
            assert_eq!(record.state, WorkflowState::Completed);
        } else {
            assert_eq!(task.state, TaskState::Failed);
            assert!(
                task.reason
                    .as_deref()
                    .is_some_and(|reason| reason.contains(PROJECT_CHECK))
            );
            assert_eq!(record.state, WorkflowState::Blocked);
        }
    }
    Ok(())
}

#[test]
fn questions_wait_and_stale_projects_cannot_trigger_format_repair() -> TestResult {
    for stale in [false, true] {
        let database = tempfile::tempdir()?;
        let folder = tempfile::tempdir()?;
        let (fixture, project) = checked_fixture(database.path(), folder.path())?;
        let workflow = fixture
            .control
            .create(&actor()?, "checked", create(&project, &planner()?)?)?
            .workflow;
        let dispatch = next(&fixture)?;
        let source = TaskId::new(dispatch.node().as_str())?;
        let question = "Which totals should I use?";
        let proposal = if stale {
            change_settings(&fixture, project)?;
            json!({"steps":[step("fix","project",&[])]})
        } else {
            json!({"question":question})
        };
        fixture.respond(dispatch, "Plan", Some(proposal))?;
        fixture.process()?;
        fixture.process()?;
        let record = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("missing workflow")?;
        let admission = record.admissions.get(&source).ok_or("missing decision")?;
        assert!(admission.aliases.is_empty() && !admission.repair_allowed);
        assert_eq!(record.tasks.len(), 1);
        assert_eq!(record.state, WorkflowState::Waiting);
        if stale {
            assert_eq!(admission.status, ModelAdmissionStatus::Rejected);
            assert!(
                admission
                    .reason
                    .as_deref()
                    .is_some_and(|reason| reason.contains("project generation"))
            );
        } else {
            assert_eq!(admission.status, ModelAdmissionStatus::Accepted);
            assert_eq!(
                record.pause.as_ref().map(|pause| pause.question.as_str()),
                Some(question)
            );
        }
    }
    Ok(())
}
