use super::{
    ActorSession, ErrorCode, Owner, PublicFailure, TaskId, TaskRecord, TaskSelection, TaskState,
    WorkflowId, failure,
};
use milkdrift_control_protocol::tasks::TaskPublishedOutputDto;
use milkdrift_runtime::TaskResult;
use std::collections::BTreeMap;

pub(super) struct ResultContent {
    pub(super) artifacts: Vec<String>,
    pub(super) outputs: BTreeMap<String, TaskPublishedOutputDto>,
    pub(super) bytes: Vec<u8>,
}

impl ResultContent {
    // Choose only among actual publications after all sibling access checks.
    // A provider's response envelope can accompany its named answer.
    pub(super) fn follow_up_output(&self, state: TaskState, can_edit: bool) -> Option<String> {
        if state != TaskState::Completed || !can_edit || std::str::from_utf8(&self.bytes).is_err() {
            return None;
        }
        let (name, output) = match self.outputs.len() {
            1 => self.outputs.first_key_value()?,
            _ => self.outputs.get_key_value("final_text")?,
        };
        let media = output.media_type.as_deref()?;
        (output.available
            && output.artifact_id.is_some()
            && output.bytes <= milkdrift_blueprint::MAX_TASK_OUTPUT_BYTES
            && (media == "text/plain" || (self.outputs.len() == 1 && media.starts_with("text/"))))
        .then(|| name.clone())
    }
}

impl Owner {
    pub(super) fn search_task_text(
        &self,
        session: &ActorSession,
        task: &TaskRecord,
        search: &str,
    ) -> Result<bool, PublicFailure> {
        let Some(result) = task.effective_result() else {
            return Ok(false);
        };
        match self.task_content(session, result) {
            Ok(content) => Ok(std::str::from_utf8(&content.bytes)
                .is_ok_and(|text| text.to_lowercase().contains(search))),
            Err(error)
                if matches!(
                    error.code,
                    ErrorCode::Unauthorized | ErrorCode::Unauthenticated | ErrorCode::NotFound
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    // Preview, search and download share all output checks. A readable text
    // sibling alone cannot disclose a result marked restricted in task detail.
    pub(super) fn task_content(
        &self,
        session: &ActorSession,
        result: &TaskResult,
    ) -> Result<ResultContent, PublicFailure> {
        let artifacts = result
            .terminal
            .outputs()
            .iter()
            .map(|output| {
                self.artifact_metadata(session, output.identity())
                    .map(|metadata| metadata.artifact_id)
            })
            .collect::<Result<_, _>>()?;
        let outputs = result
            .outputs
            .iter()
            .map(|(name, output)| {
                self.artifact_range(session, output.identity(), 0, 1, "task-published-output")?;
                let metadata = self.artifact_metadata(session, output.identity())?;
                Ok((
                    name.clone(),
                    TaskPublishedOutputDto {
                        artifact_id: Some(metadata.artifact_id),
                        media_type: output.media_type().map(str::to_owned),
                        bytes: metadata.size,
                        available: true,
                    },
                ))
            })
            .collect::<Result<_, PublicFailure>>()?;
        Ok(ResultContent {
            artifacts,
            outputs,
            bytes: self.task_text_bytes(session, result)?,
        })
    }

    fn task_text_bytes(
        &self,
        session: &ActorSession,
        result: &TaskResult,
    ) -> Result<Vec<u8>, PublicFailure> {
        let mut bytes = Vec::new();
        let maximum =
            2_097_152usize.saturating_add(result.terminal.outputs().len().saturating_sub(1));
        // A model's answer is the first readable content; canonical response and tool evidence
        // remain in the complete download, in their retained order after that named output.
        let answer = result
            .outputs
            .get("final_text")
            .filter(|answer| result.terminal.outputs().contains(answer));
        let outputs = answer.into_iter().chain(
            result
                .terminal
                .outputs()
                .iter()
                .filter(|output| Some(*output) != answer),
        );
        for output in outputs.filter(|output| {
            output
                .media_type()
                .is_some_and(|media| media.starts_with("text/") || media.contains("json"))
        }) {
            if !bytes.is_empty() {
                bytes.push(b'\n');
            }
            let mut offset = 0;
            loop {
                let content = self.artifact_range(
                    session,
                    output.identity(),
                    offset,
                    524_288,
                    "task-result",
                )?;
                crate::host::delivery::artifact_chunk(offset == 0, content.bytes.len());
                if bytes.len().saturating_add(content.bytes.len()) > maximum {
                    return Err(failure(
                        "combined text result exceeds 2 MiB; download individual artifacts",
                    ));
                }
                offset += u64::try_from(content.bytes.len()).map_err(failure)?;
                bytes.extend_from_slice(&content.bytes);
                if content.end {
                    break;
                }
                if content.bytes.is_empty() {
                    return Err(failure("artifact read made no progress"));
                }
            }
        }
        Ok(bytes)
    }

    pub(in crate::host) fn read_task_result_content(
        &self,
        session: &ActorSession,
        workflow: &str,
        task: &str,
    ) -> Result<String, PublicFailure> {
        let id = WorkflowId::new(workflow).map_err(failure)?;
        let task_id = TaskId::new(task).map_err(failure)?;
        let record = self.task_rows(session, &id, None, TaskSelection::One(&task_id))?;
        let result = record
            .tasks
            .get(&task_id)
            .and_then(TaskRecord::effective_result)
            .ok_or_else(crate::host::read_model::not_found)?;
        String::from_utf8(self.task_content(session, result)?.bytes).map_err(|_| {
            failure("declared text output is not UTF-8; download individual artifacts")
        })
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn follow_up_requires_a_readable_unambiguous_publication_and_edit_scope() {
        use super::{ResultContent, TaskPublishedOutputDto, TaskState};

        let output = TaskPublishedOutputDto {
            media_type: Some("text/markdown".into()),
            artifact_id: Some("answer".into()),
            bytes: 1,
            available: true,
        };
        let mut content = ResultContent {
            artifacts: vec!["answer".into()],
            outputs: [("report".into(), output.clone())].into(),
            bytes: vec![b'a'],
        };
        assert_eq!(
            content
                .follow_up_output(TaskState::Completed, true)
                .as_deref(),
            Some("report")
        );
        assert_eq!(content.follow_up_output(TaskState::Failed, true), None);
        assert_eq!(content.follow_up_output(TaskState::Completed, false), None);
        content.outputs.insert("another".into(), output.clone());
        assert_eq!(content.follow_up_output(TaskState::Completed, true), None);
        let answer = TaskPublishedOutputDto {
            media_type: Some("text/plain".into()),
            ..output
        };
        content.outputs.insert("final_text".into(), answer.clone());
        assert_eq!(
            content
                .follow_up_output(TaskState::Completed, true)
                .as_deref(),
            Some("final_text")
        );
        content.bytes = vec![255];
        assert_eq!(content.follow_up_output(TaskState::Completed, true), None);
        content.bytes = vec![b'a'];
        content.outputs.insert(
            "final_text".into(),
            TaskPublishedOutputDto {
                available: false,
                ..answer
            },
        );
        assert_eq!(content.follow_up_output(TaskState::Completed, true), None);
    }
}
