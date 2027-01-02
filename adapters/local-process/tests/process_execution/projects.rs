//! The production process adapter selects pinned projects without per-project profiles.
use super::*;
use milkdrift_blueprint::{
    ProjectEnvironment, ProjectSettings, TaskPathAccess, TaskProjectAccess, TaskProjectBinding,
    TaskProjectFolder,
};

fn binding(path: &Path, access: TaskProjectAccess) -> TestResult<TaskProjectBinding> {
    let native = milkdrift_capability_host::capture_native_project_root(
        path,
        access == TaskProjectAccess::Write,
    )?;
    let folder = TaskProjectFolder {
        requested: native.requested.to_string_lossy().into_owned(),
        physical: native.physical.to_string_lossy().into_owned(),
        identity: native.identity,
    };
    Ok(TaskProjectBinding {
        project_id: "project:test".into(),
        generation: 1,
        paths: vec![TaskPathAccess {
            path: folder.requested.clone(),
            write: access == TaskProjectAccess::Write,
        }],
        scopes: vec![folder.clone()],
        folder,
        settings: ProjectSettings {
            tool_assistant: None,
            environment: ProjectEnvironment::Process {
                capability: "local-process-fixture".into(),
                operation: "process.execute".into(),
                generation: 1,
            },
            allow_changes: access == TaskProjectAccess::Write,
        },
        access,
        tools: Vec::new(),
    })
}

fn project_profile(data: &TestDataAccess) -> TestResult<milkdrift_local_process::ProcessProfile> {
    let mut value = profile_value(
        &data.root,
        vec![json!("mark"), json!("actual-project-file.txt")],
    )?;
    value
        .pointer_mut("/profile")
        .and_then(Value::as_object_mut)
        .ok_or("profile absent")?
        .insert("working_directory".into(), json!({"type":"project"}));
    parse_profile(&value)
}

#[test]
fn one_profile_writes_two_selected_projects_and_preserves_existing_files() -> TestResult {
    let data = Arc::new(TestDataAccess::new()?);
    let first = data.root.join("first");
    let second = data.root.join("second");
    fs::create_dir(&first)?;
    fs::create_dir(&second)?;
    fs::write(first.join("keep.txt"), b"user content")?;
    let profile = project_profile(&data)?;
    let (host, snapshot) = setup(
        profile.clone(),
        data,
        Arc::new(InMemorySecretResolver::new()),
    )?;
    for (index, path) in [(0, &first), (1, &second)] {
        let request = request(&profile, &format!("project-entry-{index}"), Vec::new())?;
        let context = context(&request)?
            .with_project_binding_for_test(binding(path, TaskProjectAccess::Write)?);
        let reporter = TestReporter::default();
        host.execute_exact_with_context(&snapshot, &request, &context, &reporter)?;
        assert_eq!(
            terminal_status(&reporter.events()?),
            Some(TerminalStatus::Success)
        );
        assert_eq!(fs::read(path.join("actual-project-file.txt"))?, b"entered");
    }
    assert_eq!(fs::read(first.join("keep.txt"))?, b"user content");
    Ok(())
}

#[test]
fn changed_profile_cannot_place_registered_executable_inside_project() -> TestResult {
    let data = Arc::new(TestDataAccess::new()?);
    let project = data.root.join("project");
    fs::create_dir(&project)?;
    let profile_file = data.root.join("profile.json");
    let mut value = profile_value(&data.root, vec![json!("mark"), json!("unexpected.txt")])?;
    *value
        .pointer_mut("/profile/working_directory")
        .ok_or("missing working directory")? = json!({"type":"project"});
    fs::write(&profile_file, serde_json::to_vec(&value)?)?;
    let initial = ProcessProfileDocument::from_json(&fs::read(&profile_file)?)?.into_profile();
    assert!(!initial.executable().canonicalize()?.starts_with(&project));

    let registered = copy_test_helper(&project, "registered-tool")?;
    retarget_profile(&mut value, &registered)?;
    fs::write(&profile_file, serde_json::to_vec(&value)?)?;
    let profile = ProcessProfileDocument::from_json(&fs::read(profile_file)?)?.into_profile();
    assert_eq!(profile.executable(), registered);
    let request = request(&profile, "project-overlaps-executable", Vec::new())?;
    let context = context(&request)?
        .with_project_binding_for_test(binding(&project, TaskProjectAccess::Write)?);
    let (host, snapshot) = setup(profile, data, Arc::new(InMemorySecretResolver::new()))?;
    let reporter = TestReporter::default();
    let Err(error) = host.execute_exact_with_context(&snapshot, &request, &context, &reporter)
    else {
        return Err("writable overlap with registered executable must refuse".into());
    };
    assert!(
        error
            .to_string()
            .contains("contains the configured process executable"),
        "{error}"
    );
    assert!(!project.join("unexpected.txt").exists());
    assert!(reporter.events()?.is_empty());
    Ok(())
}

#[test]
fn readonly_missing_binding_and_replaced_project_refuse_before_process_entry() -> TestResult {
    let data = Arc::new(TestDataAccess::new()?);
    let project = data.root.join("project");
    fs::create_dir(&project)?;
    let accepted = binding(&project, TaskProjectAccess::Write)?;
    let profile = project_profile(&data)?;
    let (host, snapshot) = setup(
        profile.clone(),
        data.clone(),
        Arc::new(InMemorySecretResolver::new()),
    )?;
    let mut unselected = binding(&project, TaskProjectAccess::None)?;
    unselected.paths.clear();
    unselected.scopes.clear();
    let mut stale = accepted.clone();
    stale.settings.environment = ProjectEnvironment::Process {
        capability: "local-process-fixture".into(),
        operation: "process.execute".into(),
        generation: 2,
    };
    let outside = tempfile::tempdir()?;
    for (index, context_binding) in [
        (0, None),
        (1, Some(binding(&project, TaskProjectAccess::Read)?)),
        (2, Some(unselected)),
        (3, Some(stale)),
        (4, Some(binding(outside.path(), TaskProjectAccess::Write)?)),
    ] {
        let request = request(&profile, &format!("refused-project-{index}"), Vec::new())?;
        let context = match context_binding {
            Some(binding) => context(&request)?.with_project_binding_for_test(binding),
            None => context(&request)?,
        };
        let reporter = TestReporter::default();
        assert!(
            host.execute_exact_with_context(&snapshot, &request, &context, &reporter)
                .is_err()
        );
        assert!(reporter.events()?.is_empty());
        assert!(!project.join("actual-project-file.txt").exists());
        assert!(!outside.path().join("actual-project-file.txt").exists());
    }
    fs::rename(&project, data.root.join("moved-project"))?;
    fs::create_dir(&project)?;
    let request = request(&profile, "replaced-project", Vec::new())?;
    let context = context(&request)?.with_project_binding_for_test(accepted);
    let reporter = TestReporter::default();
    assert!(
        host.execute_exact_with_context(&snapshot, &request, &context, &reporter)
            .is_err()
    );
    assert!(reporter.events()?.is_empty());
    assert!(!project.join("actual-project-file.txt").exists());
    Ok(())
}

// Environment resolution runs after the descriptor is pinned but before the host
// consumes the prepared invocation. Replace the folder in that exact interval.
struct ReplaceAfterPin(PathBuf);

impl milkdrift_capability_host::SecretResolver for ReplaceAfterPin {
    fn resolve(
        &self,
        _: &SecretRef,
    ) -> Result<milkdrift_authority::SensitiveSecret, milkdrift_capability_host::SecretResolverError>
    {
        fs::rename(&self.0, self.0.with_file_name("original"))
            .and_then(|()| fs::create_dir(&self.0))
            .map_err(|_| milkdrift_capability_host::SecretResolverError::ResolverUnavailable)?;
        Ok(milkdrift_authority::SensitiveSecret::new(
            b"fixture".to_vec(),
        ))
    }
}

#[test]
fn replacement_after_directory_pin_refuses_spawn_in_both_locations() -> TestResult {
    let data = Arc::new(TestDataAccess::new()?);
    let project = data.root.join("project");
    fs::create_dir(&project)?;
    let mut value = profile_value(&data.root, vec![json!("mark"), json!("unexpected.txt")])?;
    *value
        .pointer_mut("/profile/working_directory")
        .ok_or("missing working directory")? = json!({"type":"project"});
    *value
        .pointer_mut("/profile/environment/secrets")
        .ok_or("missing environment")? = json!({"FIXTURE":"fixture:replace-directory"});
    for stream in ["stdout", "stderr"] {
        let capture = value
            .pointer_mut(&format!("/profile/{stream}"))
            .and_then(Value::as_object_mut)
            .ok_or("capture absent")?;
        capture.insert("stream_progress".into(), json!(false));
        capture.insert("max_progress_events".into(), json!(0));
    }
    let profile = parse_profile(&value)?;
    let request = request(&profile, "project-after-pin", Vec::new())?;
    let context = context(&request)?
        .with_project_binding_for_test(binding(&project, TaskProjectAccess::Write)?);
    let (host, snapshot) = setup(
        profile,
        data.clone(),
        Arc::new(ReplaceAfterPin(project.clone())),
    )?;
    let reporter = TestReporter::default();
    let Err(error) = host.execute_exact_with_context(&snapshot, &request, &context, &reporter)
    else {
        return Err("changed working directory must refuse".into());
    };
    assert!(
        error
            .to_string()
            .contains("registered project folder changed"),
        "{error}"
    );
    let original = data.root.join("original");
    assert!(original.is_dir() && project.is_dir());
    assert!(!original.join("unexpected.txt").exists());
    assert!(!project.join("unexpected.txt").exists());
    assert!(reporter.events()?.is_empty());
    Ok(())
}

#[test]
fn configured_writer_claim_keeps_parent_alias_and_refuses_a_retarget() -> TestResult {
    let data = Arc::new(TestDataAccess::new()?);
    let first = data.root.join("first");
    let second = data.root.join("second");
    for root in [&first, &second] {
        fs::create_dir_all(root.join("repository"))?;
    }
    let alias = data.root.join("current");
    std::os::unix::fs::symlink(&first, &alias)?;
    let configured = alias.join("repository");
    let mut value = profile_value(&data.root, vec![json!("mark"), json!("unexpected.txt")])?;
    *value
        .pointer_mut("/profile/working_directory")
        .ok_or("missing working directory")? =
        json!({"type":"authorized_host_path","path":configured});
    let profile = parse_profile(&value)?;
    let request = request(&profile, "fixed-directory-alias", Vec::new())?;
    let context = context(&request)?;
    let adapter = LocalProcessAdapter::new(
        profile.clone(),
        data,
        Arc::new(InMemorySecretResolver::new()),
    )?;
    let snapshot =
        ResolvedCapabilitySnapshot::from_descriptor(adapter.descriptor(), profile.operation())?;
    let invocation = AdapterInvocation::with_context(&snapshot, &request, &context);
    assert_eq!(
        adapter.native_write_directories(&invocation)?,
        vec![configured]
    );
    fs::remove_file(&alias)?;
    std::os::unix::fs::symlink(&second, alias)?;
    assert!(adapter.native_write_directories(&invocation).is_err());
    Ok(())
}

#[test]
fn fixed_directory_profile_refuses_a_different_project_before_effects() -> TestResult {
    let data = Arc::new(TestDataAccess::new()?);
    let first = data.root.join("first");
    let second = data.root.join("second");
    fs::create_dir(&first)?;
    fs::create_dir(&second)?;
    let mut value = profile_value(&data.root, vec![json!("mark"), json!("unexpected.txt")])?;
    value
        .pointer_mut("/profile")
        .and_then(Value::as_object_mut)
        .ok_or("profile absent")?
        .insert(
            "working_directory".into(),
            json!({"type":"authorized_host_path","path":first}),
        );
    let profile = parse_profile(&value)?;
    let (host, snapshot) = setup(
        profile.clone(),
        data,
        Arc::new(InMemorySecretResolver::new()),
    )?;
    let request = request(&profile, "fixed-directory-conflict", Vec::new())?;
    let context = context(&request)?
        .with_project_binding_for_test(binding(&second, TaskProjectAccess::Write)?);
    let reporter = TestReporter::default();
    assert!(
        host.execute_exact_with_context(&snapshot, &request, &context, &reporter)
            .is_err()
    );
    assert!(!first.join("unexpected.txt").exists());
    assert!(!second.join("unexpected.txt").exists());
    Ok(())
}
