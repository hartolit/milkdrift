//! Prepare actual process results through public workflow commands. Keep the
//! large workflow first so every nonmatch traverses exactly the same bytes.
use milkdrift_control_client::ControlClient;
use milkdrift_control_protocol::tasks::{
    ChangeWorkflowRequest, CreateWorkflowRequest, TaskChangeDto, TaskDefinitionDto, TaskStateDto,
    WorkflowReadDto,
};
use milkdrift_evidence::{EvidenceResult, application::ensure};
use serde_json::json;
use std::time::Duration;

pub(super) const LARGE: usize = 2_000_000;
pub(super) const COUNT: usize = 50;
pub(super) const EARLY: &str = "archive";
pub(super) const LATE: &str = "needle";
const PROFILE: &str = "cargo-report";

pub(super) struct Fixture {
    pub(super) first: String,
    pub(super) second: String,
    stop: String,
    ready: String,
    generation: u64,
}

fn task(generation: u64, size: &str) -> EvidenceResult<TaskDefinitionDto> {
    Ok(serde_json::from_value(json!({
        "title":"Publish text", "description":"Controlled process output",
        "instructions":"Write the requested size of plain text.",
        "capability":{"id":PROFILE,"operation":"process.execute"},
        "authoring_generation":generation,
        "inputs":{"file":{"kind":"inline","value":{"kind":"text","text":size}}},
        "outputs":{"report":{"media_type":"text/plain","required":true,"max_bytes":LARGE}},
        "dependencies":[],"required":true,"corrective_of":null,"paths":[],
        "tools":[],"actions":null
    }))?)
}

async fn settle(api: &ControlClient, id: &str, count: usize) -> EvidenceResult<WorkflowReadDto> {
    tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            let view = api.workflow(id).await?;
            ensure(
                view.tasks.len() == count && view.next_task_cursor.is_none(),
                "unexpected pressure fixture population",
            )?;
            if view
                .tasks
                .iter()
                .all(|task| task.state == TaskStateDto::Completed)
            {
                return Ok(view);
            }
            if let Some(task) = view.tasks.iter().find(|task| {
                !matches!(
                    task.state,
                    TaskStateDto::Completed | TaskStateDto::Running | TaskStateDto::Queued
                )
            }) {
                return Err(
                    format!("pressure setup failed: {:?} {:?}", task.state, task.reason).into(),
                );
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await?
}

pub(super) async fn seed(api: &ControlClient, name: &str, extra: usize) -> EvidenceResult<Fixture> {
    let session = api.task_session().await?;
    ensure(
        api.workflows("", None, 1).await?.items.is_empty(),
        "measurement store already populated",
    )?;
    let generation = session
        .authoring
        .iter()
        .find(|item| {
            item.capability.id == PROFILE && item.capability.operation == "process.execute"
        })
        .ok_or("text producer absent")?
        .generation;
    // Use the namespace owner to pick sortable keys. Validate their order
    // through discovery before collecting any times.
    let mut keys = Vec::new();
    for index in 0..4 + extra {
        let key = format!("load-{index}");
        let id = milkdrift_runtime::TaskRuntime::workflow_identity(
            &format!("human:browser-{name}"),
            &key,
        )?;
        keys.push((id.to_string(), key));
    }
    keys.sort();
    let mut ids = Vec::new();
    for (index, (expected, key)) in keys.into_iter().enumerate() {
        let count = if index == 0 { COUNT / 2 } else { 1 };
        let title = match index {
            0 => EARLY,
            1 => LATE,
            _ => "Control",
        };
        let definition = task(generation, if index == 0 { "large" } else { "small" })?;
        let work: Vec<_> = (0..count)
            .map(|id| json!({"alias":format!("item-{id}"),"definition":definition}))
            .collect();
        let create: CreateWorkflowRequest = serde_json::from_value(json!({
            "request_id":key,"title":title,"description":"Controlled text discovery",
            "tasks":work,"inputs":{},"finish_when_settled":false,"limits":null
        }))?;
        let receipt = api.create_workflow(&create).await?;
        ensure(
            receipt.workflow_id == expected,
            "measurement key changed destination",
        )?;
        let view = settle(api, &expected, count).await?;
        if index == 0 {
            let more = ChangeWorkflowRequest {
                request_id: "remaining-text".into(),
                expected_generation: view.generation,
                changes: (count..COUNT)
                    .map(|id| TaskChangeDto::Add {
                        alias: format!("item-{id}"),
                        definition: definition.clone(),
                    })
                    .collect(),
            };
            api.change_workflow(&expected, &more).await?;
            settle(api, &expected, COUNT).await?;
        }
        ids.push(expected);
    }
    let page = api.workflows("", None, 100).await?;
    ensure(
        page.next_cursor.is_none() && page.items.iter().map(|item| &item.id).eq(&ids),
        "discovery order or population changed",
    )?;
    let mut ids = ids.into_iter();
    Ok(Fixture {
        first: ids.next().ok_or("missing archive")?,
        second: ids.next().ok_or("missing answer")?,
        stop: ids.next().ok_or("missing stop target")?,
        ready: ids.next().ok_or("missing ready target")?,
        generation,
    })
}

pub(super) struct Control {
    pub(super) workflow: String,
    pub(super) request: ChangeWorkflowRequest,
}

impl Fixture {
    pub(super) async fn prepare(
        &self,
        api: &ControlClient,
        trial: usize,
    ) -> EvidenceResult<(Control, Control)> {
        let add = |size: &str, generation| -> EvidenceResult<ChangeWorkflowRequest> {
            Ok(ChangeWorkflowRequest {
                request_id: format!("{size}-{trial}"),
                expected_generation: generation,
                changes: vec![TaskChangeDto::Add {
                    alias: "sample".into(),
                    definition: task(self.generation, size)?,
                }],
            })
        };
        let ready = Control {
            workflow: self.ready.clone(),
            request: add("small", api.workflow(&self.ready).await?.generation)?,
        };
        let held = add("hold", api.workflow(&self.stop).await?.generation)?;
        let receipt = api.change_workflow(&self.stop, &held).await?;
        let id = receipt.aliases.get("sample").ok_or("missing stop alias")?;
        let stop = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let view = api.workflow(&self.stop).await?;
                let row = view
                    .tasks
                    .iter()
                    .find(|item| &item.id == id)
                    .ok_or("stop target absent")?;
                if row.entered && row.state == TaskStateDto::Running {
                    return Ok::<_, Box<dyn std::error::Error + Send + Sync>>(Control {
                        workflow: self.stop.clone(),
                        request: ChangeWorkflowRequest {
                            request_id: row.stop_request_id.clone(),
                            expected_generation: view.generation,
                            changes: vec![TaskChangeDto::Stop { task: id.clone() }],
                        },
                    });
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await??;
        Ok((stop, ready))
    }
}
