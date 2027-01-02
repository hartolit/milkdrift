//! A second model can supply a report without taking over the final project check.
use super::{
    Fixture, GOAL, ModelAdmissionStatus, NativePathClaim, NativePathClaimStore, TaskId,
    TaskProjectAccess, TestResult, actor, authoring, create, next, planner, podman, project_grant,
    step,
};
use crate::projects::{ASSISTANT, ProjectRecord, register_settings, request};
use milkdrift_authority::{AccessMode, FilesystemScope};
use milkdrift_blueprint::{ProjectEnvironment, ProjectSettings, ProjectToolAssistant, TaskTool};
use milkdrift_capability::InvocationValueReference;
use milkdrift_persistence::{ProjectMutation, ProjectStore};
use serde_json::{Value, json};
use std::{path::Path, sync::atomic::Ordering};

fn fixture(
    database: &Path,
    folder: &Path,
    generation: Option<u64>,
    read_grant: bool,
) -> TestResult<(Fixture, ProjectRecord)> {
    let root = folder.canonicalize()?;
    let mut grant = project_grant(&root)?;
    grant.duration_ms = Some(90_000);
    if read_grant {
        grant.paths.push(FilesystemScope::from_canonical_host_path(
            &root,
            [AccessMode::Read].into(),
        )?);
    }
    let fixture = Fixture::with_grant(
        database,
        crate::Arc::new(crate::SystemBoundaryClock),
        crate::RedbStoreConfig::new(database),
        "assistant",
        grant,
    )?;
    let project = register_settings(
        &fixture,
        &root,
        ProjectSettings {
            environment: podman(),
            allow_changes: true,
            tool_assistant: generation.map(|generation| ProjectToolAssistant {
                capability: ASSISTANT.into(),
                generation,
            }),
        },
    )?;
    Ok((fixture, project))
}

fn offered(dispatch: &crate::ExecutionDispatch) -> TestResult<bool> {
    let request = authoring::model_request(dispatch)?;
    Ok(request
        .body()
        .structured_output()
        .ok_or("missing planner format")?
        .schema()
        .value()
        .pointer("/oneOf/0/properties/steps/items/properties/use/enum")
        .and_then(Value::as_array)
        .ok_or("missing access choices")?
        .contains(&json!("inspect")))
}

#[test]
fn inspection_hands_a_read_only_report_to_the_primary_model() -> TestResult {
    for checked in [false, true] {
        let database = tempfile::tempdir()?;
        let folder = tempfile::tempdir()?;
        let (fixture, project) = fixture(database.path(), folder.path(), Some(3), true)?;
        let mut definition = planner()?;
        definition
            .actions
            .as_mut()
            .ok_or("missing policy")?
            .require_project_check = checked;
        fixture
            .control
            .create(&actor()?, "delegate", create(&project, &definition)?)?;
        let plan = next(&fixture)?;
        let primary = plan.request().capability().clone();
        assert_ne!(primary.as_str(), ASSISTANT);
        assert!(plan.task_tools().is_empty() && offered(&plan)?);
        let final_mode = if checked { "check" } else { "answer" };
        fixture.respond(
            plan,
            "Plan",
            Some(json!({"steps":[
                step("finish", final_mode, &["findings"]), step("findings", "inspect", &[])
            ]})),
        )?;
        fixture.process()?;
        let read = next(&fixture)?;
        assert_eq!(read.request().capability().as_str(), ASSISTANT);
        assert_eq!(read.resolution().descriptor_revision(), 3);
        assert_eq!(read.task_tools(), &[TaskTool::ReadFile]);
        assert!(!read.project_check());
        let binding = read.project_binding().ok_or("missing read scope")?;
        assert_eq!(binding.settings.environment, ProjectEnvironment::Host);
        assert_eq!(
            binding.settings.tool_assistant,
            project.settings.tool_assistant
        );
        assert!(!binding.settings.allow_changes);
        assert_eq!(binding.access, TaskProjectAccess::Read);
        assert_eq!(binding.scopes, std::slice::from_ref(&binding.folder));
        let prompt = serde_json::to_string(&authoring::model_request(&read)?)?;
        assert!(prompt.contains("read_file") && prompt.contains(&binding.folder.physical));
        assert_eq!(prompt.matches(GOAL).count(), 1);
        let owner = read.attempt().as_str().to_owned();
        let mut root = project.folder;
        root.write = false;
        fixture.store.claim_native_paths(&NativePathClaim {
            owner: owner.clone(),
            roots: vec![root],
        })?;
        fixture.executor.publish_text.store(true, Ordering::SeqCst);
        let report = "The sum skips the last line in totals.rs.";
        fixture.respond(read, report, None)?;
        fixture.store.release_native_paths(&owner)?;
        let finish = next(&fixture)?;
        assert_eq!(finish.request().capability(), &primary);
        assert_eq!(finish.project_check(), checked);
        if checked {
            assert!(matches!(finish.task_tools(), [TaskTool::Process { .. }]));
        } else {
            assert!(finish.task_tools().is_empty());
        }
        let handoff = finish
            .request()
            .inputs()
            .iter()
            .find(|input| input.name() == "findings")
            .ok_or("missing report")?;
        let InvocationValueReference::Artifact { reference } = handoff.value() else {
            return Err("missing original report artifact".into());
        };
        assert_eq!(
            reference.digest(),
            blake3::hash(report.as_bytes()).to_hex().as_str()
        );
    }
    Ok(())
}

#[test]
fn repaired_inspection_receives_the_goal_without_previous_responses() -> TestResult {
    let database = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let (fixture, project) = fixture(database.path(), folder.path(), Some(3), true)?;
    let mut request = create(&project, &planner()?)?;
    request.limits.rejected_responses = 3;
    fixture.control.create(&actor()?, "retry", request)?;
    let mut plan = next(&fixture)?;
    for proposal in [
        json!({"steps":[step("brief","answer",&[]), step("read","inspect",&["brief"]), step("verify","check",&["read"])]}),
        json!({"steps":[step("read","inspect",&[]), step("verify","check",&[])]}),
    ] {
        fixture.respond(plan, "Rejected notes", Some(proposal))?;
        fixture.process()?;
        fixture.process()?;
        plan = next(&fixture)?;
        assert!(offered(&plan)?);
        let prompt = serde_json::to_string(&authoring::model_request(&plan)?)?;
        assert!(prompt.contains("empty after list"));
    }
    fixture.respond(
        plan,
        "Revised notes",
        Some(json!({"steps":[
            step("read","inspect",&[]), step("verify","check",&["read"])
        ]})),
    )?;
    fixture.process()?;
    let read = next(&fixture)?;
    assert_eq!(read.request().capability().as_str(), ASSISTANT);
    let prompt = serde_json::to_string(&authoring::model_request(&read)?)?;
    assert_eq!(prompt.matches(GOAL).count(), 1);
    assert!(!prompt.contains("Rejected notes") && !prompt.contains("Revised notes"));
    assert!(!prompt.contains("Correct the plan"));
    Ok(())
}

#[test]
fn off_stale_denied_or_removed_assistants_cannot_be_substituted() -> TestResult {
    for (generation, read_grant, remove) in [
        (None, true, false),
        (Some(2), true, false),
        (Some(3), false, false),
        (Some(3), true, true),
    ] {
        let database = tempfile::tempdir()?;
        let folder = tempfile::tempdir()?;
        let (fixture, mut project) =
            fixture(database.path(), folder.path(), generation, read_grant)?;
        let mut definition = planner()?;
        definition
            .actions
            .as_mut()
            .ok_or("missing policy")?
            .automatic_repair = false;
        let workflow = fixture
            .control
            .create(&actor()?, "deny", create(&project, &definition)?)?
            .workflow;
        let plan = next(&fixture)?;
        let id = TaskId::new(plan.node().as_str())?;
        assert_eq!(offered(&plan)?, remove);
        fixture.respond(
            plan,
            "Plan",
            Some(json!({"steps":[
                step("read", "inspect", &[]), step("finish", "check", &["read"])
            ]})),
        )?;
        if remove {
            project.generation = 2;
            project.settings.tool_assistant = None;
            fixture.store.mutate_project(
                request("remove", &project, None)?,
                ProjectMutation::Update {
                    expected_generation: 1,
                    project,
                },
            )?;
        }
        fixture.process()?;
        let record = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("missing workflow")?;
        let decision = record.admissions.get(&id).ok_or("missing admission")?;
        assert_eq!(
            decision.status,
            ModelAdmissionStatus::Rejected,
            "{decision:?}"
        );
        assert!(decision.aliases.is_empty() && record.tasks.len() == 1);
        assert!(fixture.runtime.tick(1)?.is_empty());
    }
    Ok(())
}
