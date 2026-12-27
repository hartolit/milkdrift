//! Race the same change of direction against an owner's measurement.
//! Only the external endpoint can release the held response.
use super::{
    ControlClient, EvidenceResult, Path, REDIRECT, REVIEWER, TaskStateDto, Value,
    WorkflowDecisionDto, WorkflowReceipt, assessment, authorize, await_provider, client, completed,
    decide, ensure, json, provider, settled, supply, write_private,
};

pub(super) struct Measurement {
    key: &'static str,
    source: String,
    receipt: WorkflowReceipt,
}

pub(super) async fn measure(
    directory: &Path,
    browser: &Value,
    observations: &[Value; 2],
    hold: bool,
) -> EvidenceResult<Measurement> {
    let api = client(browser, "a")?;
    let key = if hold { "during" } else { "after" };
    let (grant, source) = authorize(&api, key, &format!("Redirect {key} the manual trace")).await?;
    let id = &grant.workflow_id;
    let withdrawn = decide(
        &api,
        id,
        grant.generation,
        &format!("{key}-disable"),
        WorkflowDecisionDto::DisableAssessment {
            check: "objective".into(),
            reason: "I will take the measurement.".into(),
        },
    )
    .await?;
    let bound = supply(&api, &withdrawn, key, observations).await?;
    let before = completed(&api, &bound, 1).await?;
    let session = api.task_session().await?;
    let profile = session
        .authoring
        .iter()
        .find(|item| item.capability.id == REVIEWER)
        .ok_or("reviewer unavailable")?;
    let timing = provider::select(observations, provider::REFRESH)?;
    if hold {
        write_private(&directory.join("hold"), b"")?;
    }
    let receipt = api.change_workflow(id, &serde_json::from_value(json!({
        "request_id":format!("{key}-measure"), "expected_generation":before.generation,
        "changes":[{"kind":"add","alias":"manual","definition":{
            "title":"Measure both terminals", "description":"Measure client refresh independently.",
            "instructions":provider::REFRESH, "authoring_generation":profile.generation,
            "capability":profile.capability,
            "inputs":{"timing":{"kind":"inline","value":{"kind":"text","text":serde_json::to_string(&timing)?}}},
            "outputs":{"final_text":{"required":true,"media_type":"text/plain","max_bytes":16384}},
            "dependencies":[],"required":false,"corrective_of":null,"paths":[]
        }}]
    }))?).await?;
    let observed = if hold {
        await_provider(directory, "entered").await?;
        api.workflow(id).await?
    } else {
        completed(&api, &receipt, 2).await?
    };
    let measured = receipt
        .aliases
        .get("manual")
        .ok_or("no owner measurement")?;
    let expected = if hold {
        TaskStateDto::Running
    } else {
        TaskStateDto::Completed
    };
    ensure(
        assessment(&observed)?.status == "disabled"
            && observed
                .tasks
                .iter()
                .any(|task| task.id == *measured && task.entered && task.state == expected),
        "manual measurement did not reach the expected side of settlement",
    )?;
    decide(
        &api,
        id,
        observed.generation,
        &format!("{key}-redirect"),
        WorkflowDecisionDto::Redirect {
            objective: REDIRECT.into(),
            reason: "A direct read cannot isolate browser refresh.".into(),
            dissent: Some(source.clone()),
            carry: vec![],
        },
    )
    .await?;
    if hold {
        write_private(&directory.join("release"), b"")?;
        completed(&api, &receipt, 2).await?;
    }
    Ok(Measurement {
        key,
        source,
        receipt,
    })
}

pub(super) async fn challenge(
    directory: &Path,
    api: &ControlClient,
    case: &Measurement,
) -> EvidenceResult {
    let id = &case.receipt.workflow_id;
    let current = api.workflow(id).await?;
    ensure(
        api.workflow_receipt(&case.receipt.request_id).await? == case.receipt,
        "owner measurement receipt changed on restart",
    )?;
    decide(
        api,
        id,
        current.generation,
        &format!("{}-resume", case.key),
        WorkflowDecisionDto::Assess {
            check: "objective".into(),
            reviewer: REVIEWER.into(),
            sources: vec![case.source.clone()],
            round_limit: 2,
            stall_limit: 2,
            reason: "Check whether either terminal needs another trace.".into(),
        },
    )
    .await?;
    let view = settled(api, id).await?;
    write_private(
        &directory.join(format!("{}-return.json", case.key)),
        &serde_json::to_vec_pretty(&view)?,
    )?;
    let review = assessment(&view)?;
    let decision = review.decisions.first().ok_or("missing repeat decision")?;
    ensure(
        review.rounds == 1
            && decision.disposition == "refused"
            && decision.tasks.is_empty()
            && decision.reason.contains("already tried")
            && view.admitted_tasks == 3
            && view.admitted_model_batches == 0
            && view.admissions.iter().any(|row| {
                row.task_id == decision.source
                    && row.status == "dismissed"
                    && row.aliases.is_empty()
            }),
        "an earlier manual trace did not prevent the renamed attempt",
    )
}
