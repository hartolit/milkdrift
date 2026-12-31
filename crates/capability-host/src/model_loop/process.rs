//! Describe the configured tool and bind each call to the parent invocation.
use super::{
    AdapterError, AdapterExecutionContext, BTreeMap, BoundedJson, InputReference,
    InvocationRequest, ToolDefinition, adapter_error,
};

const WORKER_EXAMPLE: &str = r#"{"inputs":{"command":{"argv":["/usr/bin/cat","file"]}}}"#;

pub(super) fn process_definition(
    name: &str,
    context: &AdapterExecutionContext,
    snapshot: &milkdrift_capability::ResolvedCapabilitySnapshot,
) -> Result<ToolDefinition, AdapterError> {
    let capability = snapshot.capability();
    let (description, inputs) = if let Some(binding) = context.project_binding().filter(|binding| {
        matches!(
            binding.settings.environment,
            milkdrift_blueprint::ProjectEnvironment::Podman { .. }
        )
    }) {
        let access = if binding.access == milkdrift_blueprint::TaskProjectAccess::Write {
            "writable"
        } else {
            "read-only"
        };
        (
            format!(
                "Run a command in Podman worker {capability} with the {access} project. The working directory is fixed at /project. Omit cwd. Start argv with an absolute executable path, for example {WORKER_EXAMPLE}. For shell syntax use [\"/bin/sh\",\"-c\",\"...\"] if installed."
            ),
            worker_inputs(),
        )
    } else {
        (
            format!(
                "Run configured process {capability} using named JSON inputs. Its operator profile controls executable and arguments."
            ),
            serde_json::json!({"type":"object"}),
        )
    };
    ToolDefinition::new(
        name,
        description,
        BoundedJson::new(serde_json::json!({
            "type":"object", "properties":{"inputs": inputs},
            "required":["inputs"], "additionalProperties":false
        }))
        .map_err(adapter_error)?,
    )
    .map_err(adapter_error)
}

// Describe the worker's typed command. The registered worker still parses the
// actual request and enforces the project binding before process entry.
fn worker_inputs() -> serde_json::Value {
    serde_json::json!({
        "type":"object", "required":["command"], "additionalProperties": false,
        "properties":{"command":{
            "type":"object", "required":["argv"], "additionalProperties": false,
            "properties":{
                "argv":{"type":"array","minItems":1,"items":{"type":"string"}},
                "stdout_artifact":{"type":"boolean"}
            }
        }}
    })
}

#[test]
fn worker_tool_describes_the_closed_command_without_a_working_directory() {
    let inputs = worker_inputs();
    assert_eq!(
        inputs.get("additionalProperties"),
        Some(&serde_json::json!(false))
    );
    let command = inputs.pointer("/properties/command");
    assert_eq!(
        command.and_then(|c| c.get("additionalProperties")),
        Some(&serde_json::json!(false))
    );
    assert_eq!(
        command.and_then(|c| c.get("required")),
        Some(&serde_json::json!(["argv"]))
    );
    assert_eq!(
        command
            .and_then(|c| c.get("properties"))
            .and_then(serde_json::Value::as_object)
            .map(|fields| fields.keys().map(String::as_str).collect::<Vec<_>>()),
        Some(vec!["argv", "stdout_artifact"])
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(WORKER_EXAMPLE).ok(),
        Some(serde_json::json!({"inputs":{"command":{"argv":["/usr/bin/cat","file"]}}}))
    );
}

pub(super) fn process_request(
    parent: &InvocationRequest,
    snapshot: &milkdrift_capability::ResolvedCapabilitySnapshot,
    call: u32,
    inputs: Vec<InputReference>,
) -> Result<InvocationRequest, AdapterError> {
    InvocationRequest::new(
        milkdrift_persistence::managed::task_tool_invocation(parent.invocation(), call)
            .map_err(adapter_error)?,
        snapshot.capability().clone(),
        snapshot.operation().clone(),
        snapshot.provider_profile().cloned(),
        None,
        inputs,
        BTreeMap::new(),
    )
    .map_err(adapter_error)
}
