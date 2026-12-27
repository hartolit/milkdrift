//! Runtime and storage share the names and bounds of durable review records.
//! The protection set comes from the same document the decision commits.
//! Replacing it can release a task only after its last reference disappears.
use crate::PersistenceError;
use milkdrift_blueprint::{MAX_TASK_BATCH_ACTIONS, TaskId, WorkflowDecision};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;

mod operations;
pub use operations::{Evidence, Operation, Operations, Reservation, valid_digest};

/// Simultaneous assessment accounts held in a workflow.
pub const MAX_CHECKS: usize = 8;
/// Selected sources of a review grant.
pub const MAX_SOURCES: usize = 8;
/// Observed tasks per assessment, including indirect evidence.
pub const MAX_OBSERVED: usize = 32;
/// Operation comparisons in a historical per-check window.
pub const MAX_OPERATIONS: usize = 32;
/// Entered and pending operations sharing the workflow's comparison budget.
pub const MAX_WORKFLOW_OPERATIONS: usize = 256;
/// Maximum UTF-8 bytes retained for one assessment explanation.
pub const MAX_REASON: usize = 1024;
/// Most recent dispositions visible for each assessment.
pub const HISTORY: usize = 8;
/// Most recent direct decisions visible in a direction.
pub const RECENT_CHANGES: usize = 8;
/// Transitive sources protected by the direction.
pub const MAX_REVIEW_SOURCES: usize = 256;
/// A review that failed before producing a response can close without a receipt.
pub const UNAVAILABLE: &str = "unavailable";

/// Kind of a direct workflow decision recorded in the steering history.
#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Establish a direction and its explicit permissions.
    Enroll,
    /// Bind one review grant.
    Assess,
    /// Disable an existing grant.
    DisableAssessment,
    /// Replace the direction and any permission to carry work forward.
    Redirect,
    /// Replace the protected checks and clear earlier approvals.
    Amend,
    /// Approve one check.
    Attest,
    /// Request a stop.
    Stop,
    /// Request completion.
    Finish,
}

impl From<&WorkflowDecision> for Action {
    fn from(decision: &WorkflowDecision) -> Self {
        match decision {
            WorkflowDecision::Enroll { .. } => Self::Enroll,
            WorkflowDecision::Assess { .. } => Self::Assess,
            WorkflowDecision::DisableAssessment { .. } => Self::DisableAssessment,
            WorkflowDecision::Redirect { .. } => Self::Redirect,
            WorkflowDecision::Amend { .. } => Self::Amend,
            WorkflowDecision::Attest { .. } => Self::Attest,
            WorkflowDecision::Stop { .. } => Self::Stop,
            WorkflowDecision::Finish { .. } => Self::Finish,
        }
    }
}

impl Action {
    /// Name used for the durable event and its public projection.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Enroll => "enroll",
            Self::Assess => "assess",
            Self::DisableAssessment => "disable_assessment",
            Self::Redirect => "redirect",
            Self::Amend => "amend",
            Self::Attest => "attest",
            Self::Stop => "stop",
            Self::Finish => "finish",
        }
    }
}

fn invalid() -> PersistenceError {
    PersistenceError::Corruption("invalid direction or assessment references".into())
}

fn add_list(
    tasks: &mut BTreeSet<TaskId>,
    value: &Value,
    limit: usize,
) -> Result<(), PersistenceError> {
    let ids = value
        .as_array()
        .filter(|ids| ids.len() <= limit)
        .ok_or_else(invalid)?;
    for item in ids {
        tasks.insert(TaskId::deserialize(item).map_err(|_| invalid())?);
    }
    Ok(())
}

/// Tasks that a current steering or assessment decision still needs in detail.
/// Repeated uses of the same evidence count as one protection. An old permission
/// by itself does not reserve the detail.
///
/// # Errors
/// Returns an error for malformed or oversized reference sets.
pub fn pins(document: &Value) -> Result<BTreeSet<TaskId>, PersistenceError> {
    let mut tasks = BTreeSet::new();
    if let Some(steering) = document.get("steering") {
        for (name, limit) in [
            ("protected", MAX_REVIEW_SOURCES),
            ("carried", MAX_TASK_BATCH_ACTIONS),
        ] {
            add_list(&mut tasks, steering.get(name).ok_or_else(invalid)?, limit)?;
        }
        if let Some(task) = steering.get("dissent").filter(|v| !v.is_null()) {
            tasks.insert(TaskId::deserialize(task).map_err(|_| invalid())?);
        }
    }
    if let Some(assessment) = document.get("assessment") {
        let entries = assessment
            .as_object()
            .filter(|map| (1..=MAX_CHECKS).contains(&map.len()))
            .ok_or_else(invalid)?;
        for policy in entries.values() {
            if let Some(source) =
                Option::<TaskId>::deserialize(policy.get("source").ok_or_else(invalid)?)
                    .map_err(|_| invalid())?
            {
                tasks.insert(source);
            }
            add_list(
                &mut tasks,
                policy.get("sources").ok_or_else(invalid)?,
                MAX_SOURCES,
            )?;
            let observed = policy
                .get("observed")
                .and_then(Value::as_object)
                .filter(|map| map.len() <= MAX_OBSERVED)
                .ok_or_else(invalid)?;
            for name in observed.keys() {
                tasks.insert(TaskId::new(name).map_err(|_| invalid())?);
            }
        }
    }
    Ok(tasks)
}

#[test]
fn pins_count_shared_evidence_once_and_refuse_incomplete_lists()
-> Result<(), Box<dyn std::error::Error>> {
    use serde_json::json;
    let mut document = json!({
        "steering":{"carried":["sample"],"protected":["sample"],"dissent":"prior",
            "allowed":["permission"]},
        "assessment":{"check":{"sources":["sample"],"observed":{"prior":{}},"source":"review"}}
    });
    let expected = ["sample", "prior", "review"]
        .into_iter()
        .map(TaskId::new)
        .collect::<Result<BTreeSet<_>, _>>()?;
    assert_eq!(pins(&document)?, expected);
    *document
        .pointer_mut("/steering/protected")
        .ok_or("protection")? = json!([]);
    assert_eq!(pins(&document)?, expected);
    for (field, invalid) in [
        ("/steering/carried", Value::Null),
        ("/assessment/check/source", json!("bad source")),
        ("/assessment/check/observed", json!([])),
        (
            "/assessment/check/sources",
            json!(vec!["sample"; MAX_SOURCES + 1]),
        ),
    ] {
        let mut bad = document.clone();
        *bad.pointer_mut(field).ok_or("field")? = invalid;
        assert!(pins(&bad).is_err(), "{field}");
    }
    Ok(())
}
