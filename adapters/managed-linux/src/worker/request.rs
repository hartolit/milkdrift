//! Both typed tool calls and the editor's inline text select one closed worker command.
use super::{adapter_failure, output_artifact_limit};
use crate::{recipe::Deployment, rejected};
use milkdrift_capability::{BoundedJson, InvocationValueReference, OperationId};
use milkdrift_capability_host::{
    AdapterError, AdapterInvocation, TaskAuthoringContract, TaskAuthoringPort,
    managed::ManagedError,
};
use serde::Deserialize;
use std::collections::BTreeMap;

pub(super) fn authoring(
    d: &Deployment,
) -> Result<BTreeMap<OperationId, TaskAuthoringContract>, ManagedError> {
    Ok(BTreeMap::from([(
        OperationId::new("workspace.execute").map_err(rejected)?,
        TaskAuthoringContract {
            label: format!("Podman worker {}", d.installation),
            inputs: vec![TaskAuthoringPort {
                name: "command".into(),
                label: "Command JSON with an absolute executable in argv".into(),
                required: true,
                accepts_artifacts: false,
                media_type: None,
                max_bytes: 32_768,
            }],
            allows_additional_inputs: false,
            supports_actions: false,
            supports_tools: false,
            supports_file_tools: false,
            outputs: vec![
                TaskAuthoringPort {
                    name: "worker_result".into(),
                    label: "Worker output and exit status".into(),
                    required: true,
                    accepts_artifacts: true,
                    media_type: Some("application/vnd.milkdrift.worker+json".into()),
                    max_bytes: output_artifact_limit(d.recipe.output_bytes)?,
                },
                TaskAuthoringPort {
                    name: "stdout".into(),
                    label: "Standard output when stdout_artifact is enabled".into(),
                    required: false,
                    accepts_artifacts: true,
                    media_type: Some("application/octet-stream".into()),
                    max_bytes: d.recipe.output_bytes,
                },
            ],
            default_output: Some("worker_result".into()),
        },
    )]))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WorkerRequest {
    pub(super) argv: Vec<String>,
    #[serde(default)]
    pub(super) stdout_artifact: bool,
}

pub(super) fn parse(invocation: &AdapterInvocation<'_>) -> Result<WorkerRequest, AdapterError> {
    let input = invocation
        .request()
        .inputs()
        .iter()
        .find(|i| i.name() == "command")
        .ok_or_else(|| AdapterError::rejected("command input is required"))?;
    let InvocationValueReference::Inline { value } = input.value() else {
        return Err(AdapterError::rejected(
            "command must be bounded inline JSON",
        ));
    };
    decode(value)
}

fn decode(value: &BoundedJson) -> Result<WorkerRequest, AdapterError> {
    let parsed;
    let document = if let Some(text) = value.value().as_str() {
        let json = milkdrift_contracts::parse_json_without_duplicates(text.as_bytes())
            .map_err(adapter_failure)?;
        parsed = BoundedJson::new(json).map_err(adapter_failure)?;
        parsed.value()
    } else {
        value.value()
    };
    let request = WorkerRequest::deserialize(document).map_err(adapter_failure)?;
    if request.argv.iter().any(|a| a.contains('\0'))
        || !request.argv.first().is_some_and(|a| a.starts_with('/'))
    {
        return Err(AdapterError::rejected(
            "worker command needs an absolute container executable and NUL-free arguments",
        ));
    }
    Ok(request)
}

#[test]
fn command_text_and_tool_input_share_one_closed_request() -> Result<(), Box<dyn std::error::Error>>
{
    let valid = serde_json::json!({"argv":["/usr/bin/cat","README"],"stdout_artifact":true});
    for input in [valid.clone(), serde_json::Value::String(valid.to_string())] {
        let request = decode(&BoundedJson::new(input)?)?;
        assert_eq!(request.argv, ["/usr/bin/cat", "README"]);
        assert!(request.stdout_artifact);
    }
    for text in [
        r#"{"argv":["/bin/true"],"argv":["/bin/false"]}"#,
        r#"{"argv":["/bin/true"],"mount":"/"}"#,
        r#"{"argv":["/bin/true"],"cwd":"/project"}"#,
        r#"{"argv":["cat"]}"#,
        r#"{"argv":["/bin/cat","\u0000"]}"#,
        r#"{"argv":[]}"#,
        "not a command",
    ] {
        assert!(decode(&BoundedJson::new(text.into())?).is_err());
    }
    Ok(())
}
