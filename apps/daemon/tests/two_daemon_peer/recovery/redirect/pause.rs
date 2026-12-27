//! A busy preparation can advance the workflow twice without entering
//! the measurement. Exercise this race while the project is still held.
use super::{
    ChangeWorkflowRequest, ClientError, ControlClient, ErrorCode, TaskChangeDto, TaskDefinitionDto,
    TaskReadDto, TaskStateDto, TestResult, WorkflowReadDto, WorkflowReceipt, observation, wait,
};

pub(super) async fn after_contention(
    owner: &ControlClient,
    frozen: &WorkflowReadDto,
    trace: &TaskReadDto,
    reader: TaskDefinitionDto,
) -> TestResult<WorkflowReceipt> {
    let id = &frozen.id;
    let mut proposal = ChangeWorkflowRequest {
        request_id: format!("pause-{}", frozen.generation),
        expected_generation: frozen.generation,
        changes: vec![
            TaskChangeDto::Wait {
                question: "Resume from the frozen client trace?".into(),
            },
            TaskChangeDto::Add {
                alias: "consumer".into(),
                definition: reader,
            },
        ],
    };
    // Deliberately let a retry overtake the original observation. The
    // request must fail without a receipt. A lost response or a different
    // conflict never permits a new request.
    let mut rejected = Vec::new();
    loop {
        let current = wait(owner, id, |view| {
            view.generation > proposal.expected_generation
                && view
                    .tasks
                    .iter()
                    .any(|t| t.id == trace.id && t.state == TaskStateDto::Queued && !t.entered)
        })
        .await?;
        assert_eq!(current.tasks, frozen.tasks);
        assert_eq!(current.review, frozen.review);
        assert_eq!(current.account, frozen.account);
        assert_eq!(current.supplied_inputs, frozen.supplied_inputs);
        assert!(current.pause.is_none());
        if !rejected.is_empty() {
            proposal.expected_generation = current.generation;
            proposal.request_id = format!("pause-{}", current.generation);
        }
        match owner.change_workflow(id, &proposal).await {
            Err(ClientError::Api(error))
                if error.code == ErrorCode::Conflict
                    && error.details.get("expected_generation")
                        == Some(&proposal.expected_generation.to_string())
                    && error
                        .details
                        .get("actual_generation")
                        .and_then(|n| n.parse::<u64>().ok())
                        .is_some_and(|generation| generation > proposal.expected_generation) =>
            {
                observation::report(format_args!(
                    "busy preparation overtook pause {} at {:?}",
                    proposal.expected_generation,
                    error.details.get("actual_generation")
                ));
                rejected.push(proposal.request_id.clone());
                assert!(rejected.len() < 8, "could not pause the unentered trace");
            }
            Err(error) => return Err(error.into()),
            Ok(receipt) => {
                assert!(!rejected.is_empty(), "accepted an obsolete pause");
                assert_eq!(receipt.generation, proposal.expected_generation + 1);
                assert_eq!(owner.workflow_receipt(&proposal.request_id).await?, receipt);
                for key in rejected {
                    assert!(matches!(owner.workflow_receipt(&key).await,
                        Err(ClientError::Api(error)) if error.code == ErrorCode::NotFound));
                }
                assert_eq!(owner.task(id, &trace.id).await?.frozen, trace.frozen);
                return Ok(receipt);
            }
        }
    }
}
