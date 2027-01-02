//! Ordinary task definitions reject ambiguous references before durable admission.
use milkdrift_blueprint::{
    TaskDefinition, TaskId, TaskInputBinding, TaskInputValue, WorkflowLimits,
    validate_task_additions, validate_task_edits, validate_task_set,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
type TestResult = Result<(), Box<dyn std::error::Error>>;

fn task() -> Result<TaskDefinition, Box<dyn std::error::Error>> {
    let capability = milkdrift_capability::CapabilityRequirement::new(
        milkdrift_capability::OperationId::new("process.execute")?,
    );
    Ok(serde_json::from_value(
        json!({"title":"Inspect input", "instructions":"Read and summarize the explicit input", "capability":capability}),
    )?)
}

#[test]
fn earlier_action_requests_keep_their_exact_wire_form() -> TestResult {
    let legacy = r#"{"automatic_repair":true}"#;
    let checked = r#"{"automatic_repair":true,"require_project_check":true}"#;
    for (wire, required) in [(legacy, false), (checked, true)] {
        let mut definition = task()?;
        definition.actions = Some(serde_json::from_str(wire)?);
        assert_eq!(definition.requires_final_project_check(), required);
        assert_eq!(serde_json::to_string(&definition.actions)?, wire);
    }
    Ok(())
}

#[test]
fn renewal_preserves_a_reduction_and_refuses_excess_without_partial_increases() -> TestResult {
    use milkdrift_blueprint::{WorkflowAccount, WorkflowRenewal};
    let mut limits = WorkflowLimits::default();
    let account = WorkflowAccount::initial(&limits)?;
    limits.tasks = 8;
    let request = WorkflowRenewal {
        grant: None,
        expected_account: 1,
        tasks: 4096,
        model_batches: 4096,
        active_execution_ms: 604_800_000,
        reason: "Finish the paired comparison".into(),
        currency: None,
    };
    let approved = account.renew(&mut limits, &request)?;
    assert_eq!(
        (limits.tasks, approved.tasks, approved.revision),
        (4104, 4352, 2)
    );
    assert_eq!(
        (approved.active_execution_ms, approved.model_batches),
        (608_400_000, 4128)
    );
    assert!(account.check(&limits).is_err());
    approved.check(&limits)?;
    let policy = limits.clone();
    for (revision, tasks, batches, time, reason) in [
        (1, 1, 1, 1, "stale"),
        (2, 0, 0, 0, "empty"),
        (2, 1, 1, 1, " "),
        (2, 4097, 0, 0, "tasks"),
        (2, 0, 4097, 0, "rounds"),
        (2, 0, 0, u64::MAX, "elapsed"),
    ] {
        let invalid = WorkflowRenewal {
            grant: None,
            expected_account: revision,
            tasks,
            model_batches: batches,
            active_execution_ms: time,
            reason: reason.into(),
            currency: None,
        };
        assert!(approved.renew(&mut limits, &invalid).is_err());
        assert_eq!(limits, policy);
    }
    let full = WorkflowAccount {
        tasks: 9_007_199_254_740_991,
        revision: 1 << 42,
        ..approved
    };
    let more = WorkflowRenewal {
        expected_account: full.revision,
        ..request
    };
    full.check(&policy)?;
    assert!(full.renew(&mut limits, &more).is_err());
    assert_eq!(limits, policy);
    Ok(())
}

#[test]
fn widening_counters_does_not_increase_the_initial_allowance() -> TestResult {
    let mut limits = WorkflowLimits {
        tasks: 4096,
        model_batches: 4096,
        ..WorkflowLimits::default()
    };
    limits.validate()?;
    for count in [4097, u64::from(u32::MAX) + 1, u64::MAX] {
        limits.tasks = count;
        assert!(limits.validate().is_err());
        limits.tasks = 4096;
        limits.model_batches = count;
        assert!(limits.validate().is_err());
        limits.model_batches = 4096;
    }
    Ok(())
}

#[test]
fn an_unchanged_terminal_still_owns_its_outputs_and_correction_origin() -> TestResult {
    let source = TaskId::new("source")?;
    let consumer = TaskId::new("consumer")?;
    let mut previous = task()?;
    previous.dependencies.insert(TaskId::new("earlier")?);
    previous.corrective_of = Some(TaskId::new("older-origin")?);
    let mut future = task()?;
    future.dependencies.insert(source.clone());
    let mut selected = BTreeMap::from([(source.clone(), previous), (consumer.clone(), future)]);
    let limits = WorkflowLimits::default();
    let boundary = BTreeSet::from([source.clone()]);
    assert!(validate_task_set(&selected, &limits, |_, _| None).is_err());
    validate_task_edits(&selected, &limits, &boundary, |_, _| None)?;
    let unknown = BTreeSet::from([TaskId::new("absent")?]);
    assert!(validate_task_edits(&selected, &limits, &unknown, |_, _| None).is_err());
    selected
        .get_mut(&consumer)
        .ok_or("missing consumer")?
        .inputs
        .insert(
            "data".into(),
            TaskInputBinding::TaskOutput {
                task: source.clone(),
                output: "unknown".into(),
                optional: false,
            },
        );
    assert!(validate_task_edits(&selected, &limits, &boundary, |_, _| None).is_err());
    selected
        .get_mut(&consumer)
        .ok_or("missing consumer")?
        .inputs
        .clear();
    selected
        .get_mut(&source)
        .ok_or("missing source")?
        .corrective_of = Some(consumer);
    assert!(validate_task_edits(&selected, &limits, &boundary, |_, _| None).is_err());
    Ok(())
}

#[test]
fn defaults_and_missing_supplied_values_are_definition_facts_not_runtime_shortcuts() -> TestResult {
    let mut task = task()?;
    assert!(task.required);
    assert!(task.outputs.is_empty());
    task.inputs.insert(
        "brief".into(),
        TaskInputBinding::Supplied {
            name: "brief".into(),
            optional: false,
        },
    );
    task.validate()?;
    let limits = WorkflowLimits::default();
    assert_eq!(
        (
            limits.tasks,
            limits.concurrent_tasks,
            limits.model_batches,
            limits.tool_calls_per_task
        ),
        (256, 4, 32, 16)
    );
    Ok(())
}

#[test]
fn dependency_and_correction_cycles_are_refused_without_hiding_missing_inputs() -> TestResult {
    let a = TaskId::new("a")?;
    let b = TaskId::new("b")?;
    let mut consumer = task()?;
    consumer.inputs.insert(
        "source".into(),
        TaskInputBinding::TaskOutput {
            task: a.clone(),
            output: "report".into(),
            optional: false,
        },
    );
    assert!(consumer.validate().is_err());
    consumer.dependencies.insert(a.clone());
    let mut definitions = BTreeMap::from([(a.clone(), task()?), (b.clone(), consumer)]);
    assert!(
        validate_task_set(&definitions, &WorkflowLimits::default(), |_, _| None).is_err(),
        "even an acyclic binding must name a declared output"
    );
    definitions
        .get_mut(&a)
        .ok_or("task absent")?
        .outputs
        .insert(
            "report".into(),
            milkdrift_blueprint::TaskOutputDeclaration {
                required: true,
                media_type: Some("text/plain".into()),
                max_bytes: 4096,
            },
        );
    validate_task_set(&definitions, &WorkflowLimits::default(), |_, _| None)?;
    definitions
        .get_mut(&a)
        .ok_or("task absent")?
        .dependencies
        .insert(b.clone());
    assert!(validate_task_set(&definitions, &WorkflowLimits::default(), |_, _| None).is_err());
    definitions.get_mut(&a).ok_or("task absent")?.dependencies = BTreeSet::new();
    definitions.get_mut(&a).ok_or("task absent")?.corrective_of = Some(b.clone());
    assert!(
        validate_task_set(&definitions, &WorkflowLimits::default(), |_, _| None).is_err(),
        "correction waiting and explicit dependency form one causal cycle"
    );
    definitions.get_mut(&b).ok_or("task absent")?.corrective_of = Some(a);
    assert!(validate_task_set(&definitions, &WorkflowLimits::default(), |_, _| None).is_err());
    Ok(())
}

#[test]
fn rendered_bytes_count_quoted_content_for_each_input_kind() -> TestResult {
    let text = "é\n\"\u{1}\\";
    let escaped = r#""é\n\"\u0001\\""#;
    let artifact = milkdrift_capability::ArtifactReference::new(
        "retained-report",
        "0".repeat(64),
        Some("text/plain".into()),
        Some(50_000),
    )?;
    for (value, encoded) in [
        (TaskInputValue::Text { text: text.into() }, escaped),
        (
            TaskInputValue::text_file("brief.txt".into(), text.into())?,
            escaped,
        ),
        (
            TaskInputValue::Text {
                text: String::new(),
            },
            r#""""#,
        ),
        (TaskInputValue::Json { value: json!(null) }, r#""null""#),
        (
            TaskInputValue::Json {
                value: json!({"q": "\n"}),
            },
            r#""{\"q\":\"\\n\"}""#,
        ),
        (
            TaskInputValue::Artifact {
                reference: artifact,
            },
            r#""[immutable named artifact supplied with this request]""#,
        ),
        (
            TaskInputValue::Absent,
            r#""[explicitly absent optional input]""#,
        ),
    ] {
        assert_eq!(value.rendered_bytes()?, encoded.len(), "{value:?}");
    }
    Ok(())
}

#[test]
fn repeated_supplied_slots_charge_each_escaped_value_at_the_combined_limit() -> TestResult {
    let mut task = task()?;
    task.instructions = "go".into();
    for slot in ["a", "b"] {
        task.inputs.insert(
            slot.into(),
            TaskInputBinding::Supplied {
                name: "brief".into(),
                optional: false,
            },
        );
    }
    let supplied = |text| BTreeMap::from([("brief".into(), TaskInputValue::Text { text })]);
    // Four instruction bytes and two 16-byte slot labels leave 12,270 bytes
    // per quoted value. Each newline takes two bytes after escaping.
    task.validate_supplied_inputs(&supplied("x".repeat(12_268)))?;
    task.validate_supplied_inputs(&supplied("\n".repeat(6_134)))?;
    assert!(
        task.validate_supplied_inputs(&supplied("\n".repeat(6_135)))
            .is_err()
    );
    task.instructions.push('!');
    assert!(
        task.validate_supplied_inputs(&supplied("\n".repeat(6_134)))
            .is_err()
    );
    task.validate_supplied_inputs(&BTreeMap::new())?;
    Ok(())
}

#[test]
fn captured_bytes_have_verified_identity_and_output_contracts_have_finite_bounds() -> TestResult {
    let captured = TaskInputValue::text_file(
        "Cargo.toml".into(),
        "[package]\nname = 'actual-input'".into(),
    )?;
    let mut wire = serde_json::to_value(&captured)?;
    *wire.get_mut("text").ok_or("captured text absent")? = json!("changed bytes");
    let damaged = serde_json::from_value::<TaskInputValue>(wire)?;
    assert!(damaged.validate().is_err());
    assert!(damaged.rendered_bytes().is_err());
    assert!(TaskInputValue::text_file("../Cargo.toml".into(), "x".into()).is_err());
    let mut value = serde_json::to_value(task()?)?;
    *value
        .get_mut("outputs")
        .ok_or("output declarations absent")? = json!({"report":{"max_bytes":2097153}});
    assert!(
        serde_json::from_value::<TaskDefinition>(value)?
            .validate()
            .is_err()
    );
    Ok(())
}

fn report_consumer(producer: &TaskId) -> Result<TaskDefinition, Box<dyn std::error::Error>> {
    let mut definition = task()?;
    definition.dependencies.insert(producer.clone());
    definition.inputs.insert(
        "result".into(),
        TaskInputBinding::TaskOutput {
            task: producer.clone(),
            output: "report".into(),
            optional: false,
        },
    );
    Ok(definition)
}

#[test]
fn additions_require_only_the_direct_producer_from_the_accepted_graph() -> TestResult {
    let producer = TaskId::new("producer")?;
    let mut earlier = task()?;
    earlier.dependencies.insert(TaskId::new("ancestor")?);
    earlier.outputs.insert(
        "report".into(),
        milkdrift_blueprint::TaskOutputDeclaration {
            required: true,
            media_type: None,
            max_bytes: 4096,
        },
    );
    let consumer = TaskId::new("consumer")?;
    let mut correction = task()?;
    correction.corrective_of = Some(consumer.clone());
    let mut additions = BTreeMap::from([
        (consumer, report_consumer(&producer)?),
        (TaskId::new("correction")?, correction),
    ]);
    let limits = WorkflowLimits::default();
    let existing = |id: &TaskId| (id == &producer).then_some(&earlier);
    validate_task_additions(&additions, &limits, existing, |_, _| None)?;
    assert!(validate_task_set(&additions, &limits, |_, _| None).is_err());
    let mut collision = earlier.clone();
    collision.dependencies.clear();
    additions.insert(producer.clone(), collision);
    validate_task_set(&additions, &limits, |_, _| None)?;
    assert!(validate_task_additions(&additions, &limits, existing, |_, _| None).is_err());
    Ok(())
}

#[test]
fn additions_keep_correction_origins_local_and_check_cycles_with_prior_dependencies() -> TestResult
{
    let producer = TaskId::new("producer")?;
    let earlier = task()?;
    let existing = |id: &TaskId| (id == &producer).then_some(&earlier);
    let limits = WorkflowLimits::default();
    let a = TaskId::new("a")?;
    let b = TaskId::new("b")?;
    let mut first = task()?;
    first.dependencies.insert(producer.clone());
    first.dependencies.insert(b.clone());
    let mut additions = BTreeMap::from([(a.clone(), first), (b.clone(), task()?)]);
    validate_task_additions(&additions, &limits, existing, |_, _| None)?;
    assert!(validate_task_additions(&additions, &limits, |_| None, |_, _| None).is_err());
    for origin in [&producer, &a, &b] {
        additions.get_mut(&b).ok_or("task absent")?.corrective_of = Some(origin.clone());
        assert!(validate_task_additions(&additions, &limits, existing, |_, _| None).is_err());
    }
    let second = additions.get_mut(&b).ok_or("task absent")?;
    second.corrective_of = None;
    second.dependencies.insert(a);
    assert!(validate_task_additions(&additions, &limits, existing, |_, _| None).is_err());
    Ok(())
}

#[test]
fn retained_named_outputs_require_complete_bounded_evidence_and_keep_cycles_invalid() -> TestResult
{
    let producer = TaskId::new("producer")?;
    let consumer = TaskId::new("consumer")?;
    let additions = BTreeMap::from([(consumer.clone(), report_consumer(&producer)?)]);
    let mut definitions = additions.clone();
    definitions.insert(producer.clone(), task()?);
    let limits = WorkflowLimits::default();
    for (media, size, accepted) in [
        (Some("text/plain"), Some(2_097_152), true),
        (Some("text/plain"), Some(2_097_153), false),
        (Some("text/plain"), None, false),
        (None, Some(8), false),
    ] {
        let reference = milkdrift_capability::ArtifactReference::new(
            "retained-report",
            "0".repeat(64),
            media.map(str::to_owned),
            size,
        )?;
        let publication = |id: &TaskId, output: &str| {
            (id == &producer && output == "report").then_some(&reference)
        };
        let existing = |id: &TaskId| definitions.get(id).filter(|_| id == &producer);
        assert_eq!(
            validate_task_set(&definitions, &limits, publication).is_ok(),
            accepted
        );
        assert_eq!(
            validate_task_additions(&additions, &limits, existing, publication).is_ok(),
            accepted
        );
        let unrelated = |id: &TaskId, output: &str| {
            (id == &producer && output == "different-name").then_some(&reference)
        };
        assert!(validate_task_set(&definitions, &limits, unrelated).is_err());
        assert!(validate_task_additions(&additions, &limits, existing, unrelated).is_err());
        assert!(validate_task_additions(&additions, &limits, |_| None, publication).is_err());
        assert!(validate_task_additions(&definitions, &limits, |_| None, publication).is_err());
    }
    definitions
        .get_mut(&producer)
        .ok_or("producer absent")?
        .dependencies
        .insert(consumer);
    let reference = milkdrift_capability::ArtifactReference::new(
        "retained-report",
        "0".repeat(64),
        Some("text/plain".into()),
        Some(8),
    )?;
    assert!(validate_task_set(&definitions, &limits, |_, _| Some(&reference)).is_err());
    Ok(())
}
