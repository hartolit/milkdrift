use super::*;
use crate::{
    DirectInputSelection,
    managed::worker_input_schema,
    model_loop::{files, task_with},
};
use milkdrift_blueprint::{
    ProjectEnvironment, ProjectSettings, TaskPathAccess, TaskProjectAccess, TaskProjectBinding,
    TaskProjectFolder,
};
use milkdrift_capability::{
    AdmissionConstraints, CancellationBehavior, CapabilityCategory, CapabilityId,
    CapabilityRequirement, DescriptorBuilder, ExecutionTrustClass, ExtensionKey,
    IdempotencyBehavior, InvocationId, Locality, OperationContract, OperationId,
    ResolvedCapabilitySnapshot, SideEffectClass, StreamingMode, managed::MANAGED_BINDING_EXTENSION,
};
use milkdrift_model::{ContentPart, MessageRole, ModelTaskRequest};
use std::collections::BTreeSet;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct Catalog {
    parent: InvocationRequest,
    context: AdapterExecutionContext,
    definitions: Vec<ToolDefinition>,
    process: ProcessTool,
}

// Test the handoff after resolution. The registry tests separately exercise
// the physical project claim, including a changed worker generation.
fn catalog(
    approved: bool,
    access: Option<TaskProjectAccess>,
    checked: bool,
) -> TestResult<Catalog> {
    let parent = InvocationRequest::new(
        InvocationId::new("model-turn")?,
        CapabilityId::new("provider")?,
        OperationId::new("model.generate")?,
        None,
        None,
        vec![],
        BTreeMap::new(),
    )?;
    let worker = CapabilityId::new(if access.is_some() {
        "managed.build.worker"
    } else {
        "configured"
    })?;
    let operation = OperationId::new("workspace.execute")?;
    let schema = worker_input_schema(approved)?;
    let contract = OperationContract::new(
        schema.clone(),
        schema,
        BTreeSet::from([StreamingMode::None]),
        CancellationBehavior::BestEffort,
        IdempotencyBehavior::Unsupported,
        SideEffectClass::Unknown,
        BTreeMap::new(),
    )?;
    let mut descriptor = DescriptorBuilder::new(
        worker.clone(),
        7,
        CapabilityCategory::Process,
        AdmissionConstraints::new(1, 0)?,
        Locality::Local,
    )
    .execution_trust(ExecutionTrustClass::SandboxedProcess)
    .operations(BTreeMap::from([(operation.clone(), contract)]));
    if access.is_some() {
        descriptor = descriptor.extensions(BTreeMap::from([(
            ExtensionKey::new(MANAGED_BINDING_EXTENSION)?,
            BoundedJson::new(json!({
                "installation":"build","generation":7,"recipe_digest":format!("b3_{}", "1".repeat(64)),
                "resources":[{"resource":"working","mutation":true}]
            }))?,
        )]));
    }
    let descriptor = descriptor.build()?;
    let mut context = AdapterExecutionContext::direct(DirectInputSelection::new(&parent, 1024)?);
    context.task_tools = vec![TaskTool::Process {
        capability: CapabilityRequirement::new(operation.clone()).exact(worker.clone()),
    }];
    context.maximum_tool_calls = 2;
    context.project_check = checked;
    if let Some(access) = access {
        let folder = TaskProjectFolder {
            requested: "/source".into(),
            physical: "/source".into(),
            identity: "project".into(),
        };
        let write = access == TaskProjectAccess::Write;
        let binding = TaskProjectBinding {
            project_id: "project:build".into(),
            generation: 1,
            paths: vec![TaskPathAccess {
                path: folder.requested.clone(),
                write,
            }],
            scopes: vec![folder.clone()],
            folder,
            settings: ProjectSettings {
                tool_assistant: None,
                environment: ProjectEnvironment::Podman {
                    capability: worker.to_string(),
                    operation: operation.to_string(),
                    generation: 7,
                },
                allow_changes: write,
            },
            access,
            tools: context.task_tools.clone(),
        };
        crate::native_paths::validate_podman_project(&binding, &descriptor, &operation)?;
        context = context.with_project_binding_for_test(binding);
    }
    let snapshot = ResolvedCapabilitySnapshot::from_descriptor(&descriptor, &operation)?;
    let mut definitions = Vec::new();
    let process = ProcessTool::prepare(
        0,
        &context,
        ResolvedCapability::new(descriptor, snapshot)?,
        InvocationAdmissionEnvelope::not_applicable(),
        &mut definitions,
    )?;
    Ok(Catalog {
        parent,
        context,
        definitions,
        process,
    })
}

fn call(name: &str, args: Value) -> TestResult<ToolCall> {
    Ok(ToolCall::new("tool-call", name, BoundedJson::new(args)?)?)
}

#[test]
fn build_uses_the_same_worker_and_call_limit_but_a_read_only_source() -> TestResult {
    for access in [TaskProjectAccess::Read, TaskProjectAccess::Write] {
        let Catalog {
            parent,
            context,
            definitions,
            process,
        } = catalog(true, Some(access), false)?;
        let [ordinary, build] = definitions.as_slice() else {
            return Err("expected ordinary and temporary actions".into());
        };
        assert_eq!(ordinary.name(), "process_0");
        assert!(
            ordinary
                .description()
                .contains("Total calls across all tools: 2")
        );
        assert!(
            !ordinary
                .input_schema()
                .value()
                .to_string()
                .contains("temporary")
        );
        assert_eq!(build.name(), "build_0");
        assert_eq!(
            build.input_schema().value(),
            &json!({
                "type":"object","required":["argv"],"additionalProperties":false,
                "properties":{"argv":{"type":"array","minItems":1,"items":{"type":"string"}}}
            })
        );
        let argv = json!([
            "/usr/bin/printf",
            "%s",
            "temporary",
            "stdout_artifact",
            "$*"
        ]);
        let build_call = call(build.name(), json!({"argv":argv}))?;
        let usual_call = call(ordinary.name(), json!({"inputs":{"command":{"argv":argv}}}))?;
        let tools = [process];
        for (number, selected, expected) in [
            (1, &usual_call, json!({"argv":argv})),
            (2, &build_call, json!({"argv":argv,"temporary":true})),
        ] {
            let (tool, request) = select(&tools, &parent, number, selected)?;
            assert_eq!(tool.index, 0);
            assert_eq!(request.capability().as_str(), "managed.build.worker");
            assert_eq!(request.operation().as_str(), "workspace.execute");
            assert_eq!(
                request.invocation(),
                &milkdrift_persistence::managed::task_tool_invocation(parent.invocation(), number)?
            );
            let [input] = request.inputs() else {
                return Err("expected one command".into());
            };
            assert_eq!(input.name(), "command");
            assert_eq!(
                input.value(),
                &InvocationValueReference::Inline {
                    value: BoundedJson::new(expected)?
                }
            );
        }
        assert_eq!(build_call.arguments().value(), &json!({"argv":argv}));
        let goal = Message::new(
            MessageRole::User,
            vec![ContentPart::Text {
                text: "Run tests".into(),
            }],
            None,
        )?;
        let task = ModelTaskRequest::new(
            vec![goal],
            vec![],
            None,
            None,
            1024,
            false,
            Default::default(),
        )?;
        for (remaining, available) in [(1, 2), (0, 0)] {
            let turn = task_with(
                &task,
                task.messages().to_vec(),
                &definitions,
                remaining,
                &context,
            )?;
            assert_eq!(turn.tools().len(), available);
        }
    }
    Ok(())
}

#[test]
fn build_requires_an_attached_approved_worker_and_an_ordinary_task() -> TestResult {
    for (approved, access, checked) in [
        (false, Some(TaskProjectAccess::Write), false),
        (true, None, false),
        (true, Some(TaskProjectAccess::Write), true),
    ] {
        let Catalog {
            parent,
            definitions,
            process,
            ..
        } = catalog(approved, access, checked)?;
        assert!(!definitions.iter().any(|tool| tool.name() == "build_0"));
        let build = call("build_0", json!({"argv":["/usr/bin/true"]}))?;
        assert!(select(&[process], &parent, 1, &build).is_err());
    }
    Ok(())
}

#[test]
fn a_mixed_catalog_keeps_the_declared_process_index_without_adding_a_build() -> TestResult {
    let Catalog {
        parent,
        mut context,
        process,
        ..
    } = catalog(true, None, false)?;
    context.task_tools.insert(0, TaskTool::ReadFile);
    let mut definitions = vec![files::definition(&TaskTool::ReadFile)?];
    let tools = [ProcessTool::prepare(
        1,
        &context,
        process.resolved,
        process.maximum,
        &mut definitions,
    )?];
    let [file, ordinary] = definitions.as_slice() else {
        return Err("unexpected model actions".into());
    };
    assert_eq!(file.name(), "read_file");
    assert_eq!(ordinary.name(), "process_1");
    let ordinary_call = call("process_1", json!({"inputs":{"temporary":"literal"}}))?;
    let (selected, request) = select(&tools, &parent, 1, &ordinary_call)?;
    assert_eq!(selected.index, 1);
    let [input] = request.inputs() else {
        return Err("expected one named input".into());
    };
    assert_eq!(input.name(), "temporary");
    for name in ["process_0", "build_0", "build_1"] {
        assert!(
            select(
                &tools,
                &parent,
                1,
                &call(name, json!({"argv":["/usr/bin/true"]}))?
            )
            .is_err()
        );
    }
    Ok(())
}

#[test]
fn worker_instructions_cannot_hide_options_outside_the_model_command() -> TestResult {
    for approved in [false, true] {
        let Catalog {
            parent, process, ..
        } = catalog(approved, Some(TaskProjectAccess::Write), false)?;
        let tools = [process];
        let command = json!({"argv":["/bin/true"]});
        for sibling in ["instructions", "temporary"] {
            let args = json!({"inputs":{"command":command, (sibling):{"temporary":true}}});
            assert!(select(&tools, &parent, 1, &call("process_0", args)?).is_err());
        }
        let stringified = call(
            "process_0",
            json!({"inputs":{"command":command.to_string()}}),
        )?;
        assert!(select(&tools, &parent, 1, &stringified).is_err());
        let ordinary = call("process_0", json!({"inputs":{"command":command}}))?;
        select(&tools, &parent, 1, &ordinary)?;
    }
    Ok(())
}

#[test]
fn a_build_never_falls_back_to_an_ordinary_command() -> TestResult {
    let Catalog {
        parent, process, ..
    } = catalog(true, Some(TaskProjectAccess::Write), false)?;
    let tools = [process];
    let argv = json!(["/bin/true"]);
    for (name, args) in [
        ("build_1", json!({"argv":argv})),
        ("build_00", json!({"argv":argv})),
        ("build_0", json!({"inputs":{"command":{"argv":argv}}})),
        ("build_0", json!({"argv":argv,"temporary":false})),
        ("build_0", json!({"argv":argv,"stdout_artifact":true})),
        ("build_0", json!({"argv":[]})),
        ("build_0", json!({"argv":[false]})),
        (
            "process_0",
            json!({"inputs":{"command":{"argv":argv,"temporary":true}}}),
        ),
        (
            "process_0",
            json!({"inputs":{"command":json!({"argv":argv,"temporary":true}).to_string()}}),
        ),
    ] {
        assert!(select(&tools, &parent, 1, &call(name, args)?).is_err());
    }
    Ok(())
}
