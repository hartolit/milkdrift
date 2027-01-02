//! Shared method changes, ordinary local tasks and recovery through the public daemon.
#[path = "methods/authority.rs"]
mod authority;
#[path = "methods/capacity.rs"]
mod capacity;
#[cfg(target_os = "linux")]
#[path = "methods/handoff.rs"]
mod handoff;
#[path = "methods/model.rs"]
mod model;

use super::support::*;
use milkdrift_control_protocol::{
    methods::{
        MethodCallDto, MethodCommandDto, MethodCommandRequest, MethodDto, MethodExportDto,
        MethodParameterDto, MethodPreviewDto, MethodReceiptDto, MethodSelectionDto,
        MethodTemplateDto,
    },
    tasks::{DependencyPredicateDto, TaskOutputDeclarationDto, WorkflowReceipt},
};
use model::Fixture;

fn command(key: &str, command: MethodCommandDto) -> MethodCommandRequest {
    MethodCommandRequest {
        request_id: key.into(),
        command,
    }
}

fn save(
    key: &str,
    original: Option<&MethodDto>,
    template: MethodTemplateDto,
) -> MethodCommandRequest {
    command(
        key,
        MethodCommandDto::Save {
            method_id: original.map(|source| source.id.clone()),
            expected_generation: original.map_or(0, |source| source.generation),
            template,
        },
    )
}

fn delete(source: &MethodDto) -> MethodCommandRequest {
    command(
        &format!("delete-{}", source.id),
        MethodCommandDto::Delete {
            method_id: source.id.clone(),
            expected_generation: source.generation,
        },
    )
}

fn queue(
    key: &str,
    replace: Option<&MethodReceiptDto>,
    selection: &MethodSelectionDto,
    preview: MethodPreviewDto,
) -> MethodCommandRequest {
    command(
        key,
        MethodCommandDto::Queue {
            use_id: replace.map(|previous| previous.id.clone()),
            expected_version: replace.map_or(0, |previous| previous.generation),
            selection: selection.clone(),
            interface: preview.interface,
            envelope: preview.envelope,
        },
    )
}

fn activate(queued: &MethodReceiptDto) -> MethodCommandRequest {
    command(
        &queued.id,
        MethodCommandDto::Activate {
            use_id: queued.id.clone(),
            expected_version: queued.generation,
        },
    )
}

fn supplied(name: &str) -> InputBinding {
    InputBinding::Supplied {
        name: name.into(),
        optional: false,
    }
}

fn text(text: &str) -> InputBinding {
    InputBinding::Inline {
        value: InputValue::Text { text: text.into() },
    }
}

fn bind(name: &str, text: &str) -> TaskChangeDto {
    TaskChangeDto::BindInput {
        name: name.into(),
        value: InputValue::Text { text: text.into() },
    }
}

fn output(task: &str, output: &str) -> MethodExportDto {
    MethodExportDto {
        task: task.into(),
        output: output.into(),
    }
}

fn connect(task: &mut NewTaskDto, input: &str, source: &MethodExportDto) {
    task.definition.dependencies.push(source.task.clone());
    task.definition
        .dependency_predicates
        .insert(source.task.clone(), DependencyPredicateDto::Success);
    task.definition.inputs.insert(
        input.into(),
        InputBinding::TaskOutput {
            task: source.task.clone(),
            output: source.output.clone(),
            optional: false,
        },
    );
}

async fn model_definition(api: &ControlClient, capability: &str) -> TestResult<TaskDefinitionDto> {
    let contract = api
        .task_session()
        .await?
        .authoring
        .into_iter()
        .find(|entry| entry.capability.id == capability)
        .ok_or("model unavailable")?;
    let port = contract
        .outputs
        .into_iter()
        .find(|port| port.name == "final_text")
        .ok_or("no answer port")?;
    assert_eq!(port.media_type.as_deref(), Some("text/plain"));
    let mut definition = task_definition(&contract.capability.id, &contract.capability.operation);
    definition.authoring_generation = Some(contract.generation);
    definition.inputs.clear();
    definition.outputs.insert(
        port.name,
        TaskOutputDeclarationDto {
            required: true,
            media_type: port.media_type,
            max_bytes: port.max_bytes,
        },
    );
    Ok(definition)
}

fn task(base: &TaskDefinitionDto, alias: &str, instructions: &str) -> NewTaskDto {
    let mut definition = base.clone();
    definition.title = instructions.into();
    definition.instructions = instructions.into();
    NewTaskDto {
        alias: alias.into(),
        definition,
    }
}

struct Comparison {
    calibration: MethodDto,
    comparison: MethodDto,
    selection: MethodSelectionDto,
    prerequisite: String,
}

async fn publish(api: &ControlClient, request: &MethodCommandRequest) -> TestResult<MethodDto> {
    let accepted = api.method_command(request).await?;
    let saved = api.method(&accepted.id).await?;
    assert!(saved.can_edit);
    assert_eq!(saved.generation, accepted.generation);
    Ok(saved)
}

impl Comparison {
    async fn create(owner: &ControlClient, workflow_owner: &ControlClient) -> TestResult<Self> {
        let base = model_definition(owner, "writing-model").await?;
        let mut incident = task(&base, "incident", "Confirm the incident");
        incident
            .definition
            .inputs
            .insert("ticket".into(), supplied("ticket"));
        let mut create = create_request("delivery-investigation", false);
        create.title = "Delayed delivery".into();
        create.tasks = vec![incident];
        create.finish_when_settled = false;
        let work = workflow_owner.create_workflow(&create).await?;
        let prerequisite = work
            .aliases
            .get("incident")
            .ok_or("missing incident")?
            .clone();
        let initial = wait_task(
            workflow_owner,
            &work.workflow_id,
            &prerequisite,
            TaskStateDto::Queued,
        )
        .await?;
        assert!(initial.method_origin.is_none());

        let mut read = task(&base, "read", "Calibrate both clients");
        read.definition
            .inputs
            .insert("pair".into(), supplied("client"));
        let calibration = publish(
            owner,
            &save(
                "create-clock",
                None,
                MethodTemplateDto {
                    name: "Calibrate clocks".into(),
                    parameters: BTreeMap::from([("client".into(), MethodParameterDto::LateText)]),
                    instructions: BTreeMap::from([("clock".into(), "Report clock error.".into())]),
                    tasks: vec![read],
                    apply_instructions: BTreeMap::from([("read".into(), vec!["clock".into()])]),
                    calls: vec![],
                    exports: BTreeMap::from([("offset".into(), output("read", "final_text"))]),
                },
            ),
        )
        .await?;

        let mut review = task(&base, "review", "Review both traces");
        review
            .definition
            .inputs
            .insert("issue".into(), supplied("report"));
        let mut tasks = Vec::new();
        for alias in ["left", "right"] {
            let mut measure = task(&base, alias, &format!("Measure the {alias} client"));
            connect(&mut measure, "offset", &output("clock", "offset"));
            connect(&mut review, alias, &output(alias, "final_text"));
            tasks.push(measure);
        }
        tasks.push(review);
        let comparison = publish(
            owner,
            &save(
                "create-comparison",
                None,
                MethodTemplateDto {
                    name: "Compare delivery".into(),
                    parameters: BTreeMap::from([
                        ("report".into(), MethodParameterDto::Text),
                        ("fixture".into(), MethodParameterDto::LateText),
                    ]),
                    instructions: BTreeMap::new(),
                    apply_instructions: BTreeMap::new(),
                    tasks,
                    calls: vec![MethodCallDto {
                        alias: "clock".into(),
                        method_id: calibration.id.clone(),
                        bindings: BTreeMap::from([("client".into(), "fixture".into())]),
                    }],
                    exports: BTreeMap::from([
                        ("analysis".into(), output("review", "final_text")),
                        ("skew".into(), output("clock", "offset")),
                    ]),
                },
            ),
        )
        .await?;

        let selection = MethodSelectionDto {
            workflow_id: work.workflow_id,
            method_id: comparison.id.clone(),
            bindings: BTreeMap::from([
                ("report".into(), text("Delayed refresh")),
                ("fixture".into(), supplied("pair")),
            ]),
            prerequisites: BTreeMap::new(),
            purpose: "Distinguish refresh lag from clock skew".into(),
            automatic: false,
            reviewer: None,
        };
        Ok(Self {
            calibration,
            comparison,
            selection,
            prerequisite,
        })
    }

    async fn revise_clock(&mut self, owner: &ControlClient, key: &str, rule: &str) -> TestResult {
        let mut template = self.calibration.template.clone();
        template.instructions.insert("clock".into(), rule.into());
        self.calibration = publish(owner, &save(key, Some(&self.calibration), template)).await?;
        Ok(())
    }

    async fn queue(&self, user: &ControlClient, key: &str) -> TestResult<MethodReceiptDto> {
        let preview = user.preview_method(&self.selection).await?;
        Ok(user
            .method_command(&queue(key, None, &self.selection, preview))
            .await?)
    }
}

async fn change(
    api: &ControlClient,
    workflow: &str,
    key: &str,
    change: TaskChangeDto,
) -> Result<WorkflowReceipt, ClientError> {
    let request = ChangeWorkflowRequest {
        request_id: key.into(),
        expected_generation: api.workflow(workflow).await?.generation,
        changes: vec![change],
    };
    api.change_workflow(workflow, &request).await
}

fn alias<'a>(receipt: &'a MethodReceiptDto, name: &str) -> TestResult<&'a str> {
    Ok(receipt
        .aliases
        .get(name)
        .ok_or_else(|| format!("missing alias {name}"))?)
}

fn refused<T: std::fmt::Debug>(result: Result<T, ClientError>, expected: ErrorCode) {
    assert!(
        matches!(&result, Err(ClientError::Api(error)) if error.code == expected),
        "expected {expected:?}, observed {result:?}"
    );
}

fn revision(task: &TaskReadDto, definition: TaskDefinitionDto) -> TaskChangeDto {
    TaskChangeDto::Revise {
        task: task.id.clone(),
        expected_version: task.version,
        definition,
    }
}

async fn revise_review(
    user: &ControlClient,
    workflow: &str,
    activation: &MethodReceiptDto,
) -> TestResult {
    let review = user.task(workflow, alias(activation, "review")?).await?;
    assert_eq!(review.state, TaskStateDto::Queued);
    assert!(review.frozen.is_none());
    let mut definition = review.definition.clone();
    definition.outputs.clear();
    refused(
        change(
            user,
            workflow,
            "erase-export",
            revision(&review, definition),
        )
        .await,
        ErrorCode::InvalidInput,
    );
    let mut local = review.definition.clone();
    local.instructions.push_str(" Include the ticket number.");
    change(user, workflow, "review-ticket", revision(&review, local)).await?;
    let revised = user.task(workflow, &review.id).await?;
    assert_eq!(revised.version, 2);
    let origin = revised.method_origin.ok_or("local edit lost origin")?;
    assert!(origin.local_changes);
    assert_eq!(origin.aliases, activation.aliases);
    assert_eq!(origin.exports, activation.exports);
    Ok(())
}

async fn follow_from_fresh_client(api: &ControlClient) -> TestResult {
    let workflows = api.workflows("Delayed delivery", None, 10).await?;
    let workflow = &workflows.items.first().ok_or("lost workflow")?.id;
    let snapshot = api.workflow(workflow).await?;
    let completed = snapshot
        .tasks
        .iter()
        .find(|row| row.title == "Review both traces" && row.state == TaskStateDto::Completed)
        .ok_or("no completed review")?;
    let review = api.task(workflow, &completed.id).await?;
    let origin = review.method_origin.as_ref().ok_or("no origin")?;
    assert_eq!(origin.alias, "review");
    assert!(origin.local_changes);
    assert_eq!(origin.purpose, "Distinguish refresh lag from clock skew");
    let export = origin.exports.get("analysis").ok_or("no analysis export")?;
    assert_eq!(export, &output(&completed.id, "final_text"));
    let result = api.task_result(workflow, &export.task).await?;
    assert!(result.text.starts_with("Observed difference 42 ms"));
    let publication = result
        .outputs
        .get(&export.output)
        .ok_or("answer unavailable")?;
    assert!(publication.available && publication.artifact_id.is_some());
    let mut late = review.definition.clone();
    late.instructions.push_str(" Change a completed review.");
    refused(
        change(api, workflow, "too-late", revision(&review, late)).await,
        ErrorCode::Conflict,
    );
    assert_eq!(api.task(workflow, &completed.id).await?, review);

    let mut follow = task(
        &model_definition(api, "writing-model").await?,
        "explain",
        "Explain the comparison",
    );
    connect(&mut follow, "analysis", export);
    let accepted = change(
        api,
        workflow,
        "follow",
        TaskChangeDto::Add {
            alias: follow.alias,
            definition: follow.definition,
        },
    )
    .await?;
    let id = accepted.aliases.get("explain").ok_or("no follow-up")?;
    let answered = wait_task(api, workflow, id, TaskStateDto::Completed).await?;
    assert!(answered.method_origin.is_none());
    let frozen = answered.frozen.ok_or("missing start")?;
    let input = frozen.inputs.get("analysis").ok_or("missing evidence")?;
    assert_eq!(input.artifact_id, publication.artifact_id);
    assert!(
        answered
            .result
            .ok_or("no answer")?
            .text
            .starts_with("Investigate the 42 ms difference")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn current_nested_content_activates_once_and_a_fresh_client_follows_the_real_publication()
-> TestResult {
    let fixture = Fixture::new().await?;
    let daemon = fixture.start().await?;
    let owner = &daemon.client;
    let user = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let mut case = Comparison::create(owner, &user).await?;
    let workflow = case.selection.workflow_id.clone();
    let preview = user.preview_method(&case.selection).await?;
    assert!(preview.blocked.is_none());
    assert_eq!(preview.tasks.len(), 4);
    assert_eq!(preview.sources.len(), 2);
    assert_eq!(
        preview.exports.get("skew"),
        Some(&output("clock:read", "final_text"))
    );
    let original = queue("first-use", None, &case.selection, preview);
    let queued = user.method_command(&original).await?;
    case.revise_clock(owner, "clock-v2", "Report clock error in milliseconds.")
        .await?;
    let activation = activate(&queued);
    // Discard the reply body. Recovery must also work after both templates have gone.
    drop(
        reqwest::Client::new()
            .post(daemon.endpoint.join("v1/method-commands")?)
            .bearer_auth(OBSERVER_TOKEN)
            .json(&activation)
            .send()
            .await?
            .error_for_status()?,
    );
    let first = user.method_receipt(&queued.id).await?;
    assert_eq!(first.workflow_id.as_deref(), Some(workflow.as_str()));
    assert_eq!(first.aliases.len(), 4);
    assert_eq!(
        first.exports.get("skew"),
        Some(&output(alias(&first, "clock:read")?, "final_text"))
    );
    let clock = wait_task(
        &user,
        &workflow,
        alias(&first, "clock:read")?,
        TaskStateDto::Queued,
    )
    .await?;
    assert_eq!(clock.reason.as_deref(), Some("missing supplied input pair"));
    assert!(clock.frozen.is_none());
    assert_eq!(
        clock.definition.instructions,
        "Calibrate both clients\n\nReport clock error in milliseconds."
    );
    let origin = clock.method_origin.as_ref().ok_or("missing clock origin")?;
    assert_eq!(origin.use_id, queued.id);
    assert!(!origin.local_changes);
    assert!(
        origin
            .sources
            .iter()
            .any(|source| source.id == case.calibration.id && source.generation == 2)
    );
    assert!(
        origin
            .sources
            .iter()
            .any(|source| source.id == case.comparison.id && source.generation == 1)
    );
    revise_review(&user, &workflow, &first).await?;
    assert_eq!(owner.method(&case.comparison.id).await?, case.comparison);
    case.revise_clock(owner, "clock-v3", "Record clock error and drift.")
        .await?;
    case.selection
        .bindings
        .insert("fixture".into(), supplied("next-pair"));
    let next = case.queue(&user, "next-use").await?;
    let second = user.method_command(&activate(&next)).await?;
    let newer = user.task(&workflow, alias(&second, "clock:read")?).await?;
    assert_ne!(newer.id, clock.id);
    assert_eq!(
        newer.definition.instructions,
        "Calibrate both clients\n\nRecord clock error and drift."
    );
    assert_eq!(user.task(&workflow, &clock.id).await?, clock);
    owner.method_command(&delete(&case.comparison)).await?;
    owner.method_command(&delete(&case.calibration)).await?;
    drop(user);
    daemon.stop().await?;

    let daemon = fixture.start().await?;
    let user = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    assert!(user.methods().await?.items.is_empty());
    assert_eq!(user.method_command(&original).await?, queued);
    assert_eq!(user.method_receipt(&queued.id).await?, first);
    assert_eq!(user.method_command(&activation).await?, first);
    let mut changed = queued;
    changed.generation += 1;
    refused(
        user.method_command(&activate(&changed)).await,
        ErrorCode::Conflict,
    );
    assert!(
        user.method_uses(Some(&workflow), None)
            .await?
            .items
            .is_empty()
    );
    let row = user.workflow(&workflow).await?;
    assert_eq!(row.admitted_tasks, 9);
    assert_eq!(row.task_count, 9);
    assert_eq!(user.task(&workflow, &clock.id).await?, clock);
    change(&user, &workflow, "supply-pair", bind("pair", "fixture-17")).await?;
    let reviewed = wait_task(
        &user,
        &workflow,
        alias(&first, "review")?,
        TaskStateDto::Completed,
    )
    .await?;
    assert!(reviewed.definition.instructions.contains("ticket number"));
    let inputs = reviewed.frozen.ok_or("missing review start")?.inputs;
    for side in ["left", "right"] {
        let trace = user.task_result(&workflow, alias(&first, side)?).await?;
        let source = trace.outputs.get("final_text").ok_or("trace unavailable")?;
        assert!(source.artifact_id.is_some());
        assert_eq!(
            inputs.get(side).ok_or("missing measurement")?.artifact_id,
            source.artifact_id
        );
    }
    drop(user);
    follow_from_fresh_client(&client(&daemon.endpoint, OBSERVER_TOKEN)?).await?;
    fixture.stop(daemon).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_protects_saved_and_waiting_references_while_consumer_repairs_or_withdraws()
-> TestResult {
    let fixture = Fixture::new().await?;
    let daemon = fixture.start().await?;
    let owner = &daemon.client;
    let user = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let mut case = Comparison::create(owner, &user).await?;
    let workflow = &case.selection.workflow_id;
    let session = user.task_session().await?;
    assert!(session.can_use_methods && !session.can_edit_methods);
    assert!(owner.task_session().await?.can_edit_methods);
    let list = user.methods().await?;
    assert_eq!(list.items.len(), 2);
    assert!(list.items.iter().all(|entry| !entry.can_edit));
    let shared = user.method(&case.comparison.id).await?;
    assert!(!shared.can_edit);
    assert_eq!(shared.template, case.comparison.template);
    refused(
        user.method_command(&save("hijack", Some(&shared), shared.template.clone()))
            .await,
        ErrorCode::Unauthorized,
    );
    refused(
        user.method_command(&delete(&shared)).await,
        ErrorCode::Unauthorized,
    );
    refused(
        owner.method_command(&delete(&case.calibration)).await,
        ErrorCode::InvalidInput,
    );

    case.selection
        .bindings
        .insert("report".into(), supplied("incident-text"));
    let preview = user.preview_method(&case.selection).await?;
    assert!(
        preview
            .blocked
            .as_deref()
            .is_some_and(|reason| reason.contains("incident-text"))
    );
    let original = queue("needs-report", None, &case.selection, preview);
    let queued = user.method_command(&original).await?;
    let mut changed = original.clone();
    let MethodCommandDto::Queue { selection, .. } = &mut changed.command else {
        return Err("expected queue command".into());
    };
    selection.purpose.push_str(" A different purpose.");
    refused(user.method_command(&changed).await, ErrorCode::Conflict);
    refused(
        owner.method_command(&delete(&case.comparison)).await,
        ErrorCode::InvalidInput,
    );
    refused(
        user.method_command(&activate(&queued)).await,
        ErrorCode::InvalidInput,
    );
    assert_eq!(user.workflow(workflow).await?.admitted_tasks, 1);
    let affected = owner.method_uses(None, Some(&case.calibration.id)).await?;
    assert_eq!(affected.items.len(), 1);
    assert_eq!(
        affected.items.first().ok_or("nested use absent")?.id,
        queued.id
    );
    assert!(
        owner
            .method_uses(Some(workflow), None)
            .await?
            .items
            .is_empty()
    );
    refused(
        owner.method_command(&activate(&queued)).await,
        ErrorCode::NotFound,
    );

    let mut renamed = shared.template;
    renamed
        .parameters
        .remove("report")
        .ok_or("missing report")?;
    renamed
        .parameters
        .insert("symptom".into(), MethodParameterDto::Text);
    renamed
        .tasks
        .iter_mut()
        .find(|task| task.alias == "review")
        .ok_or("missing review")?
        .definition
        .inputs
        .insert("issue".into(), supplied("symptom"));
    let update = save("rename-parameter", Some(&case.comparison), renamed);
    let current = publish(owner, &update).await?;
    let pending = user.method_uses(Some(workflow), None).await?;
    let blocked = pending.items.first().ok_or("pending use lost")?;
    assert_eq!(blocked.selection, case.selection);
    assert!(
        blocked
            .blocked
            .as_deref()
            .is_some_and(|reason| reason.contains("symptom"))
    );
    refused(
        user.method_command(&activate(&queued)).await,
        ErrorCode::InvalidInput,
    );

    case.selection
        .bindings
        .remove("report")
        .ok_or("missing report")?;
    case.selection
        .bindings
        .insert("symptom".into(), text("Delayed refresh"));
    let reviewed = user.preview_method(&case.selection).await?;
    assert!(reviewed.blocked.is_none());
    assert_ne!(reviewed.interface, blocked.interface);
    let repair = queue("rebind", Some(&queued), &case.selection, reviewed);
    let repaired = user.method_command(&repair).await?;
    assert_eq!(repaired.id, queued.id);
    assert_eq!(repaired.generation, 2);
    assert_eq!(user.method_command(&original).await?, queued);
    let mut wrong_key = activate(&repaired);
    wrong_key.request_id = "another-key".into();
    refused(
        user.method_command(&wrong_key).await,
        ErrorCode::InvalidInput,
    );
    refused(
        user.method_command(&activate(&queued)).await,
        ErrorCode::InvalidInput,
    );
    let withdraw = |version| {
        command(
            "withdraw",
            MethodCommandDto::Withdraw {
                use_id: queued.id.clone(),
                expected_version: version,
            },
        )
    };
    refused(user.method_command(&withdraw(1)).await, ErrorCode::Conflict);
    refused(
        owner.method_command(&withdraw(2)).await,
        ErrorCode::NotFound,
    );
    let removed = user.method_command(&withdraw(2)).await?;
    owner.method_command(&delete(&current)).await?;
    owner.method_command(&delete(&case.calibration)).await?;
    assert_eq!(user.method_command(&withdraw(2)).await?, removed);
    assert_eq!(user.method_receipt("rebind").await?, repaired);
    refused(
        user.method_command(&activate(&repaired)).await,
        ErrorCode::NotFound,
    );
    assert!(
        user.method_uses(Some(workflow), None)
            .await?
            .items
            .is_empty()
    );
    assert_eq!(user.workflow(workflow).await?.admitted_tasks, 1);
    fixture.stop(daemon).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automatic_use_waits_for_actual_success_then_runs_without_clients() -> TestResult {
    let fixture = Fixture::new().await?;
    let daemon = fixture.start().await?;
    let user = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let mut case = Comparison::create(&daemon.client, &user).await?;
    case.selection.automatic = true;
    case.selection
        .prerequisites
        .insert(case.prerequisite.clone(), DependencyPredicateDto::Success);
    case.selection
        .bindings
        .insert("fixture".into(), text("fixture-17"));
    let queued = case.queue(&user, "while-away").await?;
    let workflow = &case.selection.workflow_id;
    let pending = user.method_uses(Some(workflow), None).await?;
    assert!(
        pending
            .items
            .first()
            .and_then(|row| row.blocked.as_deref())
            .is_some_and(|reason| reason.contains(&case.prerequisite))
    );
    assert_eq!(user.workflow(workflow).await?.admitted_tasks, 1);
    change(&user, workflow, "provide-ticket", bind("ticket", "17")).await?;
    drop(user);
    drop(daemon.client);
    fixture.unattended_review().await?;
    let fresh = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let activated = fresh.method_receipt(&queued.id).await?;
    assert_eq!(fresh.method_command(&activate(&queued)).await?, activated);
    wait_task(
        &fresh,
        workflow,
        alias(&activated, "review")?,
        TaskStateDto::Completed,
    )
    .await?;
    assert!(
        fresh
            .method_uses(Some(workflow), None)
            .await?
            .items
            .is_empty()
    );
    assert_eq!(fresh.workflow(workflow).await?.admitted_tasks, 5);
    fixture
        .stop(RunningDaemon {
            client: fresh,
            ..daemon
        })
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_measurement_leaves_the_review_waiting_for_its_named_result() -> TestResult {
    let fixture = Fixture::new().await?;
    let daemon = fixture.start().await?;
    let user = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let mut case = Comparison::create(&daemon.client, &user).await?;
    let mut template = case.comparison.template.clone();
    template
        .tasks
        .iter_mut()
        .find(|task| task.alias == "right")
        .ok_or("right sample missing")?
        .definition
        .instructions
        .push_str(". No right sample");
    publish(
        &daemon.client,
        &save("no-sample", Some(&case.comparison), template),
    )
    .await?;
    case.selection
        .bindings
        .insert("fixture".into(), text("fixture-17"));
    let queued = case.queue(&user, "missing-sample").await?;
    let accepted = user.method_command(&activate(&queued)).await?;
    let workflow = &case.selection.workflow_id;
    let right = alias(&accepted, "right")?;
    let failed = wait_task(&user, workflow, right, TaskStateDto::Failed).await?;
    assert!(failed.frozen.is_some_and(|start| start.entered));
    wait_task(
        &user,
        workflow,
        alias(&accepted, "left")?,
        TaskStateDto::Completed,
    )
    .await?;
    let review = wait_task(
        &user,
        workflow,
        alias(&accepted, "review")?,
        TaskStateDto::Queued,
    )
    .await?;
    let reason = review.reason.ok_or("missing wait reason")?;
    assert!(
        reason.contains(right) && reason.contains("Failed"),
        "{reason}"
    );
    assert!(review.frozen.is_none() && review.result.is_none());
    assert_ne!(user.workflow(workflow).await?.state, "completed");
    fixture.stop(daemon).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_workflow_releasing_the_last_executor_permit_unblocks_the_automatic_use()
-> TestResult {
    let fixture = Fixture::with_concurrency(1).await?;
    let daemon = fixture.start().await?;
    let user = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let mut case = Comparison::create(&daemon.client, &user).await?;
    case.selection.automatic = true;
    case.selection
        .bindings
        .insert("report".into(), supplied("incident-text"));
    case.selection
        .bindings
        .insert("fixture".into(), text("fixture-17"));
    let workflow = &case.selection.workflow_id;

    let mut other = create_request("other-workflow", false);
    other.tasks = vec![task(
        &model_definition(&daemon.client, "writing-model").await?,
        "blocker",
        "Confirm the incident",
    )];
    let holder = daemon.client.create_workflow(&other).await?;
    fixture.wait_for_entry().await?;
    // Reviewing and queuing a reference must not compete with the model's
    // only running request. Activation still has to wait for its permit.
    let mut ready = case.selection.clone();
    ready
        .bindings
        .insert("report".into(), text("Delayed refresh"));
    let busy = user.preview_method(&ready).await?;
    assert!(
        busy.blocked
            .as_deref()
            .is_some_and(|reason| reason.contains("busy"))
    );
    let queued = case.queue(&user, "automatic").await?;
    change(
        &user,
        workflow,
        "supply-report",
        bind("incident-text", "Delayed refresh"),
    )
    .await?;

    // Keep the sole permit occupied through the owner's turn following the
    // input commit. Only the unrelated workflow will change on release.
    let waiting = user.method_uses(Some(workflow), None).await?;
    let pending = waiting.items.first().ok_or("already activated")?;
    assert_eq!(pending.id, queued.id);
    let reason = pending
        .blocked
        .as_deref()
        .ok_or("contention was invisible")?;
    assert!(
        reason.contains("permit") || reason.contains("busy"),
        "{reason}"
    );
    fixture.unattended_review().await?;
    let blocker = holder.aliases.get("blocker").ok_or("missing blocker")?;
    wait_task(
        &daemon.client,
        &holder.workflow_id,
        blocker,
        TaskStateDto::Completed,
    )
    .await?;
    let receipt = user.method_receipt(&queued.id).await?;
    wait_task(
        &user,
        workflow,
        alias(&receipt, "review")?,
        TaskStateDto::Completed,
    )
    .await?;
    assert_eq!(user.workflow(workflow).await?.admitted_tasks, 5);
    fixture.stop(daemon).await
}
