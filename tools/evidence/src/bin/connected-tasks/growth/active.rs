//! Keep one chain of named answers across expiry, independent renewals and restarts.
//! Only the daemon decides when an input, dependency or correction permits a start.
mod expiry;
mod fairness;
mod pressure;
mod repair;
mod storage;

use super::{Closure, Daemon, client, close_batch, edit, ready, renewal, verify_pages};
use crate::model::delay_review;
use milkdrift_blueprint::MAX_TASK_BATCH_ACTIONS;
use milkdrift_control_client::ControlClient;
use milkdrift_control_protocol::tasks::{
    ChangeWorkflowRequest, CreateWorkflowRequest, DependencyPredicateDto, InputBinding, InputValue,
    TaskChangeDto, TaskDefinitionDto, TaskReadDto, TaskStateDto, WorkflowAccountDto,
    WorkflowDecisionDto, WorkflowOperationDto, WorkflowReadDto, WorkflowReceipt,
};
use milkdrift_evidence::{
    EvidenceResult,
    application::{ensure, write_private},
};
use milkdrift_persistence::WorkflowLoad;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

const BRIEF: &str = "A slow display and a slow commit can look identical";
const POLL: Duration = Duration::from_millis(25);
const TASK_TIMEOUT: Duration = Duration::from_secs(45);

struct Publication {
    producer: String,
    artifact: String,
}

struct Exercise<'a> {
    root: &'a Path,
    binary: &'a Path,
    instance: &'a mut Daemon,
    api: ControlClient,
    workflow: String,
    direction: Option<u64>,
    account: WorkflowAccountDto,
    active_limits: WorkflowLoad,
    elapsed_ms: u64,
    answer: String,
    previous: Option<Publication>,
    calls: u32,
    approvals: Vec<renewal::Approval>,
    refused: Vec<u32>,
    withdrawals: expiry::Withdrawals,
}

fn probe(producer: Option<&Publication>) -> EvidenceResult<TaskDefinitionDto> {
    let mut definition: TaskDefinitionDto = serde_json::from_value(json!({
        "title":"Compare one observed revision","description":"",
        "instructions":"Identify the timestamps to compare for this report.",
        "capability":{"id":"controlled-model","operation":"model.generate"},
        "inputs":{
            "brief":{"kind":"supplied","name":"brief","optional":false},
            "prior":{"kind":"supplied","name":"seed","optional":false}
        },
        "outputs":{"final_text":{"required":true,"media_type":"text/plain","max_bytes":16384}},
        "dependencies":[],"required":true,"corrective_of":null,"paths":[]
    }))?;
    if let Some(source) = producer {
        definition.dependencies.push(source.producer.clone());
        definition
            .dependency_predicates
            .insert(source.producer.clone(), DependencyPredicateDto::Success);
        definition.inputs.insert(
            "prior".into(),
            InputBinding::TaskOutput {
                task: source.producer.clone(),
                output: "final_text".into(),
                optional: false,
            },
        );
    }
    Ok(definition)
}

fn bind(value: InputValue) -> TaskChangeDto {
    TaskChangeDto::BindInput {
        name: "brief".into(),
        value,
    }
}

fn brief() -> InputValue {
    InputValue::Text { text: BRIEF.into() }
}

fn add(alias: &str, definition: TaskDefinitionDto) -> TaskChangeDto {
    TaskChangeDto::Add {
        alias: alias.into(),
        definition,
    }
}

fn alias(receipt: &WorkflowReceipt, name: &str) -> EvidenceResult<String> {
    receipt
        .aliases
        .get(name)
        .cloned()
        .ok_or_else(|| format!("{} omitted the {name} task", receipt.request_id).into())
}

// Starts and reports can advance the generation beyond the last command receipt.
async fn change(
    api: &ControlClient,
    row: &WorkflowReadDto,
    changes: Vec<TaskChangeDto>,
) -> EvidenceResult<WorkflowReceipt> {
    let request = ChangeWorkflowRequest {
        request_id: format!("active-{}", row.generation),
        expected_generation: row.generation,
        changes,
    };
    Ok(api.change_workflow(&row.id, &request).await?)
}

pub(super) async fn run(
    root: &Path,
    binary: &Path,
    instances: &mut [Daemon],
    steered: bool,
) -> EvidenceResult<Value> {
    let instance = instances.first_mut().ok_or("missing fixture daemon")?;
    let api = client(instance)?;
    let mut limits = api.task_session().await?.limits;
    limits.tasks = 4096;
    let active_limits = storage::load(
        &instance
            .retention_client()?
            .task_session()
            .await?
            .host_capacity
            .ok_or("missing configured active limits")?
            .active_limits,
    );
    // At admission one the same answer bytes must come from a supplied value.
    // All later probes select the actual preceding publication instead.
    let answer = delay_review(&[json!({"role":"user","content":BRIEF})])
        .ok_or("controlled endpoint has no timing example")?;
    let create: CreateWorkflowRequest = serde_json::from_value(json!({
        "request_id":"active-growth","title":"Compare delivery timing","description":"",
        "tasks":[{"alias":"compare","definition":probe(None)?}],
        "inputs":{"seed":{"kind":"text","text":answer},"brief":brief()},
        "finish_when_settled":false,"limits":limits
    }))?;
    let started = Instant::now();
    let original = api.create_workflow(&create).await?;
    let first = Sample::accepted(
        1,
        started,
        alias(&original, "compare")?,
        Activation::Create,
        &original,
    );
    let mut run = Exercise {
        root,
        binary,
        instance,
        api,
        workflow: original.workflow_id.clone(),
        direction: None,
        active_limits,
        account: WorkflowAccountDto {
            revision: 1,
            tasks: limits.tasks,
            model_batches: limits.model_batches,
            active_execution_ms: limits.active_execution_ms,
        },
        elapsed_ms: 0,
        answer,
        previous: None,
        calls: 0,
        approvals: Vec::new(),
        refused: Vec::new(),
        withdrawals: expiry::Withdrawals::default(),
    };
    let mut observations = Vec::new();
    let mut samples = Vec::new();
    let mut first = run.observe(first, &mut samples).await?;
    if steered {
        first = run.enroll(&first).await?;
    }
    let mut receipt = run.checkpoint(&first, &samples, &mut observations).await?;
    let mut row = run.read(1).await?;
    // Four ordinary adds follow both the initial create and each later
    // supply. Each sample records its actual count rather than the group end.
    for target in [5, 257, 481, 4096, 4097, 8192] {
        samples.clear();
        if target == 4097 {
            // The very first admission after renewal must be useful work.
            row = run.read(4096).await?;
        } else if target != 5 {
            let held = run
                .grow(
                    receipt,
                    u32::try_from(row.admitted_tasks)?,
                    target - 4,
                    &mut observations,
                )
                .await?;
            row = run.observe(held, &mut samples).await?;
        }
        while row.admitted_tasks < u64::from(target) {
            let additions = vec![add("compare", probe(run.previous.as_ref())?)];
            let started = Instant::now();
            let accepted = change(&run.api, &row, additions).await?;
            let sample = Sample::accepted(
                u32::try_from(row.admitted_tasks)? + 1,
                started,
                alias(&accepted, "compare")?,
                Activation::Add,
                &accepted,
            );
            row = run.observe(sample, &mut samples).await?;
        }
        receipt = run.checkpoint(&row, &samples, &mut observations).await?;
        if target == 5 {
            let (after, result) = Box::pin(run.repair()).await?;
            row = after;
            observations.push(result);
            receipt = change(&run.api, &row, vec![bind(brief())]).await?;
        }
        if u64::from(target) == run.account.tasks {
            run.exhaust(&mut receipt, target).await?;
        }
    }
    ensure(
        run.refused == [4096, 6144, 8192] && run.approvals.len() == 2,
        "missing exhausted account or independent approval",
    )?;
    if steered {
        crate::assessment::decide(
            &run.api,
            &run.workflow,
            receipt.generation,
            "growth-finish",
            WorkflowDecisionDto::Finish {
                reason: "All measured probes returned the expected answers".into(),
            },
        )
        .await?;
    } else {
        edit(&run.api, &mut receipt, vec![TaskChangeDto::Finish]).await?;
    }
    let before = run.read(8192).await?;
    ensure(
        before.state == "completed" && before.task_count == 31 && before.expired_tasks == 8161,
        "expected the completed chain and corrections, with only withdrawn fillers expired",
    )?;
    renewal::verify_create(&run.api, &create, &original).await?;
    let mut approvals = Vec::new();
    for approval in &run.approvals {
        approval.replay(run.instance).await?;
        approvals.push(approval.details()?);
    }
    ensure(
        run.api.workflow(&run.workflow).await? == before,
        "replay or conflict changed the final workflow",
    )?;
    let captures = fs::read_dir(root.join("controlled-model"))?
        .try_fold(0_usize, |n, entry| entry.map(|_| n + 1))?;
    ensure(
        run.calls == 27 && captures == 2 * usize::try_from(run.calls)?,
        "restart or replay lost or duplicated a controlled request",
    )?;
    let fairness = Box::pin(fairness::run(run.instance)).await?;
    let pressure = Box::pin(pressure::run(run.instance, binary, &run.withdrawals)).await?;
    // Pressure restarts the daemon. Recover the oldest authoring keys
    // again after both reclamation and a real receipt-capacity refusal.
    let api = client(run.instance)?;
    run.withdrawals.replay(&api).await?;
    renewal::verify_create(&api, &create, &original).await?;
    ensure(
        api.workflow(&run.workflow).await? == before,
        "the oldest keys or the measured workflow changed under pressure",
    )?;
    Ok(json!({
        "pressure":pressure,
        "fairness":fairness,
        "workflow_id":run.workflow,"admissions":before.admitted_tasks,"direction":run.direction,
        "stopped_before_entry":run.withdrawals.stops(),
        "retained_tasks":before.task_count,"expired_tasks":before.expired_tasks,
        "create_and_withdrawal_replayed_after_pressure":true,
        "active_execution_ms":before.active_execution_ms,"final_generation":before.generation,
        "probe_input_bytes":run.answer.len()+BRIEF.len(),"probe_answer_bytes":run.answer.len(),
        "model_calls":run.calls,"refused_at":run.refused,"renewals":approvals,
        "exact_create_replay":true,"changed_reuse":"conflict","observations":observations,
        "poll_interval_ms":POLL.as_millis(),"task_timeout_secs":TASK_TIMEOUT.as_secs(),
        "batch":MAX_TASK_BATCH_ACTIONS,"limits_at_create":limits,"active_limits":active_limits
    }))
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Activation {
    Create,
    Add,
    BindInput { admitted_at_count: u32 },
}

impl Activation {
    // The input edit's receipt has no daemon timestamp. The admission
    // precedes the input, so it cannot stand in for the time of readiness.
    fn ready_delay_ms(self, admitted: u64, started: u64) -> EvidenceResult<Option<u64>> {
        let delay = started
            .checked_sub(admitted)
            .ok_or("probe clock reversed")?;
        Ok(match self {
            Self::Create | Self::Add => Some(delay),
            Self::BindInput { .. } => None,
        })
    }
}

struct Sample {
    admissions: u32,
    task: String,
    command: Activation,
    command_generation: u64,
    settled_generation: u64,
    submitted: Instant,
    accepted_us: u128,
    observed_entry_us: Option<u128>,
    observed_end_us: u128,
    reads: u32,
}

impl Sample {
    fn accepted(
        admissions: u32,
        submitted: Instant,
        task: String,
        command: Activation,
        receipt: &WorkflowReceipt,
    ) -> Self {
        Self {
            admissions,
            task,
            command,
            command_generation: receipt.generation,
            settled_generation: 0,
            submitted,
            accepted_us: submitted.elapsed().as_micros(),
            observed_entry_us: None,
            observed_end_us: 0,
            reads: 0,
        }
    }
}

impl Exercise<'_> {
    async fn enroll(&mut self, row: &WorkflowReadDto) -> EvidenceResult<WorkflowReadDto> {
        let session = self.api.task_session().await?;
        let mut operations = Vec::new();
        for id in ["controlled-model", "cargo-report"] {
            let selected = session
                .authoring
                .iter()
                .find(|item| item.capability.id == id)
                .ok_or("missing controlled selection")?;
            operations.push(WorkflowOperationDto {
                capability: id.into(),
                operation: selected.capability.operation.clone(),
                generation: selected.generation,
                allow_tools: false,
                allow_writes: true,
            });
        }
        let first = self.previous.as_ref().ok_or("missing first measurement")?;
        let enrolled = crate::assessment::decide(
            &self.api,
            &row.id,
            row.generation,
            "growth-enroll",
            WorkflowDecisionDto::Enroll {
                objective: "Compare delivery timing across renewals".into(),
                reason: "Keep the first sample and the same two controlled executors".into(),
                carry: vec![first.producer.clone()],
                operations,
                checks: Vec::new(),
            },
        )
        .await?;
        self.direction = Some(enrolled.generation);
        self.read(1).await
    }

    async fn read(&self, admissions: u32) -> EvidenceResult<WorkflowReadDto> {
        let row = self.api.workflow(&self.workflow).await?;
        ensure(
            row.id == self.workflow
                && row
                    .review
                    .as_ref()
                    .and_then(|r| r.direction.as_ref())
                    .map(|d| d.version)
                    == self.direction
                && u64::from(row.task_count).checked_add(row.expired_tasks)
                    == Some(row.admitted_tasks)
                && row.admitted_tasks == u64::from(admissions)
                && row.account == self.account
                && row.limits.tasks == self.account.tasks
                && row.active_execution_ms >= self.elapsed_ms
                && row.admitted_model_batches == 0
                && row.wait_question.is_none(),
            "workflow identity, admission, spending or allowance changed unexpectedly",
        )?;
        Ok(row)
    }

    fn capture(&mut self, report: Option<&str>) -> EvidenceResult {
        let text = report.unwrap_or(&self.answer);
        let path = self
            .root
            .join(format!("controlled-model/request-{}.json", self.calls));
        let body: Value = serde_json::from_slice(&fs::read(path)?)?;
        let messages = body
            .get("messages")
            .and_then(Value::as_array)
            .ok_or("model messages absent")?;
        ensure(
            messages.iter().any(|message| {
                message.get("role").and_then(Value::as_str) == Some("user")
                    && message
                        .get("content")
                        .is_some_and(|content| content.to_string().contains(text))
            }),
            "the controlled endpoint did not receive the selected bytes",
        )?;
        self.calls = self.calls.checked_add(1).ok_or("capture count overflow")?;
        Ok(())
    }

    async fn observe(
        &mut self,
        mut sample: Sample,
        samples: &mut Vec<Sample>,
    ) -> EvidenceResult<WorkflowReadDto> {
        let id = sample.task.clone();
        let task = self
            .settled(&id, TaskStateDto::Completed, Some(&mut sample))
            .await?;
        let frozen = task.frozen.as_ref().ok_or("missing start")?;
        let prior = frozen.inputs.get("prior").ok_or("missing prior input")?;
        ensure(
            frozen
                .inputs
                .get("brief")
                .and_then(|input| input.text.as_deref())
                == Some(BRIEF)
                && match &self.previous {
                    None => prior.text.as_deref() == Some(&self.answer),
                    Some(source) => {
                        prior.artifact_id.as_ref() == Some(&source.artifact)
                            && matches!(task.definition.inputs.get("prior"),
                            Some(InputBinding::TaskOutput{task,output,optional:false})
                            if task == &source.producer && output == "final_text")
                    }
                },
            "start lost the selected supplied text or pinned answer",
        )?;
        let result = self.api.task_result(&self.workflow, &task.id).await?;
        let output = result
            .outputs
            .get("final_text")
            .ok_or("missing named answer")?;
        ensure(
            result.text.starts_with(&self.answer)
                && output.available
                && output.bytes == u64::try_from(self.answer.len())?,
            "answer changed size or content",
        )?;
        self.capture(None)?;
        self.previous = Some(Publication {
            producer: task.id,
            artifact: output.artifact_id.clone().ok_or("answer unavailable")?,
        });
        let row = self.read(sample.admissions).await?;
        ensure(
            row.pause.is_none(),
            "probe settled behind an unexpected pause",
        )?;
        self.elapsed_ms = row.active_execution_ms;
        sample.settled_generation = row.generation;
        samples.push(sample);
        Ok(row)
    }

    async fn settled(
        &self,
        task: &str,
        expected: TaskStateDto,
        mut sample: Option<&mut Sample>,
    ) -> EvidenceResult<TaskReadDto> {
        tokio::time::timeout(TASK_TIMEOUT, async {
            loop {
                let current = self.api.task(&self.workflow, task).await?;
                let entered = current.frozen.as_ref().is_some_and(|start| start.entered);
                if let Some(sample) = sample.as_deref_mut() {
                    sample.reads += 1;
                    let elapsed = sample.submitted.elapsed().as_micros();
                    if entered {
                        sample.observed_entry_us.get_or_insert(elapsed);
                    }
                    sample.observed_end_us = elapsed;
                }
                if !matches!(current.state, TaskStateDto::Queued | TaskStateDto::Running) {
                    ensure(
                        current.id == task
                            && current.state == expected
                            && entered
                            && current.started_at.is_some()
                            && current.ended_at.is_some()
                            && current.result.is_some(),
                        &format!(
                            "task {task} expected entered {expected:?}, found {:?}",
                            current.state
                        ),
                    )?;
                    return Ok(current);
                }
                tokio::time::sleep(POLL).await;
            }
        })
        .await
        .map_err(|_| format!("task {task} did not settle in {TASK_TIMEOUT:?}"))?
    }

    async fn exhaust(&mut self, receipt: &mut WorkflowReceipt, count: u32) -> EvidenceResult {
        let before = self.read(count).await?;
        ensure(
            before.generation == receipt.generation
                && before.admitted_tasks == before.account.tasks,
            "admissions did not reach the current account ceiling",
        )?;
        renewal::verify_exhaustion(&self.api, receipt, &probe(None)?, &before).await?;
        self.refused.push(count);
        if count != 8192 {
            let approval = renewal::approve(self.instance, self.binary, receipt, &before).await?;
            self.api = client(self.instance)?;
            *receipt = approval.receipt.clone();
            self.account = approval.details()?.after;
            let after = self.read(count).await?;
            ensure(
                after.generation == receipt.generation
                    && after.active_execution_ms == before.active_execution_ms
                    && after.execution_grant == before.execution_grant,
                "renewal changed prior execution spending or grant",
            )?;
            self.approvals.push(approval);
        }
        Ok(())
    }

    async fn grow(
        &mut self,
        mut receipt: WorkflowReceipt,
        mut count: u32,
        through: u32,
        observations: &mut Vec<Value>,
    ) -> EvidenceResult<Sample> {
        // Keep the next consumer's link live throughout growth. The pause also
        // prevents scheduler diagnostics racing each filler batch's withdrawal.
        let additions = vec![
            TaskChangeDto::Wait {
                question: "Hold the next review until its brief arrives".into(),
            },
            bind(InputValue::Absent),
            add("compare", probe(self.previous.as_ref())?),
        ];
        edit(&self.api, &mut receipt, additions).await?;
        count += 1;
        let activation = Activation::BindInput {
            admitted_at_count: count,
        };
        let task = alias(&receipt, "compare")?;
        let pause_generation = receipt.generation;
        let batch = u32::try_from(MAX_TASK_BATCH_ACTIONS)?;
        let mut filler = probe(None)?;
        filler.required = false;
        while count < through {
            let stop = through.min(u32::try_from(self.account.tasks)?);
            let amount = batch.min(stop.checked_sub(count).ok_or("admissions passed ceiling")?);
            ensure(amount > 0, "cannot advance without a renewal")?;
            let closure = if self.withdrawals.ids.is_empty() {
                Closure::Remove
            } else {
                Closure::Stop
            };
            let request = close_batch(&self.api, &mut receipt, &filler, amount, closure).await?;
            self.withdrawals.record(request, &receipt)?;
            count += amount;
            if u64::from(count) == self.account.tasks {
                self.exhaust(&mut receipt, count).await?;
            }
        }
        let paused = self.read(count).await?;
        ensure(
            paused
                .pause
                .as_ref()
                .is_some_and(|pause| pause.generation == pause_generation)
                && paused.generation == receipt.generation
                && paused.active_execution_ms == self.elapsed_ms,
            "withdrawals changed the pause or spending",
        )?;
        let (collected, storage) =
            Box::pin(self.expire(&paused, &receipt, &task, observations)).await?;
        change(
            &self.api,
            &collected,
            vec![TaskChangeDto::Resume { pause_generation }],
        )
        .await?;
        // Wait for the daemon's explanation to commit before issuing another
        // guarded edit. No client polls during the idle observation.
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let queued = self.api.task(&self.workflow, &task).await?;
                ensure(
                    queued.state == TaskStateDto::Queued && queued.frozen.is_none(),
                    "missing required input did not prevent entry",
                )?;
                if queued
                    .reason
                    .as_deref()
                    .is_some_and(|reason| reason.contains("brief"))
                {
                    return Ok::<(), milkdrift_evidence::EvidenceError>(());
                }
                tokio::time::sleep(POLL).await;
            }
        })
        .await
        .map_err(|_| "missing-input wait was never observed")??;
        let waiting = self.read(count).await?;
        ensure(
            waiting.pause.is_none(),
            "resume did not release its own pause",
        )?;
        let trace = self
            .instance
            .cost
            .as_ref()
            .ok_or("missing active cost trace")?;
        let prior = trace.position()?;
        let idle = Instant::now();
        tokio::time::sleep(Duration::from_secs(2)).await;
        let idle_us = idle.elapsed().as_micros();
        let interval = trace.idle(prior)?;
        ensure(
            self.read(count).await? == waiting,
            "idle workflow changed without input",
        )?;
        observations.push(json!({
            "phase":"waiting_for_input","admissions":count,"task":task,
            "pause_generation":pause_generation,"before_resume":storage,
            "idle_us":idle_us,"idle_generation":waiting.generation,"idle":interval,
        }));
        let submitted = Instant::now();
        let accepted = change(&self.api, &waiting, vec![bind(brief())]).await?;
        Ok(Sample::accepted(
            count, submitted, task, activation, &accepted,
        ))
    }
}

#[test]
fn input_wait_does_not_count_as_scheduling_latency() -> EvidenceResult {
    assert_eq!(Activation::Create.ready_delay_ms(10, 11)?, Some(1));
    assert_eq!(Activation::Add.ready_delay_ms(10, 10)?, Some(0));
    assert!(Activation::Add.ready_delay_ms(19, 18).is_err());
    let supplied = Activation::BindInput {
        admitted_at_count: 11,
    };
    assert_eq!(supplied.ready_delay_ms(10, 100_000)?, None);
    Ok(())
}
