//! A malformed manifest fails in the configured executable. Its first correction
//! also fails. Only an adopted, successful report can release the waiting reader.
use super::{Exercise, add, alias, change};
use milkdrift_control_client::ClientError;
use milkdrift_control_protocol::{
    ErrorCode,
    tasks::{
        ChangeWorkflowRequest, TaskBindingRedirectDto, TaskChangeDto, TaskDefinitionDto,
        TaskReadDto, TaskStateDto, TaskSummaryDto, WorkflowReadDto,
    },
};
use milkdrift_evidence::{EvidenceResult, application::ensure};
use serde_json::{Value, json};

pub(super) fn report(
    manifest: &str,
    origin: Option<&str>,
    required: bool,
) -> EvidenceResult<TaskDefinitionDto> {
    Ok(serde_json::from_value(json!({
        "title":"Inspect a manifest","instructions":"Read the supplied manifest.","description":"",
        "capability":{"id":"cargo-report","operation":"process.execute"},
        "inputs":{"file":{"kind":"inline","value":{"kind":"text","text":manifest}}},
        "outputs":{"report":{"required":true,"media_type":"text/plain","max_bytes":16384}},
        "dependencies":[],"required":required,"corrective_of":origin,"paths":[]
    }))?)
}

fn reader(original: &str) -> EvidenceResult<TaskDefinitionDto> {
    Ok(serde_json::from_value(json!({
        "title":"Read the successful report","description":"",
        "instructions":"Identify the package in the supplied report.",
        "capability":{"id":"controlled-model","operation":"model.generate"},
        "inputs":{"report":{"kind":"task_output","task":original,"output":"report","optional":false}},
        "dependencies":[original],"dependency_predicates":{(original):"success"},"required":true,"corrective_of":null,"paths":[]
    }))?)
}

fn adopt(original: &str, correction: &str, reader: &str) -> TaskChangeDto {
    TaskChangeDto::AdoptCorrection {
        task: original.into(),
        correction: correction.into(),
        redirects: vec![TaskBindingRedirectDto {
            consumer: reader.into(),
            expected_version: 1,
            input: "report".into(),
        }],
    }
}

fn evidence(task: &TaskReadDto) -> Value {
    json!({
        "task":task.id, "state":task.state, "version":task.version,
        "corrective_of":task.definition.corrective_of,
        "started_at_ms":task.started_at,"ended_at_ms":task.ended_at
    })
}

// The producer failed before the reader was added. The scheduler records
// the reader's first explanation separately, advancing the edit generation.
fn waiting_on_failure(task: &TaskSummaryDto, failed: &str) -> EvidenceResult<bool> {
    ensure(
        task.state == TaskStateDto::Queued
            && task.version == 1
            && task.started_at.is_none()
            && !task.entered
            && task.dependencies == [failed],
        "the queued reader changed before adoption",
    )?;
    Ok(task.reason.is_some())
}

impl Exercise<'_> {
    pub(super) async fn repair(&mut self) -> EvidenceResult<(WorkflowReadDto, Value)> {
        let before = self.read(5).await?;
        let failed = change(
            &self.api,
            &before,
            vec![
                add("original", report("[package", None, true)?),
                add(
                    "first",
                    report("[package]\nname =", Some("original"), false)?,
                ),
            ],
        )
        .await?;
        let original = self
            .settled(&alias(&failed, "original")?, TaskStateDto::Failed, None)
            .await?;
        let first = self
            .settled(&alias(&failed, "first")?, TaskStateDto::Failed, None)
            .await?;
        ensure(
            first.definition.corrective_of.as_ref() == Some(&original.id),
            "failed correction lost its link to the original",
        )?;
        let repair = change(
            &self.api,
            &self.read(7).await?,
            vec![
                add("reader", reader(&original.id)?),
                add(
                    "repair",
                    report("[package]\nname='repaired'\n", Some(&original.id), true)?,
                ),
                add(
                    "neighbor",
                    report("[package]\nname='neighbor'\n", None, true)?,
                ),
            ],
        )
        .await?;
        let reader = alias(&repair, "reader")?;
        let corrected = self
            .settled(&alias(&repair, "repair")?, TaskStateDto::Completed, None)
            .await?;
        let neighbor = self
            .settled(&alias(&repair, "neighbor")?, TaskStateDto::Completed, None)
            .await?;
        ensure(
            corrected
                .result
                .as_ref()
                .is_some_and(|result| result.text.contains("Package: repaired"))
                && neighbor
                    .result
                    .as_ref()
                    .is_some_and(|result| result.text.contains("Package: neighbor")),
            "concurrent processes did not receive their own manifests",
        )?;
        let queued = self.api.task(&self.workflow, &reader).await?;
        ensure(
            queued.state == TaskStateDto::Queued && queued.version == 1 && queued.frozen.is_none(),
            "a success consumer ran before approval",
        )?;
        let waiting = self
            .after_cleanup(10, |row| {
                let task = row
                    .tasks
                    .iter()
                    .find(|task| task.id == reader)
                    .ok_or("missing queued reader")?;
                ensure(
                    row.capacity.live_tasks == 1 && row.capacity.waits.dependencies == 1,
                    "expected only the reader to be waiting on a dependency",
                )?;
                waiting_on_failure(task, &original.id)
            })
            .await?;
        let invalid = ChangeWorkflowRequest {
            request_id: "adopt-failed".into(),
            expected_generation: waiting.generation,
            changes: vec![adopt(&original.id, &first.id, &reader)],
        };
        ensure(
            matches!(self.api.change_workflow(&self.workflow,&invalid).await,
                Err(ClientError::Api(error)) if error.code == ErrorCode::InvalidInput
                    && error.message.contains("adoption requires successful"))
                && self.read(10).await? == waiting
                && matches!(self.api.workflow_receipt(&invalid.request_id).await,
                    Err(ClientError::Api(error)) if error.code==ErrorCode::NotFound),
            "failed adoption changed the workflow, left a receipt or returned the wrong error",
        )?;
        let adoption = change(
            &self.api,
            &waiting,
            vec![adopt(&original.id, &corrected.id, &reader)],
        )
        .await?;
        let consumed = self.settled(&reader, TaskStateDto::Completed, None).await?;
        let published = corrected
            .result
            .as_ref()
            .and_then(|result| result.outputs.get("report"))
            .and_then(|output| output.artifact_id.as_ref())
            .ok_or("repair report absent")?;
        ensure(
            consumed.version == 2
                && consumed
                    .frozen
                    .as_ref()
                    .and_then(|start| start.inputs.get("report"))
                    .and_then(|input| input.artifact_id.as_ref())
                    == Some(published)
                && self.api.task(&self.workflow, &original.id).await? == original
                && self.api.task(&self.workflow, &first.id).await? == first,
            "adoption changed the failures or selected a different report",
        )?;
        self.capture(Some("Package: repaired"))?;
        let after = self.read(10).await?;
        self.elapsed_ms = after.active_execution_ms;
        Ok((
            after,
            json!({
                "phase":"correction","failed_adoption":"refused","adoption":adoption,
                "original":evidence(&original),"first_correction":evidence(&first),
                "repair":evidence(&corrected),"neighbor":evidence(&neighbor),
                "consumer":evidence(&consumed),"adopted_artifact":published,
            }),
        ))
    }
}

#[test]
fn adoption_waits_for_the_queued_reader_to_report_its_blocker() -> EvidenceResult {
    let mut task = TaskSummaryDto {
        id: "reader".into(),
        version: 1,
        title: "Read a report".into(),
        description: String::new(),
        dependencies: vec!["failed".into()],
        state: TaskStateDto::Queued,
        entered: false,
        reason: None,
        started_at: None,
        ended_at: None,
        stop_requested: false,
        stop_request_id: "stop:reader".into(),
        has_result: false,
    };
    assert!(!waiting_on_failure(&task, "failed")?);
    task.reason = Some("The required report failed".into());
    assert!(waiting_on_failure(&task, "failed")?);
    assert!(waiting_on_failure(&task, "other").is_err());
    task.started_at = Some(12);
    assert!(waiting_on_failure(&task, "failed").is_err());
    Ok(())
}
