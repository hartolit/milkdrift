//! A terminal result can survive the worker that owes its resource release.
//! Reopen the store between attempts so only durable evidence guides recovery.
use super::{TestResult, context, lifecycle_faults::Fixture, task_reads::capacity};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_capability::InvocationId;
use milkdrift_persistence::{AttemptId, WorkflowReader, WorkflowSettlement, WorkflowStore};
use milkdrift_redb_store::FaultPoint;
use milkdrift_runtime::{ExecutionDispatch, RuntimeError, TaskState};
use std::{collections::BTreeMap, path::Path};

fn claim(dispatch: &ExecutionDispatch) -> TestResult<WorkflowSettlement> {
    Ok(WorkflowSettlement {
        workflow: WorkflowId::new(dispatch.run().as_str())?,
        task: TaskId::new(dispatch.node().as_str())?,
        attempt: dispatch.attempt().clone(),
        invocation: dispatch.request().invocation().clone(),
    })
}

fn start(fixture: &Fixture) -> TestResult<ExecutionDispatch> {
    fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or_else(|| "missing start".into())
}

fn pending(fixture: &Fixture, id: &WorkflowId) -> TestResult<Vec<WorkflowSettlement>> {
    let header = fixture.store.workflow_header(id)?.ok_or("missing header")?;
    Ok(fixture
        .store
        .workflow_settlements(id, header.generation, None, 200)?)
}

// Keep both the initial worker and its synchronous failure recovery from
// acknowledging the release. The terminal task commit itself must survive.
fn leave_pending(fixture: &Fixture, count: u16) -> TestResult<Vec<ExecutionDispatch>> {
    let starts = fixture.runtime.tick(count)?;
    assert_eq!(starts.len(), usize::from(count));
    fixture.interrupt_ack(FaultPoint::BeforeSettlementAckCommit)?;
    let mut exact = BTreeMap::new();
    for dispatch in starts {
        let task = claim(&dispatch)?;
        assert!(matches!(
            fixture.runtime.execute(dispatch),
            Err(RuntimeError::Persistence(_))
        ));
        let record = fixture.record(&task.workflow)?;
        let terminal = record.tasks.get(&task.task).ok_or("lost task")?;
        assert_eq!(terminal.state, TaskState::Completed);
        let frozen = terminal.frozen.as_ref().ok_or("lost frozen dispatch")?;
        assert!(frozen.entered);
        assert_eq!(claim(&frozen.dispatch)?, task);
        let releases = fixture.take_releases()?;
        assert!(!releases.is_empty());
        assert!(releases.iter().all(|release| release == &frozen.dispatch));
        exact.insert(task.task, frozen.dispatch.clone());
    }
    Ok(exact.into_values().collect())
}

fn uncertain(fixture: &Fixture) -> TestResult<WorkflowSettlement> {
    let dispatch = start(fixture)?;
    let task = claim(&dispatch)?;
    fixture.arm_after_preparation(FaultPoint::AfterCommandCommit, false)?;
    assert!(fixture.runtime.execute(dispatch).is_err());
    let record = fixture.record(&task.workflow)?;
    let row = record.tasks.get(&task.task).ok_or("lost task")?;
    assert_eq!(row.state, TaskState::Uncertain);
    assert!(row.frozen.as_ref().is_some_and(|start| start.entered));
    assert!(fixture.take_releases()?.is_empty());
    assert!(pending(fixture, &task.workflow)?.is_empty());
    Ok(task)
}

#[test]
fn retry_releases_checks_a_bounded_page_and_leaves_no_work_once_acknowledged() -> TestResult {
    let root = tempfile::tempdir()?;
    let (id, releases) = {
        let fixture = Fixture::open(root.path())?;
        let id = fixture.create(4)?;
        let releases = leave_pending(&fixture, 2)?;
        assert!(fixture.runtime.has_failed_executions()?);
        (id, releases)
    };
    let fixture = Fixture::open(root.path())?;
    assert!(!fixture.runtime.has_failed_executions()?);
    assert!(!fixture.runtime.has_released_resources());
    for invalid in [0, 201] {
        assert!(fixture.runtime.retry_releases(invalid).is_err());
    }
    for (index, expected) in releases.into_iter().enumerate() {
        fixture.runtime.retry_releases(1)?;
        assert_eq!(fixture.take_releases()?, [expected]);
        assert!(fixture.runtime.has_released_resources());
        assert_eq!(pending(&fixture, &id)?.len(), 1 - index);
    }
    fixture.runtime.retry_releases(1)?;
    assert!(fixture.take_releases()?.is_empty());
    assert_eq!(fixture.read_faults.take_reads()?.len(), 2);
    Ok(())
}

#[test]
fn recovery_visits_only_open_attempts_and_unacknowledged_terminal_dispatches() -> TestResult {
    let root = tempfile::tempdir()?;
    let (id, unresolved, exact) = {
        let fixture = Fixture::open(root.path())?;
        let id = fixture.create(24)?;
        fixture.runtime.execute(start(&fixture)?)?;
        assert_eq!(fixture.take_releases()?.len(), 1);
        let unresolved = uncertain(&fixture)?;
        let exact = leave_pending(&fixture, 2)?;
        (id, unresolved, exact)
    };
    let fixture = Fixture::open(root.path())?;
    let expected = exact.iter().map(claim).collect::<TestResult<Vec<_>>>()?;
    assert_eq!(pending(&fixture, &id)?, expected);
    let [first, second] = expected.as_slice() else {
        return Err("expected two pending releases".into());
    };
    // A short page must advance to its last task. Only an empty page proves completion.
    fixture.read_faults.next_settlements(vec![first.clone()])?;
    let snapshot = fixture.store.workflow(&id)?.ok_or("missing snapshot")?;
    // Both releases still need their settled invocation proof. Only the
    // unresolved start still has an entry and output credit in metadata.
    assert_eq!(
        snapshot.entered_invocations,
        std::slice::from_ref(&unresolved.invocation)
    );
    assert_eq!(
        snapshot.open_outputs,
        BTreeMap::from([(
            unresolved.invocation.clone(),
            milkdrift_blueprint::MAX_TASK_OUTPUT_BYTES,
        )])
    );
    fixture.runtime.recover()?;
    assert_eq!(fixture.take_releases()?, exact);
    assert!(pending(&fixture, &id)?.is_empty());
    let reads = fixture.read_faults.take_reads()?;
    assert_eq!(reads.get(&first.task), Some(&1));
    assert_eq!(reads.get(&second.task), Some(&1));
    assert_eq!(reads.get(&unresolved.task), Some(&1));
    assert_eq!(reads.len(), 3, "unexpected startup reads {reads:?}");
    assert_eq!(fixture.store.workflow(&id)?.as_ref(), Some(&snapshot));
    drop(fixture);

    let fixture = Fixture::open(root.path())?;
    fixture.runtime.recover()?;
    assert_eq!(
        fixture.read_faults.take_reads()?,
        BTreeMap::from([(unresolved.task, 1)])
    );
    assert!(fixture.take_releases()?.is_empty());
    assert_eq!(fixture.store.workflow(&id)?.as_ref(), Some(&snapshot));
    Ok(())
}

#[test]
fn restarting_a_proven_unentered_dispatch_requeues_only_its_frozen_task() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let id = fixture.create(24)?;
    fixture.runtime.execute(start(&fixture)?)?;
    let dispatch = start(&fixture)?;
    let task = TaskId::new(dispatch.node().as_str())?;
    drop(fixture);

    let fixture = Fixture::open(root.path())?;
    fixture.runtime.recover()?;
    // Load the open start, then guard that same attempt for deferral.
    assert_eq!(
        fixture.read_faults.take_reads()?,
        BTreeMap::from([(task.clone(), 2)])
    );
    assert!(fixture.take_releases()?.is_empty());
    assert!(pending(&fixture, &id)?.is_empty());
    let record = fixture.record(&id)?;
    let row = record.tasks.get(&task).ok_or("lost deferred task")?;
    assert_eq!(row.state, TaskState::Queued);
    let frozen = row.frozen.as_ref().ok_or("lost frozen start")?;
    assert_eq!(frozen.dispatch, dispatch);
    assert!(!frozen.entered);
    let snapshot = fixture.store.workflow(&id)?.ok_or("missing snapshot")?;
    assert!(snapshot.entered_invocations.is_empty());
    assert!(snapshot.open_outputs.is_empty());
    assert_eq!(
        snapshot.unentered_output_bytes,
        23 * milkdrift_blueprint::MAX_TASK_OUTPUT_BYTES
    );
    Ok(())
}

fn interrupted_ack(root: &Path, point: FaultPoint) -> TestResult {
    let fixture = Fixture::open(root)?;
    let id = fixture.create(12)?;
    let dispatch = leave_pending(&fixture, 1)?
        .pop()
        .ok_or("missing terminal dispatch")?;
    let settlement = claim(&dispatch)?;
    let snapshot = fixture.store.workflow(&id)?.ok_or("missing snapshot")?;
    let actor = context()?;
    let receipt = fixture
        .store
        .workflow_receipt(actor.actor().as_str(), "create")?
        .ok_or("missing creation receipt")?;
    drop(fixture);

    let fixture = Fixture::open(root)?;
    fixture.interrupt_ack(point)?;
    assert!(matches!(
        fixture.runtime.recover(),
        Err(RuntimeError::Persistence(_))
    ));
    assert_eq!(fixture.take_releases()?, std::slice::from_ref(&dispatch));
    assert_eq!(fixture.store.workflow(&id)?.as_ref(), Some(&snapshot));
    drop(fixture);

    let fixture = Fixture::open(root)?;
    let unconfirmed = point == FaultPoint::BeforeSettlementAckCommit;
    let expected = unconfirmed.then_some(settlement.clone());
    assert_eq!(pending(&fixture, &id)?, expected.as_slice());
    let before = capacity(&fixture.runtime, &id)?;
    assert_eq!(before.pending_releases, u32::from(unconfirmed));
    assert_eq!(before.active.reservations, 11);
    assert_eq!(
        fixture.store.workflow_storage_usage()?.active.reservations,
        11 + u64::from(unconfirmed)
    );
    fixture.runtime.recover()?;
    let releases = unconfirmed.then_some(dispatch);
    assert_eq!(fixture.take_releases()?, releases.as_slice());
    assert!(pending(&fixture, &id)?.is_empty());
    let after = capacity(&fixture.runtime, &id)?;
    assert_eq!(after.pending_releases, 0);
    assert_eq!(after.active, before.active);
    let usage = fixture.store.workflow_storage_usage()?;
    fixture.store.acknowledge_workflow_settlement(&settlement)?;
    fixture.store.acknowledge_workflow_settlement(&settlement)?;
    assert_eq!(fixture.store.workflow_storage_usage()?, usage);
    assert_eq!(fixture.store.workflow(&id)?.as_ref(), Some(&snapshot));
    assert_eq!(
        fixture
            .store
            .workflow_receipt(actor.actor().as_str(), "create")?,
        Some(receipt)
    );
    fixture.read_faults.take_reads()?;
    fixture.runtime.recover()?;
    assert!(fixture.read_faults.take_reads()?.is_empty());
    assert!(fixture.take_releases()?.is_empty());
    Ok(())
}

#[test]
fn lost_acknowledgement_repeats_only_the_exact_unconfirmed_release() -> TestResult {
    for point in [
        FaultPoint::BeforeSettlementAckCommit,
        FaultPoint::AfterSettlementAckCommit,
    ] {
        let root = tempfile::tempdir()?;
        interrupted_ack(root.path(), point)?;
    }
    Ok(())
}

#[test]
fn malformed_release_claims_cannot_reach_the_executor_or_consume_the_real_claim() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let id = fixture.create(8)?;
    let unresolved = uncertain(&fixture)?;
    let dispatch = leave_pending(&fixture, 1)?
        .pop()
        .ok_or("missing terminal dispatch")?;
    let exact = claim(&dispatch)?;
    drop(fixture);

    // Drop the injected write failure before testing storage's own refusal.
    let fixture = Fixture::open(root.path())?;
    let changed = WorkflowSettlement {
        attempt: AttemptId::new("other")?,
        ..exact.clone()
    };
    assert!(
        fixture
            .store
            .acknowledge_workflow_settlement(&changed)
            .is_err()
    );
    drop(fixture);

    for wrong in [
        vec![changed],
        vec![WorkflowSettlement {
            invocation: InvocationId::new("other")?,
            ..exact.clone()
        }],
        vec![WorkflowSettlement {
            workflow: WorkflowId::new("foreign")?,
            ..exact.clone()
        }],
        vec![WorkflowSettlement {
            task: TaskId::new("missing")?,
            ..exact.clone()
        }],
        vec![unresolved],
        vec![exact.clone(), exact.clone()],
    ] {
        let fixture = Fixture::open(root.path())?;
        fixture.read_faults.next_settlements(wrong)?;
        assert!(matches!(
            fixture.runtime.recover(),
            Err(RuntimeError::InvalidHistory(_))
        ));
        assert!(fixture.take_releases()?.is_empty());
        assert_eq!(pending(&fixture, &id)?, std::slice::from_ref(&exact));
    }
    let fixture = Fixture::open(root.path())?;
    fixture.runtime.recover()?;
    assert_eq!(fixture.take_releases()?, [dispatch]);
    assert!(pending(&fixture, &id)?.is_empty());
    Ok(())
}
