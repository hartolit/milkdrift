//! Saved instructions expand to ordinary task dependencies in a bounded snapshot.
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    error::Error,
};

use milkdrift_blueprint::{
    DependencyPredicate, MAX_TASK_TEXT_BYTES, NewTask, TaskDefinition, TaskId, TaskInputBinding,
    TaskInputValue, TaskTool,
    method::{
        MethodCall, MethodExpansion, MethodExport, MethodTemplate, ParameterKind, expand,
        validate_template,
    },
};
use milkdrift_capability::{CapabilityId, CapabilityRequirement, OperationId};
use serde_json::json;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;
type Library = BTreeMap<String, MethodTemplate>;
type Bindings = BTreeMap<String, TaskInputBinding>;

fn template(name: &str) -> MethodTemplate {
    MethodTemplate {
        name: name.into(),
        parameters: BTreeMap::new(),
        instructions: BTreeMap::new(),
        tasks: Vec::new(),
        apply_instructions: BTreeMap::new(),
        calls: Vec::new(),
        exports: BTreeMap::new(),
    }
}

fn task(alias: &str) -> TestResult<NewTask> {
    let capability = CapabilityRequirement::new(OperationId::new("process.execute")?)
        .exact(CapabilityId::new("measure")?);
    Ok(NewTask {
        alias: TaskId::new(alias)?,
        definition: serde_json::from_value(json!({
            "title": alias, "instructions": "Compare the samples.", "capability": capability,
            "outputs": {"trace": {"max_bytes":2048,"media_type":"text/plain"}}
        }))?,
    })
}

fn call(alias: &str, id: &str) -> TestResult<MethodCall> {
    Ok(MethodCall {
        alias: TaskId::new(alias)?,
        method_id: id.into(),
        bindings: BTreeMap::new(),
    })
}

fn export(alias: &str, output: &str) -> TestResult<MethodExport> {
    Ok(MethodExport {
        task: TaskId::new(alias)?,
        output: output.into(),
    })
}

fn supplied(name: &str) -> TaskInputBinding {
    TaskInputBinding::Supplied {
        name: name.into(),
        optional: false,
    }
}

fn text(text: &str) -> TaskInputBinding {
    TaskInputBinding::Inline {
        value: TaskInputValue::Text { text: text.into() },
    }
}

fn connect(task: &mut NewTask, input: &str, producer: &str, output: &str) -> TestResult {
    let source = TaskId::new(producer)?;
    task.definition.dependencies.insert(source.clone());
    task.definition
        .dependency_predicates
        .insert(source.clone(), DependencyPredicate::Success);
    task.definition.inputs.insert(
        input.into(),
        TaskInputBinding::TaskOutput {
            task: source,
            output: output.into(),
            optional: false,
        },
    );
    Ok(())
}

fn comparison() -> TestResult<(Library, Bindings)> {
    let mut calibration = template("Calibrate clocks");
    calibration
        .parameters
        .insert("client".into(), ParameterKind::LateText);
    calibration
        .instructions
        .insert("clock".into(), "Report clock error.".into());
    let mut read = task("read")?;
    read.definition
        .inputs
        .insert("site".into(), supplied("client"));
    calibration
        .apply_instructions
        .insert(read.alias.clone(), vec!["clock".into()]);
    calibration.tasks.push(read);
    calibration
        .exports
        .insert("offset".into(), export("read", "trace")?);

    let mut compare = template("Compare delivery");
    compare
        .parameters
        .insert("report".into(), ParameterKind::Text);
    compare
        .parameters
        .insert("fixture".into(), ParameterKind::LateText);
    let mut clock = call("clock", "calibrate")?;
    clock.bindings.insert("client".into(), "fixture".into());
    compare.calls.push(clock);
    let mut review = task("review")?;
    review
        .definition
        .inputs
        .insert("issue".into(), supplied("report"));
    for alias in ["left", "right"] {
        let mut sample = task(alias)?;
        connect(&mut sample, "correction", "clock", "offset")?;
        compare.tasks.push(sample);
        connect(&mut review, alias, alias, "trace")?;
    }
    compare.tasks.push(review);
    compare
        .exports
        .insert("analysis".into(), export("review", "trace")?);
    compare
        .exports
        .insert("skew".into(), export("clock", "offset")?);
    let library = BTreeMap::from([
        ("compare".into(), compare),
        ("calibrate".into(), calibration),
    ]);
    let bindings = BTreeMap::from([
        ("report".into(), text("Delayed updates")),
        ("fixture".into(), supplied("later")),
    ]);
    Ok((library, bindings))
}

fn definition<'a>(expansion: &'a MethodExpansion, alias: &str) -> TestResult<&'a TaskDefinition> {
    Ok(&expansion
        .tasks
        .iter()
        .find(|task| task.alias.as_str() == alias)
        .ok_or("missing expanded task")?
        .definition)
}

#[test]
fn compare_delivery_expands_named_outputs_and_leaves_child_input_open() -> TestResult {
    let (library, bindings) = comparison()?;
    validate_template("compare", |id| library.get(id))?;
    let result = expand("compare", |id| library.get(id), &bindings)?;
    assert_eq!(result.sources, library);
    assert_eq!(result.tasks.len(), 4);
    let clock = definition(&result, "clock:read")?;
    assert_eq!(
        clock.instructions,
        "Compare the samples.\n\nReport clock error."
    );
    assert_eq!(clock.inputs.get("site"), Some(&supplied("later")));
    let review = definition(&result, "review")?;
    assert_eq!(review.inputs.get("issue"), Some(&text("Delayed updates")));
    for alias in ["left", "right"] {
        let sample = definition(&result, alias)?;
        let producer = TaskId::new("clock:read")?;
        assert_eq!(sample.dependencies, BTreeSet::from([producer.clone()]));
        assert_eq!(
            sample.dependency_predicates.get(&producer),
            Some(&DependencyPredicate::Success)
        );
        assert_eq!(
            sample.inputs.get("correction"),
            Some(&TaskInputBinding::TaskOutput {
                task: producer,
                output: "trace".into(),
                optional: false,
            })
        );
        assert_eq!(
            review.inputs.get(alias),
            Some(&TaskInputBinding::TaskOutput {
                task: TaskId::new(alias)?,
                output: "trace".into(),
                optional: false,
            })
        );
    }
    assert_eq!(
        result.exports.get("analysis"),
        Some(&export("review", "trace")?)
    );
    assert_eq!(
        result.exports.get("skew"),
        Some(&export("clock:read", "trace")?)
    );
    Ok(())
}

#[test]
fn each_called_export_waits_on_its_real_producer_even_when_several_share_a_call() -> TestResult {
    let (mut library, bindings) = comparison()?;
    let mut wrapper = template("Investigate");
    let compare = library.get("compare").ok_or("missing comparison")?;
    wrapper.parameters = compare.parameters.clone();
    let mut nested = call("pair", "compare")?;
    nested.bindings = wrapper
        .parameters
        .keys()
        .map(|name| (name.clone(), name.clone()))
        .collect();
    wrapper.calls.push(nested);
    let mut aggregate = task("combine")?;
    connect(&mut aggregate, "sample", "pair", "analysis")?;
    connect(&mut aggregate, "clock", "pair", "skew")?;
    aggregate
        .definition
        .dependency_predicates
        .insert(TaskId::new("pair")?, DependencyPredicate::Settled);
    wrapper.tasks.push(aggregate);
    library.insert("investigate".into(), wrapper);
    let expanded = expand("investigate", |id| library.get(id), &bindings)?;
    let aggregate = definition(&expanded, "combine")?;
    assert_eq!(
        aggregate.dependency_predicates,
        BTreeMap::from([
            (TaskId::new("pair:review")?, DependencyPredicate::Settled),
            (
                TaskId::new("pair:clock:read")?,
                DependencyPredicate::Settled
            ),
        ])
    );
    assert_eq!(
        definition(&expanded, "pair:review")?.dependencies,
        BTreeSet::from([TaskId::new("pair:left")?, TaskId::new("pair:right")?])
    );
    assert_eq!(
        aggregate.inputs.get("clock"),
        Some(&TaskInputBinding::TaskOutput {
            task: TaskId::new("pair:clock:read")?,
            output: "trace".into(),
            optional: false,
        })
    );
    Ok(())
}

#[test]
fn interface_distinguishes_changed_promises_from_edits_to_instructions() -> TestResult {
    let (mut library, bindings) = comparison()?;
    let resolve = |library: &Library| expand("compare", |id| library.get(id), &bindings);
    let original = resolve(&library)?;
    library
        .get_mut("calibrate")
        .ok_or("missing clock")?
        .instructions
        .insert("clock".into(), "Record drift over ten minutes.".into());
    let revised = resolve(&library)?;
    assert_eq!(original.interface, revised.interface);
    assert_ne!(original.sources, revised.sources);
    assert_ne!(
        definition(&original, "clock:read")?,
        definition(&revised, "clock:read")?
    );

    // The parent need not re-export a changed nested contract to observe it.
    library
        .get_mut("compare")
        .ok_or("missing comparison")?
        .exports
        .remove("skew");
    let before = resolve(&library)?;
    library
        .get_mut("calibrate")
        .ok_or("missing calibration")?
        .tasks
        .first_mut()
        .ok_or("missing read")?
        .definition
        .outputs
        .get_mut("trace")
        .ok_or("missing trace")?
        .max_bytes = 1024;
    let after = resolve(&library)?;
    assert_ne!(before.interface, after.interface);
    library
        .get_mut("compare")
        .ok_or("missing comparison")?
        .parameters
        .insert("report".into(), ParameterKind::LateText);
    assert_ne!(after.interface, resolve(&library)?.interface);
    Ok(())
}

#[test]
fn incomplete_or_incompatible_bindings_identify_the_parameter() -> TestResult {
    let (mut library, mut bindings) = comparison()?;
    let resolve = |bindings: &Bindings| expand("compare", |id| library.get(id), bindings);
    bindings.remove("report");
    assert!(resolve(&bindings).is_err_and(|e| e.0.contains("report")));
    for invalid in [
        TaskInputBinding::Inline {
            value: TaskInputValue::Json {
                value: json!("text"),
            },
        },
        TaskInputBinding::Supplied {
            name: "issue".into(),
            optional: true,
        },
        TaskInputBinding::SettledOutcome {
            task: TaskId::new("hidden")?,
        },
    ] {
        bindings.insert("report".into(), invalid);
        assert!(resolve(&bindings).is_err_and(|e| e.0.contains("report")));
    }
    bindings.insert("report".into(), text(""));
    resolve(&bindings)?;
    bindings.insert("unexpected".into(), text("unused"));
    assert!(resolve(&bindings).is_err_and(|e| e.0.contains("unexpected")));
    bindings.remove("unexpected");
    library
        .get_mut("calibrate")
        .ok_or("missing calibration")?
        .parameters
        .insert("client".into(), ParameterKind::Text);
    assert!(
        validate_template("compare", |id| library.get(id)).is_err_and(|e| e.0.contains("client"))
    );
    assert!(
        expand("compare", |id| library.get(id), &bindings).is_err_and(|e| e.0.contains("client"))
    );
    Ok(())
}

#[test]
fn cycles_are_refused_at_save_and_use_while_repeated_siblings_get_distinct_aliases() -> TestResult {
    let mut child = template("Measure");
    child.tasks.push(task("read")?);
    let mut root = template("Run paired measurements");
    root.calls = vec![call("first", "child")?, call("second", "child")?];
    let mut library = BTreeMap::from([("root".to_owned(), root), ("child".to_owned(), child)]);
    let reads = Cell::new(0);
    let expanded = expand(
        "root",
        |id| {
            reads.set(reads.get() + 1);
            library.get(id)
        },
        &Bindings::new(),
    )?;
    assert_eq!(reads.get(), 2);
    assert_eq!(expanded.tasks.len(), 2);
    definition(&expanded, "first:read")?;
    definition(&expanded, "second:read")?;
    library
        .get_mut("child")
        .ok_or("missing child")?
        .calls
        .push(call("back", "root")?);
    assert!(validate_template("root", |id| library.get(id)).is_err_and(|e| e.0.contains("cycle")));
    assert!(
        expand("root", |id| library.get(id), &Bindings::new())
            .is_err_and(|e| e.0.contains("cycle"))
    );
    let mut cyclic = template("Circular tasks");
    let mut first = task("first")?;
    let mut second = task("second")?;
    connect(&mut first, "value", "second", "trace")?;
    connect(&mut second, "value", "first", "trace")?;
    cyclic.tasks = vec![first, second];
    assert!(validate_template("cyclic", |_| Some(&cyclic)).is_err_and(|e| e.0.contains("cycle")));
    Ok(())
}

#[test]
fn depth_and_task_limits_stop_before_following_the_next_call() -> TestResult {
    let mut leaf = template("Leaf");
    leaf.tasks.push(task("measure")?);
    let mut library = BTreeMap::from([("leaf".to_owned(), leaf)]);
    let mut child = "leaf".to_owned();
    for depth in 2..=9 {
        let mut parent = template("Parent");
        parent.calls.push(call("inner", &child)?);
        child = format!("level{depth}");
        library.insert(child.clone(), parent);
    }
    validate_template("level8", |id| library.get(id))?;
    let refused = validate_template("level9", |id| {
        assert_ne!(id, "leaf", "depth must be checked before the lookup");
        library.get(id)
    });
    assert!(refused.is_err_and(|e| e.0.contains("depth")));
    let mut batch = template("Full");
    for index in 1..=32 {
        batch.calls.push(call(&format!("sample{index}"), "leaf")?);
    }
    library.insert("batch".into(), batch);
    let expanded = expand("batch", |id| library.get(id), &Bindings::new())?;
    assert_eq!(expanded.tasks.len(), 32);
    let batch = library.get_mut("batch").ok_or("missing batch")?;
    batch.calls.push(call("extra", "leaf")?);
    batch.calls.push(call("unreached", "unknown")?);
    assert!(
        validate_template("batch", |id| library.get(id)).is_err_and(|e| e.0.contains("32 tasks"))
    );
    Ok(())
}

#[test]
fn empty_references_still_charge_each_visit_and_each_source_copy() -> TestResult {
    let mut empty = template("Empty");
    let mut root = template("Root");
    root.tasks.push(task("read")?);
    for index in 1..=255 {
        root.calls.push(call(&format!("attempt{index}"), "empty")?);
    }
    validate_template("root", |id| Some(if id == "root" { &root } else { &empty }))?;
    root.calls.push(call("overflow", "extra")?);
    let refused = validate_template("root", |id| {
        assert_ne!(id, "extra");
        Some(if id == "root" { &root } else { &empty })
    });
    assert!(refused.is_err_and(|e| e.0.contains("256 references")));
    root.calls.pop();
    empty.instructions.insert("rule".into(), "x".repeat(8192));
    assert!(
        validate_template("root", |id| Some(if id == "root" { &root } else { &empty }))
            .is_err_and(|e| e.0.contains("1 MiB"))
    );
    assert!(
        validate_template("empty", |_| Some(&empty))
            .is_err_and(|e| e.0.contains("at least one task"))
    );
    Ok(())
}

#[test]
fn combined_content_counts_escaped_text_and_repeated_parameters_before_acceptance() -> TestResult {
    let mut root = template("Reuse a report");
    root.parameters.insert("report".into(), ParameterKind::Text);
    for index in 0..32 {
        let mut item = task(&format!("read{index}"))?;
        item.definition
            .inputs
            .insert("input".into(), supplied("report"));
        root.tasks.push(item);
        root.instructions
            .insert(format!("tip{index}"), "t".repeat(MAX_TASK_TEXT_BYTES));
    }
    validate_template("root", |_| Some(&root))?;
    let small = BTreeMap::from([("report".into(), text("small"))]);
    expand("root", |_| Some(&root), &small)?;
    let large = BTreeMap::from([("report".into(), text(&"x".repeat(MAX_TASK_TEXT_BYTES)))]);
    assert!(expand("root", |_| Some(&root), &large).is_err_and(|e| e.0.contains("1 MiB")));
    for instruction in root.instructions.values_mut() {
        *instruction = "\n".repeat(MAX_TASK_TEXT_BYTES);
    }
    assert!(validate_template("root", |_| Some(&root)).is_err_and(|e| e.0.contains("1 MiB")));
    Ok(())
}

#[test]
fn invalid_fragments_aliases_and_export_shortcuts_cannot_bypass_the_child_contract() -> TestResult {
    let (library, _) = comparison()?;
    let compare = library.get("compare").ok_or("missing comparison")?;
    let rejected = |root: &MethodTemplate| {
        validate_template("compare", |id| {
            if id == "compare" {
                Some(root)
            } else {
                library.get(id)
            }
        })
        .is_err()
    };
    let mut root = compare.clone();
    root.apply_instructions
        .insert(TaskId::new("left")?, vec!["unknown".into()]);
    assert!(rejected(&root));
    root.instructions
        .insert("unknown".into(), "x".repeat(MAX_TASK_TEXT_BYTES));
    assert!(rejected(&root));
    root = compare.clone();
    root.tasks.push(task("clock")?);
    assert!(rejected(&root));
    root = compare.clone();
    root.tasks.push(task("clock:read")?);
    assert!(rejected(&root));
    for (alias, output) in [
        ("clock", "trace"),
        ("clock:read", "trace"),
        ("review", "missing"),
    ] {
        root = compare.clone();
        root.exports.insert("bypass".into(), export(alias, output)?);
        assert!(rejected(&root));
    }
    root = compare.clone();
    let sample = root.tasks.first_mut().ok_or("missing sample")?;
    sample.definition.inputs.clear();
    assert!(rejected(&root), "a call has no independent success state");
    root = compare.clone();
    for index in 0..65 {
        root.exports
            .insert(format!("alias{index}"), export("review", "trace")?);
    }
    assert!(rejected(&root));
    Ok(())
}

#[test]
fn a_saved_task_cannot_import_workflow_authority_or_choose_an_unpinned_executor() -> TestResult {
    let mut root = template("Choice");
    let unpinned = CapabilityRequirement::new(OperationId::new("process.execute")?);
    let mut task = task("read")?;
    let mut invalid = task.clone();
    invalid.definition.capability = unpinned.clone();
    root.tasks = vec![invalid];
    assert!(validate_template("root", |_| Some(&root)).is_err());
    task.definition.tools.push(TaskTool::Process {
        capability: unpinned,
    });
    root.tasks = vec![task.clone()];
    assert!(validate_template("root", |_| Some(&root)).is_err());
    task.definition.tools.clear();
    task.definition.corrective_of = Some(TaskId::new("previous")?);
    root.tasks = vec![task.clone()];
    assert!(validate_template("root", |_| Some(&root)).is_err());
    task.definition.corrective_of = None;
    task.definition
        .inputs
        .insert("external".into(), supplied("unbound"));
    root.tasks = vec![task];
    assert!(validate_template("root", |_| Some(&root)).is_err_and(|e| e.0.contains("unbound")));
    Ok(())
}

#[test]
fn generated_children_still_obey_the_ordinary_rendered_input_limit() -> TestResult {
    let mut root = template("Repeated text");
    let mut task = task("read")?;
    root.parameters.insert("value".into(), ParameterKind::Text);
    task.definition
        .inputs
        .insert("first".into(), supplied("value"));
    task.definition
        .inputs
        .insert("second".into(), supplied("value"));
    root.tasks.push(task);
    let bindings = BTreeMap::from([("value".into(), text(&"a".repeat(13_000)))]);
    assert!(expand("root", |_| Some(&root), &bindings).is_err_and(|e| e.0.contains("24 KiB")));
    Ok(())
}

#[test]
fn the_last_byte_fits_when_inline_text_replaces_a_parameter_placeholder() -> TestResult {
    let mut root = template("At the limit");
    let mut read = task("read")?;
    root.parameters.insert("report".into(), ParameterKind::Text);
    read.definition
        .inputs
        .insert("input".into(), supplied("report"));
    root.tasks.push(read);
    let bindings = BTreeMap::from([("report".into(), text("observed"))]);
    let expanded = expand("root", |_| Some(&root), &bindings)?;
    let generated = expanded.tasks.first().ok_or("missing generated task")?;
    for index in 1..=63 {
        root.instructions
            .insert(format!("tip{index}"), "x".repeat(MAX_TASK_TEXT_BYTES));
    }
    root.instructions.insert("padding".into(), String::new());
    let used = serde_json::to_vec(&root)?.len()
        + serde_json::to_vec(&bindings)?.len()
        + serde_json::to_vec(generated)?.len();
    let remaining = 1_048_576_usize
        .checked_sub(used)
        .ok_or("no room for padding")?;
    assert!((1..MAX_TASK_TEXT_BYTES).contains(&remaining));
    root.instructions
        .insert("padding".into(), "x".repeat(remaining));
    expand("root", |_| Some(&root), &bindings)?;
    root.instructions
        .get_mut("padding")
        .ok_or("missing padding")?
        .push('x');
    assert!(expand("root", |_| Some(&root), &bindings).is_err_and(|e| e.0.contains("1 MiB")));
    Ok(())
}

#[test]
fn the_saved_reader_requires_explicit_content_and_refuses_unknown_fields() -> TestResult {
    let (library, _) = comparison()?;
    let original = library.get("compare").ok_or("missing comparison")?;
    let mut encoded = serde_json::to_value(original)?;
    assert_eq!(
        &serde_json::from_value::<MethodTemplate>(encoded.clone())?,
        original
    );
    encoded
        .as_object_mut()
        .ok_or("template is not an object")?
        .insert("permissions".into(), json!({}));
    assert!(serde_json::from_value::<MethodTemplate>(encoded).is_err());
    let mut incomplete = serde_json::to_value(original)?;
    incomplete
        .as_object_mut()
        .ok_or("template is not an object")?
        .remove("calls");
    assert!(serde_json::from_value::<MethodTemplate>(incomplete).is_err());
    Ok(())
}
