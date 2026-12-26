//! An exhausted workflow stays paused while an independent actor approves
//! more admissions. Keep the original requests for retries after later edits.
use super::{Daemon, change, ready};
use milkdrift_control_client::{BearerCredential, ClientConfig, ClientError, ControlClient};
use milkdrift_control_protocol::{
    ErrorCode,
    tasks::{
        ChangeWorkflowRequest, CreateWorkflowRequest, TaskChangeDto, TaskDefinitionDto,
        WorkflowAccountDto, WorkflowReadDto, WorkflowReceipt, WorkflowRenewalDto,
        WorkflowRenewalReceiptDto,
    },
};
use milkdrift_evidence::{EvidenceResult, application::ensure};
use std::{path::Path, time::Duration};

fn reviewer(instance: &Daemon) -> EvidenceResult<ControlClient> {
    let mut config = ClientConfig::new(instance.endpoint.parse()?);
    config.request_timeout = Duration::from_secs(10);
    config.safe_query_retries = 0;
    let token = instance
        .renewer_token
        .clone()
        .ok_or("missing renewal fixture")?;
    Ok(ControlClient::new(config, BearerCredential::new(token)?)?)
}

pub(super) async fn verify_exhaustion(
    api: &ControlClient,
    receipt: &WorkflowReceipt,
    definition: &TaskDefinitionDto,
    before: &WorkflowReadDto,
) -> EvidenceResult {
    let extra = change(
        receipt,
        vec![TaskChangeDto::Add {
            alias: "pending_0".into(),
            definition: definition.clone(),
        }],
    );
    let result = api.change_workflow(&before.id, &extra).await;
    ensure(
        matches!(result, Err(ClientError::Api(error))
            if error.code == ErrorCode::InvalidInput
                && error.message.contains("cumulative workflow task capacity exhausted")),
        "expected the exhausted admission allowance to refuse one more task",
    )?;
    ensure(
        api.workflow(&before.id).await? == *before
            && matches!(api.workflow_receipt(&extra.request_id).await,
                Err(ClientError::Api(error)) if error.code == ErrorCode::NotFound),
        "refused addition changed the workflow or left an acceptance",
    )
}

pub(super) struct Approval {
    request: ChangeWorkflowRequest,
    pub(super) receipt: WorkflowReceipt,
}

impl Approval {
    pub(super) fn details(&self) -> EvidenceResult<&WorkflowRenewalReceiptDto> {
        self.receipt
            .renewal
            .as_ref()
            .ok_or_else(|| "missing approval details".into())
    }

    pub(super) async fn replay(&self, instance: &Daemon) -> EvidenceResult {
        let api = reviewer(instance)?;
        let workflow = &self.receipt.workflow_id;
        let before = api.workflow(workflow).await?;
        verify_change(&api, &self.request, &self.receipt).await?;
        ensure(
            api.workflow(workflow).await? == before,
            "approval replay or changed reuse altered the workflow",
        )
    }
}

pub(super) async fn approve(
    instance: &mut Daemon,
    binary: &Path,
    prior: &WorkflowReceipt,
    before: &WorkflowReadDto,
) -> EvidenceResult<Approval> {
    let api = reviewer(instance)?;
    let actor = api.task_session().await?.actor_id;
    let reviewed = api.workflow(&before.id).await?;
    ensure(
        !before.can_renew
            && reviewed.can_renew
            && !reviewed.can_edit
            && reviewed.generation == prior.generation
            && reviewed.account == before.account,
        "expected independent review of the current account",
    )?;
    let renewal = WorkflowRenewalDto {
        grant: None,
        expected_account: reviewed.account.revision,
        tasks: 2048,
        model_batches: 0,
        active_execution_ms: 0,
        currency: None,
        reason: "Continue the same bounded growth exercise".into(),
    };
    let request = change(
        prior,
        vec![TaskChangeDto::Renew {
            renewal: renewal.clone(),
        }],
    );
    let receipt = api.change_workflow(&before.id, &request).await?;
    let after = WorkflowAccountDto {
        revision: before
            .account
            .revision
            .checked_add(1)
            .ok_or("account revision overflow")?,
        tasks: before
            .account
            .tasks
            .checked_add(renewal.tasks)
            .ok_or("allowance overflow")?,
        ..before.account
    };
    let expected = WorkflowRenewalReceiptDto {
        previous_grant: None,
        actor,
        request: renewal,
        before: before.account,
        after,
    };
    ensure(
        receipt.request_id == request.request_id
            && receipt.workflow_id == before.id
            && receipt.generation
                == prior
                    .generation
                    .checked_add(1)
                    .ok_or("generation overflow")?
            && receipt.aliases.is_empty()
            && receipt.renewal.as_ref() == Some(&expected),
        "approval receipt did not record the exact requested increase",
    )?;
    drop(api);
    instance.child.shutdown()?;
    instance.relaunch(binary)?;
    ready(instance).await?;
    let approval = Approval { request, receipt };
    approval.replay(instance).await?;
    let saved = reviewer(instance)?.workflow(&before.id).await?;
    let mut limits = before.limits.clone();
    limits.tasks = after.tasks;
    ensure(
        saved.account == after
            && saved.limits == limits
            && saved.pause == before.pause
            && saved.admitted_tasks == before.admitted_tasks
            && saved.generation == approval.receipt.generation,
        "restart changed the renewal, spending or pause",
    )?;
    Ok(approval)
}

pub(super) async fn verify_create(
    api: &ControlClient,
    create: &CreateWorkflowRequest,
    original: &WorkflowReceipt,
) -> EvidenceResult {
    ensure(
        api.create_workflow(create).await? == *original,
        "first receipt changed after growth",
    )?;
    let mut changed = create.clone();
    changed.title = "Different title".into();
    verify_conflict(api.create_workflow(&changed).await)?;
    ensure(
        api.workflow_receipt(&create.request_id).await? == *original,
        "changed create damaged the original receipt",
    )
}

pub(super) async fn verify_change(
    api: &ControlClient,
    request: &ChangeWorkflowRequest,
    receipt: &WorkflowReceipt,
) -> EvidenceResult {
    let id = &receipt.workflow_id;
    ensure(
        api.change_workflow(id, request).await? == *receipt,
        "exact retry changed the accepted edit",
    )?;
    let mut changed = request.clone();
    // Keep a full batch within the request limit. Altering the first input
    // alone tests exact reuse even when the last binding is identical.
    match changed.changes.first_mut() {
        Some(TaskChangeDto::BindInput {
            value: super::InputValue::Text { text },
            ..
        }) => text.make_ascii_uppercase(),
        Some(TaskChangeDto::Remove {
            expected_version, ..
        }) => *expected_version = 2,
        Some(TaskChangeDto::Renew { renewal }) => {
            renewal.reason = "A different investigation".into()
        }
        Some(TaskChangeDto::Stop { .. }) => changed.changes.push(TaskChangeDto::Finish),
        _ => return Err("missing changed reuse case for this edit".into()),
    }
    verify_conflict(api.change_workflow(id, &changed).await)?;
    ensure(
        api.workflow_receipt(&request.request_id).await? == *receipt,
        "a repeated or changed command lost its original acceptance",
    )
}

fn verify_conflict(result: Result<WorkflowReceipt, ClientError>) -> EvidenceResult {
    // Both a stale generation and a mismatched request can produce a 409.
    ensure(
        matches!(result, Err(ClientError::Api(error))
            if error.code == ErrorCode::Conflict && error.message.contains("idempotency conflict")),
        "changed request did not conflict with its original receipt",
    )
}
