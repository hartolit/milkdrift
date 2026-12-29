use super::PublicFailure;
use milkdrift_authority::AuthorityDecisionSnapshot;
use milkdrift_control::ControlError;
use milkdrift_control_protocol::{ArtifactMetadataRead, CapabilityOperationRead, ErrorCode};
use milkdrift_persistence::PersistenceError;

pub(super) fn public_operation_contract(
    operation: &milkdrift_capability::OperationId,
    contract: &milkdrift_capability::OperationContract,
) -> CapabilityOperationRead {
    CapabilityOperationRead {
        operation: operation.as_str().to_owned(),
        side_effect: snake_debug(&contract.side_effect()),
        idempotency: snake_debug(&contract.idempotency()),
        cancellation: snake_debug(&contract.cancellation()),
        streaming: contract.streaming().iter().map(snake_debug).collect(),
    }
}

pub(super) fn public_artifact_metadata(
    value: &milkdrift_workspace::ArtifactMetadata,
) -> ArtifactMetadataRead {
    ArtifactMetadataRead {
        artifact_id: value.reference().artifact().as_str().to_owned(),
        digest: value.reference().digest().to_hex(),
        size: value.reference().size_bytes(),
        content_type: value.reference().media_type().as_str().to_owned(),
        disposition_name: None,
        sensitivity: snake_debug(&value.sensitivity()),
    }
}

pub(super) fn clock_unavailable() -> PublicFailure {
    PublicFailure::new(ErrorCode::Unavailable, "daemon clock unavailable", true)
}

pub(super) fn snake_debug(value: &impl std::fmt::Debug) -> String {
    let source = format!("{value:?}");
    let mut result = String::with_capacity(source.len() + 4);
    for (index, character) in source.chars().enumerate() {
        if character.is_ascii_uppercase() && index != 0 {
            result.push('_');
        }
        result.extend(character.to_lowercase());
    }
    result
}

pub(super) fn bounded(value: &str) -> String {
    milkdrift_contracts::truncate_utf8(value, 4_096).to_owned()
}

pub(super) fn invalid(message: &str) -> PublicFailure {
    PublicFailure::new(ErrorCode::InvalidInput, bounded(message), false)
}

pub(super) fn conflict(message: &str) -> PublicFailure {
    PublicFailure::new(ErrorCode::Conflict, message, false)
}

pub(super) fn unauthorized() -> PublicFailure {
    PublicFailure::new(
        ErrorCode::Unauthorized,
        "authority denied the operation",
        false,
    )
}

pub(super) fn unauthorized_decision(decision: &AuthorityDecisionSnapshot) -> PublicFailure {
    let mut failure = unauthorized();
    failure
        .details
        .insert("decision_digest".to_owned(), decision.digest().to_owned());
    failure.details.insert(
        "reason_codes".to_owned(),
        decision
            .reason_codes()
            .iter()
            .map(snake_debug)
            .collect::<Vec<_>>()
            .join(","),
    );
    failure
}

pub(super) fn not_found() -> PublicFailure {
    PublicFailure::new(
        ErrorCode::NotFound,
        "requested resource was not found",
        false,
    )
}

pub(super) fn internal() -> PublicFailure {
    PublicFailure::new(
        ErrorCode::Internal,
        "internal control operation failed",
        false,
    )
}

pub(super) fn public_control(error: ControlError) -> PublicFailure {
    match error {
        ControlError::AuthorizationDenied {
            reasons,
            decision_digest,
        } => {
            let mut failure = unauthorized();
            if let Some(digest) = decision_digest {
                failure.details.insert("decision_digest".to_owned(), digest);
            }
            failure.details.insert(
                "reason_codes".to_owned(),
                reasons
                    .iter()
                    .map(snake_debug)
                    .collect::<Vec<_>>()
                    .join(","),
            );
            failure
        }
        ControlError::Persistence(error) => public_persistence(error),
        ControlError::Runtime(milkdrift_runtime::RuntimeError::Persistence(error)) => {
            public_persistence(error)
        }
        ControlError::Runtime(
            milkdrift_runtime::RuntimeError::AuthorizationDenied { .. }
            | milkdrift_runtime::RuntimeError::Executor(
                milkdrift_runtime::ExecutorError::AuthorityDenied { .. },
            ),
        ) => unauthorized(),
        ControlError::Runtime(
            error @ milkdrift_runtime::RuntimeError::AssessmentLimit { rounds },
        ) => {
            let mut failure = conflict(&error.to_string());
            failure
                .details
                .insert("assessment_rounds_spent".into(), rounds.to_string());
            failure
        }
        ControlError::Runtime(error @ milkdrift_runtime::RuntimeError::InvalidTransition(_)) => {
            conflict(&bounded(&error.to_string()))
        }
        _ => invalid(&bounded(&error.to_string())),
    }
}

pub(super) fn public_persistence(error: PersistenceError) -> PublicFailure {
    match error {
        // A different workflow can release space without changing the
        // caller's generation. This refusal leaves no accepted command.
        PersistenceError::Bounds { location, .. } if location.starts_with("workflow.active.") => {
            let mut failure =
                PublicFailure::new(ErrorCode::Overload, bounded(&error.to_string()), true);
            failure.details.insert("limit".into(), location.into());
            failure
        }
        PersistenceError::Bounds { location, .. } => {
            // A workflow editor may lack permission to read installation totals.
            let message = match location {
                "workflow.storage.history_bytes" => {
                    "Workflow history would exceed the storage limit. Reduce the change or ask a storage manager to increase history space."
                }
                "workflow.storage.receipt_bytes" => {
                    "The request would exceed the receipt byte limit. Ask a storage manager to increase receipt space."
                }
                "workflow.storage.receipt_entries" => {
                    "There are too few receipt slots for this change. Ask a storage manager to increase the receipt count."
                }
                "workflow.storage.successor" => {
                    "This increase would leave no room for the next approval. Cover the new receipt and reserve another receipt slot and 8192 bytes."
                }
                "method.receipt_entries" => {
                    "No method receipt slots are free. You can still withdraw a queued use or recover an accepted request with its original ID."
                }
                "method.history_bytes" => {
                    "Method history is full. Try a smaller change or withdraw an unwanted use. Its withdrawal space is reserved."
                }
                _ => return invalid(&error.to_string()),
            };
            let mut failure = PublicFailure::new(ErrorCode::Overload, message, false);
            failure.details.insert("limit".into(), location.into());
            failure
        }
        PersistenceError::NativePathContention => {
            PublicFailure::new(ErrorCode::Unavailable, "Project is in use", true)
        }
        PersistenceError::StorageGenerationConflict { expected, actual } => {
            let mut failure = conflict(
                "Storage limits changed. Review the current limits before approving an increase.",
            );
            failure
                .details
                .insert("expected_generation".into(), expected.to_string());
            failure
                .details
                .insert("actual_generation".into(), actual.to_string());
            failure
        }
        PersistenceError::StorageIdempotencyConflict { .. } => conflict(
            "This request ID already names a different storage increase. Check its original receipt.",
        ),
        PersistenceError::WorkflowGenerationConflict {
            expected, actual, ..
        } => {
            let mut failure = conflict("workflow generation guard is stale");
            if let Some(expected) = expected {
                failure
                    .details
                    .insert("expected_generation".into(), expected.to_string());
            }
            if let Some(actual) = actual {
                failure
                    .details
                    .insert("actual_generation".into(), actual.to_string());
            }
            failure
        }
        PersistenceError::MethodConflict => conflict(
            "The workflow, saved methods or queue may have changed. Review the current selection before trying again.",
        ),
        PersistenceError::DaemonGenerationConflict { .. }
        | PersistenceError::ProjectGenerationConflict { .. }
        | PersistenceError::ProjectIdempotencyConflict { .. }
        | PersistenceError::DaemonIdempotencyConflict { .. }
        | PersistenceError::WorkflowIdempotencyConflict { .. }
        | PersistenceError::ImmutableConflict { .. }
        | PersistenceError::WorkspaceUsageConflict { .. } => conflict(&bounded(&error.to_string())),
        PersistenceError::NotFound { .. } => not_found(),
        PersistenceError::ArtifactAccessDenied(_) => unauthorized(),
        PersistenceError::Corruption(_) => PublicFailure::new(
            ErrorCode::Corruption,
            "durable integrity verification failed",
            false,
        ),
        PersistenceError::UnsupportedVersion { .. }
        | PersistenceError::MigrationRequired { .. } => PublicFailure::new(
            ErrorCode::UnsupportedVersion,
            bounded(&error.to_string()),
            false,
        ),
        PersistenceError::Storage { class, .. } => {
            let code = match class {
                milkdrift_persistence::StorageFailureClass::Corruption => ErrorCode::Corruption,
                milkdrift_persistence::StorageFailureClass::ResourceExhausted => {
                    ErrorCode::Overload
                }
                milkdrift_persistence::StorageFailureClass::Unavailable
                | milkdrift_persistence::StorageFailureClass::OwnerBusy => ErrorCode::Unavailable,
                milkdrift_persistence::StorageFailureClass::Migration => {
                    ErrorCode::UnsupportedVersion
                }
                milkdrift_persistence::StorageFailureClass::Internal => ErrorCode::Internal,
            };
            PublicFailure::new(
                code,
                "durable storage operation failed",
                matches!(code, ErrorCode::Unavailable | ErrorCode::Overload),
            )
        }
        _ => invalid(&bounded(&error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::{ErrorCode, PersistenceError, public_persistence};

    #[test]
    fn a_method_conflict_can_also_mean_the_workflow_advanced() {
        let failure = public_persistence(PersistenceError::MethodConflict);
        assert_eq!(failure.code, ErrorCode::Conflict);
        assert!(failure.message.contains("workflow"));
        assert!(!failure.retryable);
    }

    #[test]
    fn assessment_conflict_returns_the_requirement_charge() {
        let failure = super::public_control(
            milkdrift_runtime::RuntimeError::AssessmentLimit { rounds: 3 }.into(),
        );
        assert_eq!(failure.code, ErrorCode::Conflict);
        assert_eq!(
            failure
                .details
                .get("assessment_rounds_spent")
                .map(String::as_str),
            Some("3")
        );
        assert!(!failure.retryable);
    }

    #[test]
    fn storage_refusals_name_only_the_relevant_limit_and_withhold_totals() {
        let refusal = |location| {
            public_persistence(PersistenceError::Bounds {
                location,
                reason: "private account totals".to_owned(),
            })
        };
        for location in [
            "workflow.storage.history_bytes",
            "workflow.storage.receipt_bytes",
            "workflow.storage.receipt_entries",
            "workflow.storage.successor",
        ] {
            let error = refusal(location);
            assert_eq!(error.code, ErrorCode::Overload);
            assert!(!error.retryable);
            assert_eq!(
                error.details.get("limit").map(String::as_str),
                Some(location)
            );
            assert!(!error.message.contains("private account totals"));
        }
        let unrelated = refusal("workflow.storage.document");
        assert_eq!(unrelated.code, ErrorCode::InvalidInput);
        assert!(unrelated.details.is_empty());
    }
}
