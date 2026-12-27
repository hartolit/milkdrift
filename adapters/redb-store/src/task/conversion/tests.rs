use super::{WorkflowAccount, WorkflowLimits, adopt_account, check_initial_account};
use crate::{RedbStore, error};
use milkdrift_blueprint::WorkflowId;
use milkdrift_persistence::{PersistenceError, WorkflowLoad, WorkflowReader};
use serde_json::{Value, json};

// The stopped fixtures with output commitments have one entered producer.
pub(in crate::task) const ENTERED: WorkflowLoad = WorkflowLoad {
    rows: 2,
    edges: 0,
    checks: 1,
    reservations: 1,
    bytes: 4 * 1024 * 1024,
};

pub(in crate::task) fn check_adopted_history(
    store: &RedbStore,
    workflow: &WorkflowId,
    generation: u64,
) -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(
        crate::task::collection::period_ms(&store.database().begin_read()?)?,
        None
    );
    let page = store.workflow_expired_tasks(workflow, generation, None, 1)?;
    assert!(page.items.is_empty() && page.next.is_none());
    Ok(())
}

pub(in crate::task) fn projected(
    snapshot: &milkdrift_persistence::WorkflowSnapshot,
    work_index: Option<Value>,
) -> milkdrift_persistence::WorkflowIndexUpgrade {
    milkdrift_persistence::WorkflowIndexUpgrade {
        operations: None,
        hold_planners: Default::default(),
        closed_lineages: Default::default(),
        load: if snapshot.open_outputs.is_empty() {
            WorkflowLoad::default()
        } else {
            ENTERED
        },
        previous: snapshot.work_index.as_ref().and(work_index.clone()),
        work_index,
        reserved_bytes: snapshot.reserved_bytes,
        reserved_receipts: snapshot.reserved_receipts,
    }
}

// Keep the fixture ceilings distinct from the ordinary creation defaults.
pub(in crate::task) fn limits() -> WorkflowLimits {
    WorkflowLimits {
        tasks: 311,
        model_batches: 7,
        active_execution_ms: 123_456,
        ..WorkflowLimits::default()
    }
}

pub(in crate::task) fn prior_document() -> Value {
    json!({"schema_version":6, "limits":limits(), "spending_currency":null})
}

pub(in crate::task) fn current_document() -> Result<Value, PersistenceError> {
    let limits = limits();
    let account = WorkflowAccount::initial(&limits)
        .map_err(|_| error::corruption("invalid conversion fixture limits"))?;
    Ok(json!({"schema_version":7, "limits":limits, "spending_currency":null, "account":account}))
}

#[test]
fn adoption_requires_the_previous_version_and_original_valid_limits() -> Result<(), PersistenceError>
{
    let mut excessive = limits();
    excessive.tasks = 4097;
    for mut document in [
        json!({"schema_version":5, "limits":limits()}),
        json!({"schema_version":7, "limits":limits()}),
        json!({"limits":limits()}),
        json!({"schema_version":6}),
        json!({"schema_version":6, "limits":{}}),
        json!({"schema_version":6, "limits":[311,4,7,3,3,123_456,16]}),
        json!({"schema_version":6, "limits":excessive}),
        json!({"schema_version":6, "limits":limits(), "account":null}),
        json!({"schema_version":6, "limits":limits(), "steering":null}),
        json!({"schema_version":6, "limits":limits(), "recent_acceptances":[]}),
        json!({"schema_version":6, "limits":limits(), "assessment":null}),
        current_document()?,
    ] {
        let before = document.clone();
        assert!(adopt_account(&mut document, 6).is_err());
        assert_eq!(document, before);
    }
    let mut document = prior_document();
    adopt_account(&mut document, 6)?;
    assert_eq!(document, current_document()?);
    assert_eq!(
        document.get("account"),
        Some(&json!({"revision":1,"tasks":311,"model_batches":7,"active_execution_ms":123_456}))
    );
    check_initial_account(&document)?;
    assert!(adopt_account(&mut document, 6).is_err());
    Ok(())
}
