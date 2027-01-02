//! Both typed tool calls and the editor's inline text select one closed worker command.
use super::{adapter_failure, output_artifact_limit};
use crate::{LinuxRecipe, recipe::Deployment, rejected};
use milkdrift_capability::{BoundedJson, InputReference, InvocationValueReference, OperationId};
use milkdrift_capability_host::{
    AdapterError, TaskAuthoringContract, TaskAuthoringPort, managed::ManagedError,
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

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct WorkerRequest {
    pub(super) argv: Vec<String>,
    #[serde(default)]
    pub(super) stdout_artifact: bool,
    #[serde(default)]
    pub(super) temporary: bool,
}

pub(super) fn parse(
    inputs: &[InputReference],
    recipe: &LinuxRecipe,
    attached: bool,
) -> Result<WorkerRequest, AdapterError> {
    // Runtime supplies instructions for direct tasks. Ignoring any other
    // sibling could turn a misplaced temporary flag into a writable command.
    if inputs
        .iter()
        .any(|input| !matches!(input.name(), "instructions" | "command"))
    {
        return Err(AdapterError::rejected(
            "Put worker options inside command alongside argv. No other inputs are accepted.",
        ));
    }
    let input = inputs
        .iter()
        .find(|i| i.name() == "command")
        .ok_or_else(|| AdapterError::rejected("command input is required"))?;
    let InvocationValueReference::Inline { value } = input.value() else {
        return Err(AdapterError::rejected(
            "command must be bounded inline JSON",
        ));
    };
    decode(value, recipe, attached)
}

pub(super) fn decode(
    value: &BoundedJson,
    recipe: &LinuxRecipe,
    attached: bool,
) -> Result<WorkerRequest, AdapterError> {
    let parsed;
    let document = if let Some(text) = value.value().as_str() {
        let json = milkdrift_contracts::parse_json_without_duplicates(text.as_bytes())
            .map_err(adapter_failure)?;
        parsed = BoundedJson::new(json).map_err(adapter_failure)?;
        parsed.value()
    } else {
        value.value()
    };
    // Serde also accepts positional structs. Require the closed object
    // before inspecting field presence for the selected worker generation.
    let fields = document
        .as_object()
        .ok_or_else(|| AdapterError::rejected("Expected a worker command object"))?;
    if fields.contains_key("temporary") {
        if !recipe.temporary_builds {
            return Err(AdapterError::rejected(
                "The installed worker does not offer temporary builds",
            ));
        }
        if !attached {
            return Err(AdapterError::rejected(
                "A temporary command requires an attached project",
            ));
        }
    }
    let mut request = WorkerRequest::deserialize(document).map_err(adapter_failure)?;
    if request.argv.iter().any(|a| a.contains('\0'))
        || !request.argv.first().is_some_and(|a| a.starts_with('/'))
    {
        return Err(AdapterError::rejected(
            "worker command needs an absolute container executable and NUL-free arguments",
        ));
    }
    if request.temporary {
        // Validate the requested executable before adding the image helper.
        // Keep the flag too. A direct invocation of that path has no special mount.
        request.argv.splice(
            0..0,
            ["/usr/local/bin/milkdrift-project".into(), "scratch".into()],
        );
    }
    Ok(request)
}

impl WorkerRequest {
    pub(super) fn check_entry(
        &self,
        current: &Self,
        project: Option<&super::PinnedProject>,
        root: Option<&milkdrift_persistence::NativePathRoot>,
    ) -> Result<(), AdapterError> {
        if self != current {
            return Err(AdapterError::rejected(
                "prepared worker command changed before entry",
            ));
        }
        match (project, root) {
            (None, None) if !self.temporary => Ok(()),
            (Some(project), Some(root)) if project.matches(root, self.temporary) => Ok(()),
            _ => Err(AdapterError::rejected(
                "prepared project scope changed before entry",
            )),
        }
    }

    pub(super) fn exit_message(&self, attached: bool, code: Option<i32>) -> &'static str {
        if self.temporary && matches!(code, Some(125..=127)) {
            "Inspect worker_result. If the temporary command could not start, check the executable and /usr/local/bin/milkdrift-project scratch support in the image."
        } else if self.temporary {
            "Temporary command failed. Inspect worker_result for the exit status and diagnostic."
        } else if attached && code == Some(125) {
            "Podman could not start the private project attachment. Inspect worker_result for the rootless runtime diagnostic"
        } else {
            "contained worker returned nonzero exit"
        }
    }
}

#[test]
fn temporary_must_be_inside_the_command_before_any_worker_entry()
-> Result<(), Box<dyn std::error::Error>> {
    use serde_json::json;

    let mut recipe =
        LinuxRecipe::from_json(include_bytes!("../../tests/fixtures/owned-recipe-v2.json"))?;
    recipe.temporary_builds = true;
    let inline = |name: &str, value| {
        InputReference::new(
            name,
            InvocationValueReference::Inline {
                value: BoundedJson::new(value)?,
            },
        )
    };
    let command = inline("command", json!({"argv":["/usr/bin/pwd"]}))?;
    let instructions = inline("instructions", json!("Show working directory"))?;
    assert!(!parse(&[instructions.clone(), command.clone()], &recipe, true)?.temporary);
    for misplaced in ["temporary", "stdout_artifact", "cwd"] {
        let inputs = [command.clone(), inline(misplaced, json!(true))?];
        assert!(parse(&inputs, &recipe, true).is_err());
    }
    let nested = inline(
        "command",
        json!({"argv":["/usr/bin/pwd"], "temporary":true}),
    )?;
    assert!(parse(std::slice::from_ref(&nested), &recipe, true)?.temporary);
    assert!(parse(&[instructions, nested], &recipe, true)?.temporary);
    Ok(())
}

#[test]
fn command_text_and_tool_input_share_one_closed_request() -> Result<(), Box<dyn std::error::Error>>
{
    let recipe =
        LinuxRecipe::from_json(include_bytes!("../../tests/fixtures/owned-recipe-v2.json"))?;
    let valid = serde_json::json!({"argv":["/usr/bin/cat","README"],"stdout_artifact":true});
    for input in [valid.clone(), serde_json::Value::String(valid.to_string())] {
        let request = decode(&BoundedJson::new(input)?, &recipe, false)?;
        assert_eq!(request.argv, ["/usr/bin/cat", "README"]);
        assert!(request.stdout_artifact);
        assert!(!request.temporary);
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
        assert!(decode(&BoundedJson::new(text.into())?, &recipe, true).is_err());
    }
    Ok(())
}

#[test]
fn temporary_is_an_explicit_attached_command_on_an_approved_image()
-> Result<(), Box<dyn std::error::Error>> {
    use serde_json::json;
    let legacy =
        LinuxRecipe::from_json(include_bytes!("../../tests/fixtures/owned-recipe-v2.json"))?;
    let mut recipe = legacy.clone();
    recipe.temporary_builds = true;
    for enabled in [false, true] {
        let valid = json!({"temporary":enabled,"argv":["/usr/bin/cat","two words","", "--scratch"],"stdout_artifact":true});
        for value in [valid.clone(), json!(valid.to_string())] {
            let input = BoundedJson::new(value)?;
            assert!(decode(&input, &legacy, true).is_err());
            assert!(decode(&input, &recipe, false).is_err());
            let request = decode(&input, &recipe, true)?;
            assert_eq!(request.temporary, enabled);
            assert!(request.stdout_artifact);
            if enabled {
                assert_eq!(
                    request.argv,
                    [
                        "/usr/local/bin/milkdrift-project",
                        "scratch",
                        "/usr/bin/cat",
                        "two words",
                        "",
                        "--scratch"
                    ]
                );
                assert!(
                    request
                        .exit_message(true, Some(127))
                        .contains("scratch support")
                );
                assert!(
                    !request
                        .exit_message(true, Some(2))
                        .contains("scratch support")
                );
            } else {
                assert_eq!(request.argv, ["/usr/bin/cat", "two words", "", "--scratch"]);
            }
        }
    }
    for text in [
        r#"{"temporary":true,"argv":["relative"]}"#,
        r#"{"temporary":true,"argv":["/bin/cat","\u0000"]}"#,
        r#"{"temporary":"true","argv":["/bin/cat"]}"#,
        r#"{"temporary":null,"argv":["/bin/cat"]}"#,
        r#"{"temporary":true,"temporary":false,"argv":["/bin/cat"]}"#,
        r#"{"temporary":true,"cwd":"/project","argv":["/bin/cat"]}"#,
        r#"[["/bin/cat"],false,true]"#,
    ] {
        let input = BoundedJson::new(text.into())?;
        assert!(decode(&input, &recipe, true).is_err());
        assert!(decode(&input, &legacy, false).is_err());
    }
    Ok(())
}
