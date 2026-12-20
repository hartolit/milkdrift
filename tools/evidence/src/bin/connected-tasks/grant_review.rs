//! Prepare one paused workflow before publishing the browser connections.
//! Only the seed owner uses the original grant. Every later restart uses the new issue.

use super::{Daemon, ready, start};
use milkdrift_control_client::{BearerCredential, ClientConfig, ControlClient};
use milkdrift_control_protocol::tasks::{
    ChangeWorkflowRequest, CreateWorkflowRequest, TaskChangeDto, TaskStateDto, WorkflowGrantDto,
};
use milkdrift_evidence::{EvidenceResult, application::ensure};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

async fn issued_grant(owner: &ControlClient) -> EvidenceResult<WorkflowGrantDto> {
    let claim = owner.authority().await?;
    Ok(WorkflowGrantDto {
        grant_id: claim.grant_id,
        grant_revision: claim.grant_revision.to_string(),
        grant_digest: claim.grant_digest,
        revocation_generation: claim.revocation_generation.to_string(),
    })
}

async fn completed_generation(owner: &ControlClient, workflow: &str) -> EvidenceResult<u64> {
    loop {
        let view = owner.workflow(workflow).await?;
        let [first] = view.tasks.as_slice() else {
            return Err("expected one report before grant review".into());
        };
        match first.state {
            TaskStateDto::Completed => return Ok(view.generation),
            TaskStateDto::Queued | TaskStateDto::Running => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            TaskStateDto::Failed | TaskStateDto::Stopped | TaskStateDto::Uncertain => {
                return Err("grant review report did not complete".into());
            }
        }
    }
}

pub(super) async fn seed(
    instance: &mut Daemon,
    binary: &Path,
    owner_token: String,
) -> EvidenceResult<Value> {
    let mut config = ClientConfig::new(instance.endpoint.parse()?);
    config.request_timeout = Duration::from_secs(10);
    config.safe_query_retries = 0;
    let owner = ControlClient::new(config, BearerCredential::new(owner_token)?)?;
    let previous = issued_grant(&owner).await?;
    let create: CreateWorkflowRequest = serde_json::from_value(json!({
        "request_id":"grant-first-report","title":"Review access for a second report","description":"",
        "tasks":[{"alias":"first","definition":{
            "title":"First report","description":"","instructions":"Produce the configured report.",
            "capability":{"id":"canvas-source","operation":"process.execute"},
            "inputs":{},"dependencies":[],"required":true,"corrective_of":null,"paths":[]
        }}],
        "inputs":{},"finish_when_settled":false,"limits":null
    }))?;
    let workflow = owner.create_workflow(&create).await?.workflow_id;
    let generation = tokio::time::timeout(
        Duration::from_secs(45),
        completed_generation(&owner, &workflow),
    )
    .await??;
    let mut follow_up = create
        .tasks
        .into_iter()
        .next()
        .ok_or("report missing")?
        .definition;
    follow_up.title = "Second report".into();
    let question = "Keep the second report paused until I return.";
    let pause = ChangeWorkflowRequest {
        request_id: "grant-hold-follow-up".into(),
        expected_generation: generation,
        changes: vec![
            TaskChangeDto::Add {
                alias: "second".into(),
                definition: follow_up,
            },
            TaskChangeDto::Wait {
                question: question.into(),
            },
        ],
    };
    let paused = owner.change_workflow(&workflow, &pause).await?;
    instance.child.shutdown()?;
    instance.child = start(binary, &instance.config, &instance.log)?;
    ready(instance).await?;
    let issued = issued_grant(&owner).await?;
    ensure(
        issued.grant_id == previous.grant_id && issued.grant_digest != previous.grant_digest,
        "expected the grant review owner's new issue after restart",
    )?;
    Ok(json!({
        "workflow": workflow, "title": create.title,
        "pause": { "generation": paused.generation, "question": question },
        "previous": previous, "issued": issued,
    }))
}
