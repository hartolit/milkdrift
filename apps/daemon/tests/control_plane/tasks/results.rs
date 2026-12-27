//! Search, download and preview share the same retained text and permissions.
use super::*;

fn paired_text_profile(directory: &TempDir, bytes: usize) -> TestResult<std::path::PathBuf> {
    let profile = configured_process_profile(directory)?;
    let mut document: serde_json::Value = serde_json::from_slice(&fs::read(&profile)?)?;
    *document
        .pointer_mut("/profile/arguments")
        .ok_or("profile arguments absent")? =
        serde_json::json!(["text-output-pair", bytes.to_string()]);
    *document
        .pointer_mut("/profile/outputs")
        .ok_or("profile outputs absent")? = serde_json::json!([
        {"name":"stdout","relative_path":"stdout.txt","media_type":"text/plain","required":true},
        {"name":"stderr","relative_path":"stderr.txt","media_type":"text/plain","required":true}
    ]);
    *document
        .pointer_mut("/profile/limits/max_file_bytes")
        .ok_or("profile max_file_bytes absent")? = serde_json::json!(1_048_576);
    *document
        .pointer_mut("/profile/limits/max_total_materialized_bytes")
        .ok_or("profile max_total_materialized_bytes absent")? = serde_json::json!(2_097_152);
    *document
        .pointer_mut("/profile/limits/max_total_output_bytes")
        .ok_or("profile max_total_output_bytes absent")? = serde_json::json!(2_097_152);
    *document
        .pointer_mut("/profile/limits/max_output_files")
        .ok_or("profile max_output_files absent")? = serde_json::json!(2);
    *document
        .pointer_mut("/profile/limits/artifact_chunk_bytes")
        .ok_or("profile artifact_chunk_bytes absent")? = serde_json::json!(65_536);
    fs::write(&profile, serde_json::to_vec(&document)?)?;
    Ok(profile)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tiny_results_yield_after_eight_ranges_including_named_output_probes() -> TestResult {
    let directory = TempDir::new()?;
    let profile = paired_text_profile(&directory, 16)?;
    let daemon = start(
        configuration_with_process_profiles(&directory, 32, vec![profile])?,
        CONTROLLER_TOKEN,
    )
    .await?;
    let mut request = create_request("tiny-pairs", true);
    for alias in ["second", "third"] {
        request.tasks.push(NewTaskDto {
            alias: alias.into(),
            definition: task_definition("golden-local-process", "process.execute"),
        });
    }
    let receipt = daemon.client.create_workflow(&request).await?;
    for task in receipt.aliases.values() {
        wait_task(
            &daemon.client,
            &receipt.workflow_id,
            task,
            TaskStateDto::Completed,
        )
        .await?;
    }
    // Two probes and two text ranges per task. The third result belongs
    // to the next page even though all the text fits in a hundred bytes.
    let query = "missing phrase";
    let first = daemon.client.workflows(query, None, 10).await?;
    assert!(first.items.is_empty() && first.truncated && first.next_cursor.is_some());
    let last = daemon
        .client
        .workflows(query, first.next_cursor.as_deref(), 10)
        .await?;
    assert!(last.items.is_empty() && !last.truncated && last.next_cursor.is_none());
    daemon.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn maximum_result_yields_before_prefetched_row_and_resume_rechecks_live_access() -> TestResult
{
    let directory = TempDir::new()?;
    let profile = paired_text_profile(&directory, 1_048_576)?;
    let mut config = configuration_document_with_process_profiles(&directory, 32, vec![profile])?;
    let observer = config.actors.get_mut(1).ok_or("observer absent")?;
    observer.authority.resources.workflow_run = WorkflowRunScope::Any;
    observer.authority.resources.artifacts = ActorGrantConfig::dangerous_administrator()
        .resources
        .artifacts;
    observer.authority.dangerous_allow_broad_authority = true;
    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let mut request = create_request("large-pair", false);
    let mut definition = task_definition("golden-local-process", "process.execute");
    request.tasks.push(NewTaskDto {
        alias: "other".into(),
        definition: definition.clone(),
    });
    let receipt = daemon.client.create_workflow(&request).await?;
    let workflow = &receipt.workflow_id;
    let mut tasks: Vec<_> = receipt.aliases.into_values().collect();
    tasks.sort();
    let [first, second] = tasks.as_slice() else {
        return Err("two tasks required".into());
    };
    for task in &tasks {
        wait_task(&daemon.client, workflow, task, TaskStateDto::Queued).await?;
    }
    // Leave the second row editable and publish a maximum-size result on the first.
    let mut ready = definition.clone();
    ready.inputs.clear();
    daemon
        .client
        .change_workflow(
            workflow,
            &ChangeWorkflowRequest {
                request_id: "run-first".into(),
                expected_generation: daemon.client.workflow(workflow).await?.generation,
                changes: vec![TaskChangeDto::Revise {
                    task: first.clone(),
                    expected_version: 1,
                    definition: ready,
                }],
            },
        )
        .await?;
    let result = wait_task(&daemon.client, workflow, first, TaskStateDto::Completed)
        .await?
        .result
        .ok_or("first task result absent")?;
    let joined = if result.text.starts_with('o') {
        "oo\nee"
    } else {
        "ee\noo"
    };
    let reviewer = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let across = reviewer.workflows(joined, None, 10).await?;
    assert_eq!(across.items.len(), 1);
    assert!(!across.truncated && across.next_cursor.is_none());

    let query = "late title";
    let abandoned = client(&daemon.endpoint, CONTROLLER_TOKEN)?;
    let page = abandoned.workflows(query, None, 10).await?;
    assert!(page.items.is_empty() && page.truncated && page.next_cursor.is_some());
    drop(abandoned);
    let partial = reviewer.workflows(query, None, 10).await?;
    let cursor = partial
        .next_cursor
        .ok_or("large result skipped unfinished work")?;
    assert!(partial.items.is_empty() && partial.truncated);
    assert!(
        matches!(daemon.client.workflows(query, Some(&cursor), 10).await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::InvalidInput)
    );
    let before = daemon.client.workflow(workflow).await?;
    definition.title = query.into();
    let change = daemon
        .client
        .change_workflow(
            workflow,
            &ChangeWorkflowRequest {
                request_id: "mark-second".into(),
                expected_generation: before.generation,
                changes: vec![TaskChangeDto::Revise {
                    task: second.clone(),
                    expected_version: 1,
                    definition,
                }],
            },
        )
        .await?;
    let resumed = reviewer.workflows(query, Some(&cursor), 10).await?;
    let [hit] = resumed.items.as_slice() else {
        return Err("resume skipped the edited task".into());
    };
    assert_eq!(&hit.id, workflow);
    // Maintenance can advance the live header again after the edit.
    assert!(hit.generation >= change.generation && hit.generation > before.generation);
    assert!(!resumed.truncated && resumed.next_cursor.is_none());
    daemon.stop().await?;

    // Keep the credential and actor while narrowing artifact access.
    let observer = config.actors.get_mut(1).ok_or("observer absent")?;
    observer.grant_revision += 1;
    observer.authority.resources.artifacts = ArtifactAuthorityScope::none();
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let reviewer = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    assert!(matches!(reviewer.workflows(query, Some(&cursor), 10).await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::InvalidInput));
    let hidden = reviewer.workflows(joined, None, 10).await?;
    assert!(hidden.items.is_empty() && !hidden.truncated);
    assert_eq!(reviewer.workflows(query, None, 10).await?.items.len(), 1);
    daemon.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn maximum_text_outputs_allow_bounded_separators_and_non_utf8_keeps_lifecycle_readable()
-> TestResult {
    for non_utf8 in [false, true] {
        let directory = TempDir::new()?;
        let invalid_bytes = [0xff, 0xfe, b'a'];
        let profile = if non_utf8 {
            let profile = configured_process_profile(&directory)?;
            let mut document: serde_json::Value = serde_json::from_slice(&fs::read(&profile)?)?;
            *document
                .pointer_mut("/profile/arguments")
                .ok_or("profile arguments absent")? = serde_json::json!(["non-utf8-output"]);
            *document
                .pointer_mut("/profile/outputs")
                .ok_or("profile outputs absent")? = serde_json::json!([{"name":"report","relative_path":"result.txt","media_type":"text/plain","required":true}]);
            fs::write(&profile, serde_json::to_vec(&document)?)?;
            profile
        } else {
            paired_text_profile(&directory, 1_048_576)?
        };
        let daemon = start(
            configuration_with_process_profiles(&directory, 32, vec![profile])?,
            CONTROLLER_TOKEN,
        )
        .await?;
        let request = create_request(
            if non_utf8 {
                "non-utf8-result"
            } else {
                "maximum-result"
            },
            true,
        );
        let accepted = daemon.client.create_workflow(&request).await?;
        let task = accepted
            .aliases
            .get("inspect")
            .ok_or("task alias missing")?;
        let completed = wait_task(
            &daemon.client,
            &accepted.workflow_id,
            task,
            TaskStateDto::Completed,
        )
        .await?;
        let result = completed.result.as_ref().ok_or("retained result absent")?;
        assert!(!completed.result_restricted);
        let response = reqwest::Client::new()
            .get(daemon.endpoint.join(&format!(
                "v1/workflows/{}/tasks/{task}/result/content",
                accepted.workflow_id
            ))?)
            .bearer_auth(CONTROLLER_TOKEN)
            .send()
            .await?;
        if non_utf8 {
            assert!(result.text_unavailable);
            assert!(result.text.is_empty() && !result.text_truncated);
            assert_eq!(
                result.digest,
                format!("b3_{}", blake3::hash(&invalid_bytes))
            );
            assert_eq!(result.artifacts.len(), 1);
            let artifact = result.artifacts.first().ok_or("output artifact missing")?;
            assert_eq!(
                daemon.client.artifact_range(artifact, 0, 2).await?.bytes,
                invalid_bytes
            );
            assert_eq!(response.status(), reqwest::StatusCode::BAD_REQUEST);
            assert!(response.text().await?.contains("individual artifacts"));
        } else {
            assert!(!result.text_unavailable && result.text_truncated);
            assert_eq!(result.artifacts.len(), 2);
            assert_eq!(response.status(), reqwest::StatusCode::OK);
            let bytes = response.bytes().await?;
            assert_eq!(bytes.len(), 2_097_153);
            assert_eq!(
                bytes.iter().filter(|byte| **byte == b'o').count(),
                1_048_576
            );
            assert_eq!(
                bytes.iter().filter(|byte| **byte == b'e').count(),
                1_048_576
            );
            assert_eq!(bytes.iter().filter(|byte| **byte == b'\n').count(), 1);
            assert_eq!(result.digest, format!("b3_{}", blake3::hash(&bytes)));
        }
        daemon.stop().await?;
    }
    Ok(())
}
