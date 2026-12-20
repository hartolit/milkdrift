use super::{backfill, check, check_backfill};
use crate::task::{headers, proofs, rows};
use milkdrift_blueprint::{MAX_LIVE_WORKFLOW_TASKS, MAX_TASK_OUTPUT_BYTES, TaskId, WorkflowId};
use milkdrift_capability::InvocationId;
use milkdrift_persistence::{
    PersistenceError, StorageFailureClass, TimestampMillis, WorkflowActivity, WorkflowSnapshot,
};
use redb::Database;
use serde_json::json;
use std::collections::BTreeMap;

#[test]
fn offline_checks_count_a_closed_entry_only_as_a_pending_release()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let db = Database::create(root.path().join("stage"))?;
    let queued = MAX_LIVE_WORKFLOW_TASKS - 1;
    let mut snapshot = WorkflowSnapshot {
        workflow: WorkflowId::new("brief")?,
        generation: 2,
        title: "Brief".into(),
        description: String::new(),
        owner_actor: "actor".into(),
        updated_at: TimestampMillis::new(2),
        document: json!({}),
        activity: WorkflowActivity {
            task_count: MAX_LIVE_WORKFLOW_TASKS,
            ..Default::default()
        },
        load: None,
        work_index: None,
        input_heads: Default::default(),
        entered_invocations: vec![InvocationId::new("closed")?],
        managed_executions: Vec::new(),
        open_outputs: Default::default(),
        unentered_output_bytes: u64::from(queued) * MAX_TASK_OUTPUT_BYTES,
        task_bytes: 0,
        reserved_bytes: 0,
        reserved_receipts: queued,
    };
    let mut tasks = BTreeMap::new();
    for number in 0..queued {
        let task = TaskId::new(format!("waiting-{number}"))?;
        tasks.insert(task.clone(), json!({"id":task,"state":"queued"}));
    }
    tasks.insert(
        TaskId::new("done")?,
        json!({
            "id":"done", "version":1, "definition":{}, "previous_definitions":[],
            "state":"stopped", "ended_at":2, "result":null,
            "frozen":{
                "accepted_generation":1,"definition":{},"inputs":{},"entered":true,"reports":[],
                "dispatch":{"run":"brief","node":"done","attempt":"attempt",
                    "request":{"invocation":"closed"},"entry_authorization":{}}
            }
        }),
    );
    let write = db.begin_write()?;
    rows::apply(&write, None, &mut snapshot, tasks)?;
    headers::replace(&write, None, &snapshot, 0)?;
    proofs::import(&write, &snapshot, 0)?;
    write.commit()?;

    let write = db.begin_write()?;
    let bytes = backfill(&write, &db.begin_read()?, &snapshot)?;
    write.commit()?;
    let read = db.begin_read()?;
    assert_eq!(check(&read, &snapshot)?, bytes);
    assert_eq!(check_backfill(&read, &snapshot)?, bytes);

    // The historical proof list stays unchanged. Even a partial extra
    // output allowance would leave one dispatch without a release slot.
    snapshot.unentered_output_bytes += 1;
    let write = db.begin_write()?;
    for result in [
        check(&read, &snapshot),
        check_backfill(&read, &snapshot),
        backfill(&write, &read, &snapshot),
    ] {
        assert!(matches!(result, Err(PersistenceError::Storage {
            class: StorageFailureClass::Corruption, message
        }) if message.contains("settlement index")));
    }
    write.abort()?;
    Ok(())
}
