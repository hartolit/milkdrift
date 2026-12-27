//! A deterministic external-model fixture requests a real process tool, then
//! checks the tool result and its released generation before the final round.
use super::{Allow, CLOCK, INSTALLATION, ProjectCommand, Result, state, submit, take};
use milkdrift_authority::CapabilityExecutionRequirements;
use milkdrift_blueprint::TaskProjectAccess;
use milkdrift_capability::*;
use milkdrift_capability_host::*;
use milkdrift_model::*;
use milkdrift_persistence::{ProjectRecord, managed::ManagedResourceStore};
use milkdrift_redb_store::RedbStore;
use milkdrift_runtime::{TaskRuntime, TaskState};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

fn failure(error: impl std::fmt::Display) -> AdapterError {
    AdapterError::rejected(error.to_string())
}
fn envelope() -> InvocationAdmissionEnvelope {
    InvocationAdmissionEnvelope::new(
        AdmissionUnit::ModelTokens,
        AdmissionBound::Bounded(4096),
        AdmissionBound::Bounded(4096),
        AdmissionBound::Bounded(65_536),
        AdmissionBound::NotApplicable,
    )
    .with_execution_duration_ms(AdmissionBound::Bounded(1000))
}

struct ControlledModel {
    descriptor: CapabilityDescriptor,
    data: Arc<StoreInvocationDataAccess>,
    calls: AtomicUsize,
    store: Arc<RedbStore>,
    installation: milkdrift_capability::managed::ManagedName,
}

impl CapabilityAdapter for ControlledModel {
    fn task_authoring(&self) -> BTreeMap<OperationId, TaskAuthoringContract> {
        self.descriptor
            .operations()
            .keys()
            .cloned()
            .map(|operation| {
                (
                    operation,
                    TaskAuthoringContract {
                        label: "Controlled model".into(),
                        inputs: vec![],
                        allows_additional_inputs: false,
                        supports_actions: false,
                        supports_tools: true,
                        supports_file_tools: false,
                        outputs: vec![TaskAuthoringPort {
                            name: "model_response".into(),
                            label: "Controlled response".into(),
                            required: true,
                            accepts_artifacts: true,
                            media_type: Some(
                                "application/vnd.milkdrift.model-response+json".into(),
                            ),
                            max_bytes: 65_536,
                        }],
                        default_output: Some("model_response".into()),
                    },
                )
            })
            .collect()
    }
    fn admission_envelope(
        &self,
        _: &AdapterInvocation<'_>,
    ) -> std::result::Result<InvocationAdmissionEnvelope, AdapterError> {
        Ok(envelope())
    }
    fn authority_requirements(&self) -> CapabilityExecutionRequirements {
        CapabilityExecutionRequirements::default()
    }
    fn start(&self) -> std::result::Result<(), AdapterError> {
        Ok(())
    }
    fn execute(
        &self,
        invocation: &AdapterInvocation<'_>,
        reporter: &dyn AdapterReporter,
    ) -> std::result::Result<(), AdapterError> {
        let second = self.calls.fetch_add(1, Ordering::SeqCst) != 0;
        if second
            && self
                .store
                .managed_installation(&self.installation)
                .map_err(failure)?
                .is_none_or(|record| !record.uses.is_empty())
        {
            return Err(failure(
                "completed child kept its managed generation lifetime",
            ));
        }
        if second {
            let context = invocation
                .context()
                .ok_or_else(|| failure("context missing"))?;
            let input = invocation
                .request()
                .inputs()
                .iter()
                .find(|input| input.name() == MODEL_TASK_INPUT_NAME)
                .ok_or_else(|| failure("model request missing"))?;
            let bytes = self
                .data
                .read_input_bytes(
                    context,
                    input,
                    MaterializationLimits {
                        max_files: 256,
                        max_file_bytes: 2_097_152,
                        max_total_bytes: 2_097_152,
                        max_path_bytes: 4096,
                        max_directory_depth: 64,
                        chunk_bytes: 65_536,
                    },
                )
                .map_err(failure)?;
            let task = ModelTaskRequestDocument::from_json(&bytes).map_err(failure)?;
            let text = task
                .body()
                .messages()
                .iter()
                .filter(|message| message.role() == MessageRole::ToolResult)
                .flat_map(|message| message.parts())
                .find_map(|part| match part {
                    ContentPart::Text { text } => Some(text),
                    ContentPart::Image { .. } => None,
                })
                .ok_or_else(|| failure("managed process tool feedback absent"))?;
            let feedback: serde_json::Value = serde_json::from_str(text).map_err(failure)?;
            let result: serde_json::Value = serde_json::from_str(
                feedback
                    .pointer("/outputs/worker_result/text")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| failure("worker output absent"))?,
            )
            .map_err(failure)?;
            if result.get("success").and_then(serde_json::Value::as_bool) != Some(true) {
                return Err(failure(format!(
                    "unexpected physical project tool result: {result}"
                )));
            }
        }
        let calls = if second {
            Vec::new()
        } else {
            vec![
                ToolCall::new(
                    "write-project",
                    "process_0",
                    BoundedJson::new(serde_json::json!({
                        "inputs": {"command":{"argv":["/usr/bin/cp","original","from-model"]}}
                    }))
                    .map_err(failure)?,
                )
                .map_err(failure)?,
            ]
        };
        let response = ModelResponse::new(
            if second {
                "Managed project edit completed".into()
            } else {
                String::new()
            },
            None,
            calls,
            if second {
                FinishReason::Stop
            } else {
                FinishReason::ToolCalls
            },
            Usage {
                input_units: Some(1),
                output_units: Some(1),
                cached_input_units: None,
                cost_micros: None,
                currency: None,
            },
            BTreeMap::new(),
        )
        .map_err(failure)?;
        let bytes = ModelResponseDocument::new(response)
            .to_canonical_json()
            .map_err(failure)?;
        let reference = self
            .data
            .publish_bytes(
                invocation
                    .context()
                    .ok_or_else(|| failure("task context missing"))?,
                invocation.request(),
                "model_response",
                "application/vnd.milkdrift.model-response+json",
                &bytes,
                MaterializationLimits {
                    max_files: 1,
                    max_file_bytes: 65_536,
                    max_total_bytes: 65_536,
                    max_path_bytes: 256,
                    max_directory_depth: 8,
                    chunk_bytes: 65_536,
                },
            )
            .map_err(failure)?;
        reporter.invocation(
            InvocationEvent::new(
                invocation.request().invocation().clone(),
                1,
                InvocationEventKind::Output {
                    name: "model_response".into(),
                    reference: reference.clone(),
                },
            )
            .map_err(failure)?,
        )?;
        reporter.invocation(
            InvocationEvent::new(
                invocation.request().invocation().clone(),
                2,
                InvocationEventKind::Terminal {
                    terminal: InvocationTerminal::new(
                        TerminalStatus::Success,
                        vec![reference],
                        None,
                        Some(
                            UsageObservation::new(
                                Some(1),
                                Some(1),
                                Some(1),
                                None,
                                None,
                                BTreeMap::new(),
                            )
                            .map_err(failure)?,
                        ),
                        SideEffectClass::ReadOnly,
                    )
                    .map_err(failure)?,
                },
            )
            .map_err(failure)?,
        )
    }
    fn health(&self, now: u64) -> std::result::Result<CapabilityObservation, AdapterError> {
        CapabilityObservation::new(
            self.descriptor.identity().clone(),
            now,
            true,
            0,
            "controlled model ready",
        )
        .map_err(failure)
    }
    fn cancel(
        &self,
        request: &CancellationRequest,
    ) -> std::result::Result<CancellationAcknowledgement, AdapterError> {
        CancellationAcknowledgement::new(
            request.invocation().clone(),
            request.request_sequence(),
            false,
            false,
            None,
        )
        .map_err(failure)
    }
    fn begin_drain(&self) -> std::result::Result<(), AdapterError> {
        Ok(())
    }
    fn shutdown(&self) -> std::result::Result<(), AdapterError> {
        Ok(())
    }
}

pub(super) fn run(
    runtime: &TaskRuntime,
    host: &CapabilityHost,
    data: Arc<StoreInvocationDataAccess>,
    store: Arc<RedbStore>,
    project: &ProjectRecord,
) -> Result {
    let schema = SchemaContract::new(
        SchemaId::new("milkdrift.controlled-model")?,
        1,
        BoundedJson::new(serde_json::json!({"type":"object"}))?,
    )?;
    let model = DescriptorBuilder::new(
        CapabilityId::new("controlled-model")?,
        1,
        CapabilityCategory::Model,
        AdmissionConstraints::new(1, 0)?,
        Locality::Local,
    )
    .operations(BTreeMap::from([(
        OperationId::new("model.generate")?,
        OperationContract::new(
            schema.clone(),
            schema,
            BTreeSet::from([StreamingMode::None]),
            CancellationBehavior::BestEffort,
            IdempotencyBehavior::Unsupported,
            SideEffectClass::ReadOnly,
            BTreeMap::new(),
        )?,
    )]))
    .build()?;

    let controlled = Arc::new(ControlledModel {
        descriptor: model.clone(),
        data: data.clone(),
        calls: AtomicUsize::new(0),
        store: store.clone(),
        installation: milkdrift_capability::managed::ManagedName::new(INSTALLATION)?,
    });
    host.register(
        model.clone(),
        Arc::new(ModelToolLoopAdapter::new(
            model.clone(),
            controlled.clone(),
            envelope(),
            host.clone(),
            data,
            Arc::new(Allow),
            Arc::new(|| Ok(CLOCK)),
        )),
        Some(controlled.health(CLOCK)?),
    )?;
    let id = submit(
        runtime,
        project,
        "controlled-tool",
        ProjectCommand::Model,
        TaskProjectAccess::Write,
    )?;
    runtime.execute(take(runtime, &id)?)?;
    state(runtime, &id, TaskState::Completed)?;
    assert_eq!(controlled.calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        std::fs::read(project.folder.physical.join("from-model"))?,
        b"preserved"
    );
    store.verify_managed_integrity()?;
    host.begin_drain(model.identity(), model.descriptor_revision())?;
    host.finish_drain(model.identity(), model.descriptor_revision())?;
    Ok(())
}
