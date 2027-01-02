use super::{
    BTreeMap, BTreeSet, MAX_PREVIOUS_DEFINITIONS, RuntimeError, TaskId, TaskInputBinding,
    TaskRecord, TaskState, WorkflowRecord, future_task, invalid,
};
pub(in crate::tasks) fn correction_result<'a>(
    record: &'a WorkflowRecord,
    original: &TaskRecord,
    correction: &TaskId,
) -> Result<&'a crate::tasks::TaskResult, RuntimeError> {
    let replacement = record
        .tasks
        .get(correction)
        .ok_or_else(|| invalid("corrective task does not exist"))?;
    if replacement.state != TaskState::Completed
        || replacement.definition.corrective_of.as_ref() != Some(&original.id)
        || replacement.adopted_correction.is_some()
    {
        return Err(invalid(
            "adoption requires successful explicitly linked correction without an adoption chain",
        ));
    }
    let result = replacement
        .effective_result()
        .ok_or_else(|| invalid("successful correction lacks immutable result"))?;
    if let Some(reason) =
        crate::tasks::output_contract_failure(&original.definition, &result.outputs)
    {
        return Err(invalid(format!(
            "correction does not satisfy original outputs: {reason}"
        )));
    }
    Ok(result)
}

pub(super) fn adopt_correction(
    record: &mut WorkflowRecord,
    original_id: &TaskId,
    correction: &TaskId,
    redirects: &[milkdrift_blueprint::TaskBindingRedirect],
) -> Result<(), RuntimeError> {
    if redirects.len() > milkdrift_blueprint::MAX_CORRECTION_REDIRECTS || original_id == correction
    {
        return Err(invalid(
            "correction redirects exceed their bound or form a cycle",
        ));
    }
    let original = record
        .tasks
        .get(original_id)
        .ok_or_else(|| invalid("corrected task does not exist"))?;
    if !matches!(original.state, TaskState::Failed | TaskState::Stopped)
        || original.adopted_correction.is_some()
    {
        return Err(invalid(
            "adoption requires a settled failed/stopped task without an existing adoption",
        ));
    }
    let outputs = correction_result(record, original, correction)?
        .outputs
        .clone();
    if record.goal_check.is_some() {
        // Every edge in a checked plan requires one answer. A consumer
        // omitted from this decision would wait forever on the failed
        // producer, even if its row is outside the editor's page.
        let prior = record
            .tasks
            .baseline
            .as_ref()
            .ok_or_else(|| invalid("Missing checked plan dependencies."))?;
        if prior
            .blocked_consumers(original_id, "final_text", None)
            .any(|(id, version)| {
                !redirects
                    .iter()
                    .any(|entry| &entry.consumer == id && entry.expected_version == version)
            })
        {
            return Err(invalid(
                "Update every waiting step to use the corrected answer before adopting this correction.",
            ));
        }
    }
    let original_declarations = original.definition.outputs.clone();
    let original_outputs = original
        .effective_result()
        .map(|result| result.outputs.clone())
        .unwrap_or_default();
    let mut changed = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for redirect in redirects {
        if !seen.insert((redirect.consumer.clone(), redirect.input.clone())) {
            return Err(invalid(
                "correction redirects the same input more than once",
            ));
        }
        let consumer = future_task(record, &redirect.consumer, redirect.expected_version)?;
        let Some(TaskInputBinding::TaskOutput { task, output, .. }) =
            consumer.definition.inputs.get_mut(&redirect.input)
        else {
            return Err(invalid(
                "correction redirect must name an existing task-output binding",
            ));
        };
        if task != original_id || !outputs.contains_key(output) {
            return Err(invalid(
                "correction redirect names another source or an absent replacement output",
            ));
        }
        // A historical producer may have published this named result without declaring it.
        // Its observed length is not a replacement ceiling; its media type and the task output
        // allowance are the prospective contract. Empty declarations never bypass this check.
        validate_redirect_output(
            &original_declarations,
            &original_outputs,
            output,
            outputs
                .get(output)
                .ok_or_else(|| invalid("replacement output disappeared"))?,
        )?;
        if changed.insert(redirect.consumer.clone()) {
            if consumer.previous_definitions.len() >= MAX_PREVIOUS_DEFINITIONS {
                return Err(invalid("retained task definition capacity exhausted"));
            }
            consumer
                .previous_definitions
                .push(consumer.definition.clone());
        }
        let predicate = consumer.definition.predicate(original_id);
        if consumer.definition.dependency_predicates.is_empty() {
            consumer.definition.dependency_predicates = consumer
                .definition
                .dependencies
                .iter()
                .map(|id| (id.clone(), consumer.definition.predicate(id)))
                .collect();
        }
        if let Some(TaskInputBinding::TaskOutput { task, .. }) =
            consumer.definition.inputs.get_mut(&redirect.input)
        {
            *task = correction.clone();
        }
        consumer.definition.dependencies.insert(correction.clone());
        consumer
            .definition
            .dependency_predicates
            .entry(correction.clone())
            .and_modify(|prior| {
                if predicate == milkdrift_blueprint::DependencyPredicate::Success {
                    *prior = predicate;
                }
            })
            .or_insert(predicate);
    }
    for id in changed {
        let consumer = record
            .tasks
            .get_mut(&id)
            .ok_or_else(|| invalid("redirected consumer disappeared"))?;
        if !consumer.definition.inputs.values().any(|binding| matches!(binding, TaskInputBinding::TaskOutput { task, .. } | TaskInputBinding::SettledOutcome { task } if task == original_id)) {
            consumer.definition.dependencies.remove(original_id);
            consumer.definition.dependency_predicates.remove(original_id);
        }
        consumer.advance_definition(record.steering.as_ref().map(|s| s.version))?;
    }
    record
        .tasks
        .get_mut(original_id)
        .ok_or_else(|| invalid("corrected task disappeared"))?
        .adopted_correction = Some(correction.clone());
    Ok(())
}

fn validate_redirect_output(
    declarations: &BTreeMap<String, milkdrift_blueprint::TaskOutputDeclaration>,
    original_outputs: &BTreeMap<String, milkdrift_capability::ArtifactReference>,
    output: &str,
    replacement: &milkdrift_capability::ArtifactReference,
) -> Result<(), RuntimeError> {
    if let Some(contract) = declarations.get(output) {
        return contract.validate_reference(replacement).map_err(invalid);
    }
    let original = original_outputs
        .get(output)
        .ok_or_else(|| invalid("redirected source lacks a retained named output"))?;
    let media_type = original
        .media_type()
        .ok_or_else(|| invalid("redirected source lacks retained media type"))?;
    let contract = milkdrift_blueprint::TaskOutputDeclaration {
        required: true,
        media_type: Some(media_type.into()),
        max_bytes: milkdrift_blueprint::MAX_TASK_OUTPUT_BYTES,
    };
    contract.validate_reference(original).map_err(invalid)?;
    contract.validate_reference(replacement).map_err(invalid)
}

#[cfg(test)]
mod tests {
    use super::validate_redirect_output;
    use milkdrift_blueprint::TaskOutputDeclaration;
    use milkdrift_capability::ArtifactReference;
    use std::collections::BTreeMap;

    #[test]
    fn historical_redirect_uses_retained_media_and_finite_allowance_not_original_length()
    -> Result<(), Box<dyn std::error::Error>> {
        let reference = |media: &str, bytes| {
            ArtifactReference::new(
                "retained-report",
                "0".repeat(64),
                Some(media.into()),
                Some(bytes),
            )
        };
        let original = BTreeMap::from([("report".into(), reference("text/plain", 3)?)]);
        for (media, bytes, accepted) in [
            ("text/plain", 40, true),
            ("text/plain", 2_097_152, true),
            ("text/plain", 2_097_153, false),
            ("text/markdown", 3, false),
        ] {
            assert_eq!(
                validate_redirect_output(
                    &BTreeMap::new(),
                    &original,
                    "report",
                    &reference(media, bytes)?
                )
                .is_ok(),
                accepted
            );
        }
        let declarations = BTreeMap::from([(
            "report".into(),
            TaskOutputDeclaration {
                required: true,
                media_type: Some("text/plain".into()),
                max_bytes: 8,
            },
        )]);
        assert!(
            validate_redirect_output(
                &declarations,
                &original,
                "report",
                &reference("text/plain", 9)?
            )
            .is_err()
        );
        assert!(
            validate_redirect_output(
                &BTreeMap::new(),
                &original,
                "missing",
                &reference("text/plain", 3)?
            )
            .is_err()
        );
        Ok(())
    }
}
