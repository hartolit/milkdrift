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

use super::{
    AdapterInvocation, FEEDBACK_BYTES, InvocationValueReference, LoopReports, ModelToolLoopAdapter,
    Ordering, ProcessTool, RoundReports, STEP_BLOCKED, StepKind, TerminalStatus, commands,
    read_output, rejected, reporting,
};
impl ModelToolLoopAdapter {
    pub(super) fn process(
        &self,
        invocation: &AdapterInvocation<'_>,
        context: &AdapterExecutionContext,
        tool: &ProcessTool,
        arguments: &serde_json::Value,
        call: u32,
        reports: &mut LoopReports<'_>,
    ) -> Result<String, AdapterError> {
        let object = arguments
            .as_object()
            .filter(|object| object.len() == 1)
            .ok_or_else(|| rejected("process tool requires exactly an inputs object"))?;
        let inputs = object
            .get("inputs")
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| rejected("process tool inputs must be a named object"))?
            .iter()
            .map(|(name, value)| {
                InputReference::new(
                    name,
                    InvocationValueReference::Inline {
                        value: BoundedJson::new(value.clone()).map_err(adapter_error)?,
                    },
                )
                .map_err(adapter_error)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let request =
            process_request(invocation.request(), tool.resolved.snapshot(), call, inputs)?;
        let selected_context = context.for_model_request(&request).map_err(adapter_error)?;
        self.host
            .verify_process_tool_claims(tool.resolved.snapshot(), &request, &selected_context)
            .map_err(adapter_error)?;
        let prepared = self
            .host
            .prepare_invocation(tool.resolved.snapshot(), &request, Some(&selected_context))
            .map_err(adapter_error)?;
        reporting::fits(prepared.envelope(), &tool.maximum)?;
        let adapter = self.host.loop_adapter(tool.resolved.snapshot())?;
        let authority = self.authorize(
            context,
            tool.resolved.descriptor(),
            request.operation(),
            &adapter.authority_requirements(),
            "process-tool",
        )?;
        if !reports.enter(
            StepKind::Process { index: tool.index },
            tool.resolved.snapshot(),
            &serde_json::to_vec(&request).map_err(adapter_error)?,
            prepared.envelope(),
            &authority,
        )? {
            return Err(rejected(STEP_BLOCKED));
        }
        // The committed step may already hold a managed installation.
        // A refusal from here cannot stand in for proof that it stopped.
        {
            let mut active = self.active.lock().map_err(|_| {
                AdapterError::external_failure("model loop owner unavailable after tool entry")
            })?;
            let owner = active
                .get_mut(invocation.request().invocation())
                .ok_or_else(|| {
                    AdapterError::external_failure("active model loop disappeared after tool entry")
                })?;
            if owner.stopped.load(Ordering::SeqCst) {
                return Err(AdapterError::external_failure(
                    "model loop stopped after tool entry",
                ));
            }
            owner.process = Some(request.invocation().clone());
        }
        let round = RoundReports::new(reports, &request, &selected_context);
        self.host
            .verify_process_tool_claims(tool.resolved.snapshot(), &request, &selected_context)
            .map_err(|error| AdapterError::external_failure(error.to_string()))?;
        prepared
            .enter(Some(&selected_context), &round)
            .map_err(|error| AdapterError::external_failure(error.to_string()))?;
        self.active
            .lock()
            .map_err(|_| rejected("model loop owner unavailable"))?
            .get_mut(invocation.request().invocation())
            .ok_or_else(|| rejected("active model loop disappeared"))?
            .process = None;
        let observed = round.finish()?;
        reports.observe(&observed.terminal, false)?;
        if observed.terminal.status() == TerminalStatus::Uncertain {
            return Err(AdapterError::external_failure(
                "process tool outcome remains uncertain",
            ));
        }
        let mut outputs = BTreeMap::new();
        for (name, reference) in &observed.outputs {
            let content = if reference
                .size_bytes()
                .is_some_and(|bytes| bytes <= FEEDBACK_BYTES)
            {
                String::from_utf8(read_output(
                    self.data.as_ref(),
                    context,
                    &request,
                    reference,
                )?)
                .ok()
            } else {
                None
            };
            outputs.insert(
                name.as_str(),
                serde_json::json!({"reference": reference, "text": content}),
            );
        }
        reports.commands.observe(
            call,
            tool.index,
            observed.terminal.status(),
            &outputs,
            context
                .command_results
                .as_ref()
                .and_then(|output| output.media_type.as_deref())
                == Some(commands::MEDIA),
        );
        serde_json::to_string(&serde_json::json!({"status": observed.terminal.status(), "failure": observed.terminal.failure(), "outputs": outputs})).map_err(adapter_error)
    }
}
