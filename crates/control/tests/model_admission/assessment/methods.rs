//! A chosen method spends one review and creates ordinary, traceable tasks.
use super::{
    Arc, AuthorityOperation, Denied, Fixture, MODEL, Review, SystemBoundaryClock,
    TaskControlService, TaskId, TestResult, actor, json, reopen, task,
};
use milkdrift_persistence::{
    WorkflowReader,
    method::{MethodMutation, MethodOperation, MethodRecord, MethodStore, MethodUse},
};

fn save(f: &Fixture, name: &str, generation: u64) -> TestResult {
    let (tasks, calls, generations) = if name == "parent" {
        (
            json!([]),
            json!([{"alias":"run","method_id":"child","bindings":{"case":"case"}}]),
            json!({}),
        )
    } else {
        let mut definition = task("Measure", "Inspect this trace.")?;
        definition.inputs.insert(
            "case".into(),
            serde_json::from_value(json!({"kind":"supplied","name":"case"}))?,
        );
        (
            json!([{"alias":"measure","definition":definition}]),
            json!([]),
            json!({"measure":3}),
        )
    };
    let owner = actor()?.actor().clone();
    let method: MethodRecord = serde_json::from_value(
        json!({"id":name,"owner":owner,"generation":generation,"generations":generations,
      "template":{"name":name,"tasks":tasks,"calls":calls,"parameters":{"case":"text"},"instructions":{},"apply_instructions":{},"exports":{}}}),
    )?;
    let request = MethodOperation {
        actor: owner,
        key: format!("save-{name}-{generation}"),
        canonical_request: serde_json::to_vec(&json!(method))?,
        id: name.into(),
        generation,
        workflow: None,
        workflow_generation: None,
    };
    f.store.mutate_method(
        f.store.method_catalog()?.revision,
        request,
        MethodMutation::Save(method),
    )?;
    Ok(())
}

fn enqueue(f: &Fixture, review: &Review, id: &str, offered: bool) -> TestResult {
    let owner = actor()?;
    let catalog = f.store.method_catalog()?;
    let selection = MethodUse {
        id: id.into(),
        version: 1,
        workflow: review.id.clone(),
        actor: owner.actor().clone(),
        grant_digest: owner.authority().grant_digest().as_str().into(),
        purpose: format!("Measure {id}"),
        automatic: false,
        reviewer: offered.then(|| MODEL.into()),
        method_id: "parent".into(),
        prerequisites: Default::default(),
        direction: 0,
        bindings: serde_json::from_value(
            json!({"case":{"kind":"inline","value":{"kind":"text","text":id}}}),
        )?,
        interface: String::new(),
        envelope: String::new(),
    };
    let preview = f.control.preview_method(&owner, &catalog, selection)?;
    let queued = preview.activation.selection;
    let request = MethodOperation {
        actor: owner.actor().clone(),
        key: format!("queue-{id}"),
        canonical_request: serde_json::to_vec(&json!(queued))?,
        id: id.into(),
        generation: 1,
        workflow: Some(review.id.clone()),
        workflow_generation: Some(preview.batch.expected_generation),
    };
    f.store
        .mutate_method(catalog.revision, request, MethodMutation::Queue(queued))?;
    Ok(())
}

fn choose(f: &Fixture, review: &Review, choice: u8) -> TestResult<TaskId> {
    respond_choice(f, review, review.launch(f)?, choice)
}

fn respond_choice(
    f: &Fixture,
    review: &Review,
    dispatch: super::ExecutionDispatch,
    choice: u8,
) -> TestResult<TaskId> {
    let id = TaskId::new(dispatch.node().as_str())?;
    let mut proposal = review.proposal(f, &dispatch, "investigate", vec![])?;
    *proposal
        .pointer_mut("/batch/changes")
        .ok_or("missing batch")? = json!([{"kind":"activate_method","choice":choice}]);
    f.respond(dispatch, "Use the saved measurement", Some(proposal))?;
    Ok(id)
}

#[test]
fn offers_require_the_exact_reviewer_manual_mode_and_ready_inputs() -> TestResult {
    let dir = tempfile::tempdir()?;
    let f = Fixture::open(dir.path())?;
    let review = Review::prepare(&f, 3, 3)?;
    save(&f, "child", 1)?;
    save(&f, "parent", 1)?;
    for index in 0..8 {
        enqueue(&f, &review, &format!("use:{index}"), true)?;
    }
    let catalog = f.store.method_catalog()?;
    let queued = catalog.queued.get("use:0").ok_or("missing offer")?;
    let owner = actor()?;
    let preview = |entry| f.control.preview_method(&owner, &catalog, entry);
    preview(queued.clone())?;
    let mut invalid = queued.clone();
    invalid.automatic = true;
    assert!(preview(invalid).is_err());
    let mut invalid = queued.clone();
    invalid.reviewer = Some("unrelated".into());
    assert!(preview(invalid).is_err());
    let mut invalid = queued.clone();
    invalid.bindings = serde_json::from_value(
        json!({"case":{"kind":"supplied","name":"future","optional":false}}),
    )?;
    assert!(preview(invalid).is_err());
    assert!(enqueue(&f, &review, "use:ninth", true).is_err());
    enqueue(&f, &review, "use:manual", false)?;
    Ok(())
}

#[test]
fn revoking_method_use_hides_the_menu_or_refuses_a_later_choice() -> TestResult {
    for before_launch in [true, false] {
        let dir = tempfile::tempdir()?;
        let f = Fixture::open(dir.path())?;
        let review = Review::prepare(&f, 3, 3)?;
        save(&f, "child", 1)?;
        save(&f, "parent", 1)?;
        enqueue(&f, &review, "use:a", true)?;
        let denied = TaskControlService::new(
            f.runtime.clone(),
            Arc::new(Denied {
                operation: AuthorityOperation::UseMethod,
                artifact: None,
            }),
            Arc::new(SystemBoundaryClock),
            f.store.clone(),
        )
        .with_methods(f.store.clone());
        if !before_launch {
            choose(&f, &review, 1)?;
        }
        denied.process_model_admissions(f.store.as_ref())?;
        if before_launch {
            let dispatch = f
                .runtime
                .tick(1)?
                .pop()
                .ok_or("missing ordinary assessment")?;
            let row = review.row(&f)?;
            let task = row
                .tasks
                .get(&TaskId::new(dispatch.node().as_str())?)
                .ok_or("missing reviewer")?;
            assert!(!task.definition.inputs.contains_key("method_choices"));
        } else {
            let policy = review.policy(&f)?;
            let refusal = policy.decisions.front().ok_or("missing refusal")?;
            assert_eq!(refusal.disposition, "refused");
        }
        assert_eq!(review.row(&f)?.admitted_model_batches, 0);
        assert!(f.store.method_catalog()?.queued.contains_key("use:a"));
    }
    Ok(())
}

#[test]
fn the_reviewer_can_reuse_a_nested_method_from_two_offers_across_restart() -> TestResult {
    let dir = tempfile::tempdir()?;
    let f = Fixture::open(dir.path())?;
    let review = Review::prepare(&f, 3, 3)?;
    save(&f, "child", 1)?;
    save(&f, "parent", 1)?;
    enqueue(&f, &review, "use:a", false)?;
    enqueue(&f, &review, "use:b", true)?;
    enqueue(&f, &review, "use:c", true)?;
    let dispatch = review.launch(&f)?;
    let schema = super::scope::schema_for(&dispatch)?;
    let changes = schema
        .pointer("/oneOf/1/properties/batch/properties/changes")
        .ok_or("missing method choice")?;
    assert_eq!(changes.get("minItems"), Some(&json!(1)));
    assert_eq!(changes.get("maxItems"), Some(&json!(1)));
    assert_eq!(
        changes.pointer("/items/properties/choice/enum"),
        Some(&json!([1, 2]))
    );
    let first = respond_choice(&f, &review, dispatch, 2)?;
    f.process()?;
    let policy = review.policy(&f)?;
    let decision = policy.decisions.front().ok_or("missing first method")?;
    assert_eq!(decision.disposition, "investigate", "{decision:?}");
    let member = decision.tasks.first().ok_or("missing member")?;
    let origin = f
        .store
        .method_origin(&review.id, member)?
        .ok_or("missing method origin")?;
    assert_eq!(origin.selection.id, "use:c");
    assert_eq!(origin.sources.len(), 2);
    assert_eq!(
        origin.aliases.get(&TaskId::new("run:measure")?),
        Some(member)
    );
    let owner = actor()?;
    let receipt = f
        .store
        .workflow_receipt(owner.actor().as_str(), "use:c")?
        .ok_or("missing receipt")?;
    assert_eq!(
        receipt.acceptance.result.get("review_source"),
        Some(&json!(first))
    );
    drop(f);
    let f = reopen(dir.path())?;
    f.process()?;
    assert_eq!(
        f.store.workflow_receipt(owner.actor().as_str(), "use:c")?,
        Some(receipt)
    );
    let dispatch = f.runtime.tick(1)?.pop().ok_or("missing measurement")?;
    assert_eq!(dispatch.node().as_str(), member.as_str());
    f.respond(dispatch, "First trace complete", None)?;
    choose(&f, &review, 1)?;
    f.process()?;
    let after = review.row(&f)?;
    assert_eq!(after.admitted_model_batches, 2);
    let queue = f.store.method_catalog()?.queued;
    assert_eq!(queue.len(), 1);
    assert!(queue.contains_key("use:a"));
    assert_eq!(review.policy(&f)?.rounds, 2);
    Ok(())
}

#[test]
fn a_stale_or_unoffered_choice_cannot_consume_a_method_or_add_work() -> TestResult {
    for stale in [false, true] {
        let dir = tempfile::tempdir()?;
        let f = Fixture::open(dir.path())?;
        let review = Review::prepare(&f, 2, 2)?;
        save(&f, "child", 1)?;
        save(&f, "parent", 1)?;
        enqueue(&f, &review, "use:a", stale)?;
        choose(&f, &review, 1)?;
        if stale {
            save(&f, "child", 2)?;
        }
        f.process()?;
        let policy = review.policy(&f)?;
        let refusal = policy.decisions.front().ok_or("missing refusal")?;
        assert_eq!(refusal.disposition, "refused", "{refusal:?}");
        assert!(refusal.tasks.is_empty());
        assert_eq!(review.row(&f)?.admitted_model_batches, 0);
        assert!(f.store.method_catalog()?.queued.contains_key("use:a"));
    }
    Ok(())
}
