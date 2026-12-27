//! Recover the original question and the queued comparison from another
//! connection after the daemon has accepted each request.
#[path = "returning/loss.rs"]
mod loss;

use super::*;
use milkdrift_control_protocol::{methods::MethodReceiptDto, tasks::WorkflowSummaryDto};

async fn only_workflow(owner: &ControlClient) -> TestResult<WorkflowSummaryDto> {
    let mut page = owner.workflows("", None, 2).await?;
    assert!(page.next_cursor.is_none() && !page.truncated);
    assert_eq!(page.items.len(), 1);
    page.items.pop().ok_or_else(|| "lost investigation".into())
}

pub(super) async fn plain(endpoint: &Url, owner: &ControlClient) -> TestResult<String> {
    let mut definition = task(
        owner,
        "controlled-model",
        "Distinguish a delayed commit from a delayed display",
        "final_text",
    )
    .await?;
    definition.inputs.insert(
        "report".into(),
        text("Redacted incident. The other tab sometimes takes seconds to show my edit. This includes setup."),
    );
    let mut request = CreateWorkflowRequest {
        request_id: "report-delay".into(),
        project_id: None,
        title: "Compare delivery".into(),
        description: "Find out which part of one client update was slow.".into(),
        tasks: vec![NewTaskDto {
            alias: "report".into(),
            definition,
        }],
        inputs: BTreeMap::new(),
        finish_when_settled: false,
        limits: None,
    };
    let withheld = loss::after_acceptance(endpoint, "/v1/workflows", &request, async |client| {
        client.create_workflow(&request).await
    })
    .await?;
    let receipt = owner.workflow_receipt(&request.request_id).await?;
    assert_eq!(receipt, withheld);
    assert_eq!(receipt.request_id, request.request_id);
    assert_eq!(owner.create_workflow(&request).await?, receipt);
    request.title.push_str(" again");
    assert!(matches!(
        owner.create_workflow(&request).await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::Conflict
    ));
    assert_eq!(owner.workflow_receipt(&request.request_id).await?, receipt);
    let found = only_workflow(owner).await?;
    assert_eq!(found.id, receipt.workflow_id);
    assert_eq!(found.task_count, 1);
    assert_eq!(receipt.aliases.len(), 1);
    let workflow = receipt.workflow_id;
    let first = receipt.aliases.get("report").ok_or("no report")?;
    let (report, bytes) = result(owner, &workflow, first, "final_text").await?;
    assert_eq!(
        bytes,
        b"A slow display and a slow commit can look identical. Setup is included in the reported total."
    );
    let published = report.result.ok_or("no report result")?;
    let name = published.follow_up_output.ok_or("no selected answer")?;
    assert_eq!(name, "final_text");
    let source = published.outputs.get(&name).ok_or("missing answer")?;
    assert!(source.available && source.artifact_id.is_some());
    let mut definition = task(
        owner,
        "controlled-model",
        "Which timestamps distinguish those hypotheses?",
        "final_text",
    )
    .await?;
    let previous = InputBinding::TaskOutput {
        task: first.clone(),
        output: name,
        optional: false,
    };
    definition
        .inputs
        .insert("previous".into(), previous.clone());
    definition.dependencies.push(first.clone());
    definition
        .dependency_predicates
        .insert(first.clone(), DependencyPredicateDto::Success);
    let reply = change(
        owner,
        &workflow,
        "ask-timing",
        vec![TaskChangeDto::Add {
            alias: "timestamps".into(),
            definition,
        }],
    )
    .await?;
    assert_eq!(owner.workflow_receipt("ask-timing").await?, reply);
    assert_eq!(reply.workflow_id, workflow);
    assert_eq!(reply.aliases.len(), 1);
    let (answer, bytes) = result(
        owner,
        &workflow,
        reply.aliases.get("timestamps").ok_or("missing followup")?,
        "final_text",
    )
    .await?;
    assert_eq!(
        bytes,
        b"Record submit, acceptance, invalidation, refresh and first paint for one edit."
    );
    assert!(answer.definition.tools.is_empty() && answer.definition.actions.is_none());
    assert!(answer.definition.paths.is_empty());
    assert_eq!(answer.definition.inputs.len(), 1);
    assert_eq!(answer.definition.inputs.get("previous"), Some(&previous));
    let frozen = answer.frozen.ok_or("follow-up was never started")?;
    assert!(frozen.entered);
    assert_eq!(frozen.inputs.len(), 1);
    let input = frozen
        .inputs
        .get("previous")
        .ok_or("missing frozen answer")?;
    assert_eq!(input.artifact_id, source.artifact_id);
    let view = owner.workflow(&workflow).await?;
    assert_eq!(view.tasks.len(), 2);
    assert_eq!(view.admitted_tasks, 2);
    Ok(workflow)
}

pub(super) async fn activate(
    endpoint: &Url,
    owner: &ControlClient,
    request: &MethodCommandRequest,
) -> TestResult<MethodReceiptDto> {
    let MethodCommandDto::Activate {
        use_id,
        expected_version,
    } = &request.command
    else {
        return Err("expected the queued comparison".into());
    };
    assert_eq!(use_id, &request.request_id);
    let workflow = only_workflow(owner).await?.id;
    let before = owner.workflow(&workflow).await?;
    let waiting = owner.method_uses(Some(&workflow), None).await?;
    let [queued] = waiting.items.as_slice() else {
        return Err("expected just one waiting comparison".into());
    };
    assert_eq!(&queued.id, use_id);
    assert_eq!(&queued.version, expected_version);
    let withheld =
        loss::after_acceptance(endpoint, "/v1/method-commands", request, async |client| {
            client.method_command(request).await
        })
        .await?;
    let accepted = owner.method_receipt(use_id).await?;
    assert_eq!(accepted, withheld);
    assert_eq!(&accepted.request_id, use_id);
    assert_eq!(accepted.workflow_id.as_ref(), Some(&workflow));
    assert_eq!(owner.method_command(request).await?, accepted);
    let changed = call(
        use_id,
        MethodCommandDto::Activate {
            use_id: use_id.clone(),
            expected_version: expected_version
                .checked_add(1)
                .ok_or("use version exhausted")?,
        },
    );
    assert!(matches!(
        owner.method_command(&changed).await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::Conflict
    ));
    assert_eq!(owner.method_receipt(use_id).await?, accepted);
    assert!(
        owner
            .method_uses(Some(&workflow), None)
            .await?
            .items
            .is_empty()
    );
    let after = owner.workflow(&workflow).await?;
    assert_eq!(
        after.admitted_tasks,
        before
            .admitted_tasks
            .checked_add(2)
            .ok_or("task count overflow")?
    );
    assert_eq!(accepted.aliases.len(), 2);
    for (alias, name, output) in [
        ("direct", "measurement", "worker_result"),
        ("clock:calibrate", "offset", "final_text"),
    ] {
        let id = accepted
            .aliases
            .get(alias)
            .ok_or("missing comparison member")?;
        assert_eq!(accepted.exports.get(name), Some(&export(id, output)));
        let origin = owner
            .task(&workflow, id)
            .await?
            .method_origin
            .ok_or("missing source")?;
        assert_eq!(&origin.use_id, use_id);
        assert_eq!(origin.alias, alias);
        assert_eq!(origin.aliases, accepted.aliases);
        assert_eq!(origin.exports, accepted.exports);
        assert!(!origin.local_changes);
    }
    Ok(accepted)
}
