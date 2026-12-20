//! The storage boundary keeps these dispatch coordinates with the immutable start.
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_capability::{InvocationId, ResolvedCapabilitySnapshot};
use serde_json::{Value, json};

pub(crate) fn row(
    workflow: &WorkflowId,
    task: &TaskId,
    invocation: &InvocationId,
    accepted_generation: u64,
    entered: bool,
    selection: Option<&ResolvedCapabilitySnapshot>,
) -> Value {
    let mut dispatch = json!({
        "run":workflow, "node":task, "attempt":format!("attempt-{task}"),
        "request":{"invocation":invocation}, "entry_authorization":{}
    });
    if let (Some(selection), Some(fields)) = (selection, dispatch.as_object_mut()) {
        fields.insert("resolution".into(), json!(selection));
    }
    json!({
        "id":task, "version":1, "definition":{}, "previous_definitions":[],
        "state":"running", "ended_at":null, "result":null,
        "frozen":{
            "accepted_generation":accepted_generation, "definition":{}, "inputs":{},
            "entered":entered, "reports":[], "dispatch":dispatch
        }
    })
}

pub(crate) fn stop(row: &mut Value) -> Result<(), Box<dyn std::error::Error>> {
    *row.get_mut("state").ok_or("missing state")? = json!("stopped");
    *row.get_mut("ended_at").ok_or("missing end time")? = json!(10);
    Ok(())
}
