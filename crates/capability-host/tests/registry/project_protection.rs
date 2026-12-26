//! Current operator inputs refuse an earlier accepted binding without changing that acceptance.
use super::*;
use milkdrift_blueprint::{
    ProjectEnvironment, ProjectSettings, TaskPathAccess, TaskProjectAccess, TaskProjectBinding,
    TaskProjectFolder,
};
use milkdrift_capability_host::{
    AdapterExecutionContext, DirectInputSelection, capture_native_project_root,
};
use milkdrift_redb_store::RedbStore;

fn read_binding(project: &std::path::Path) -> TestResult<TaskProjectBinding> {
    let root = capture_native_project_root(project, false)?;
    let folder = TaskProjectFolder {
        requested: root.requested.to_string_lossy().into_owned(),
        physical: root.physical.to_string_lossy().into_owned(),
        identity: root.identity,
    };
    Ok(TaskProjectBinding {
        project_id: "project:retained".into(),
        generation: 1,
        paths: vec![TaskPathAccess {
            path: folder.requested.clone(),
            write: false,
        }],
        scopes: vec![folder.clone()],
        folder,
        settings: ProjectSettings {
            environment: ProjectEnvironment::Host,
            allow_changes: false,
        },
        access: TaskProjectAccess::Read,
        tools: Vec::new(),
    })
}

#[test]
fn authorized_model_resolution_checks_tool_support_on_the_selected_generation() -> TestResult {
    use milkdrift_blueprint::TaskTool;
    let directory = tempfile::tempdir()?;
    let mut binding = read_binding(directory.path())?;
    let operation = OperationId::new("model.generate")?;
    let requirement = CapabilityRequirement::new(operation);
    let registry = host(BTreeMap::new(), 2)?;
    let (evaluator, authority) = selection::exact_authority(
        CapabilityAuthorityScope::allow_any(SideEffectClass::Unknown),
        BTreeSet::new(),
    )?;
    let resolve = |binding: &TaskProjectBinding, id: &str| -> TestResult<bool> {
        let requirement = requirement.clone().exact(CapabilityId::new(id)?);
        let context = authority
            .clone()
            .with_project_binding(Some(binding.clone()));
        match registry.resolve_authorized_at(&requirement, &context, &evaluator, 150) {
            Ok(_) => Ok(true),
            Err(ExecutorError::BoundaryBeforeEntry(reason))
                if reason.contains("does not support") =>
            {
                Ok(false)
            }
            Err(error) => Err(error.into()),
        }
    };
    for (name, support) in [
        ("unadvertised", None),
        ("text-only", Some((false, false))),
        ("process-only", Some((true, false))),
        ("all-tools", Some((true, true))),
    ] {
        let descriptor = descriptor(name, 1, "fixture", 1)?;
        let adapter: Arc<dyn CapabilityAdapter> = match support {
            Some((tools, files)) => {
                lifecycle::configured_model(descriptor.identity().clone(), tools, files)?
            }
            None => Arc::new(FakeAdapter::new(descriptor.identity().clone())),
        };
        registry.register(
            descriptor.clone(),
            adapter,
            Some(observation(&descriptor, 100, true)?),
        )?;
    }
    assert!(resolve(&binding, "unadvertised")?);
    binding.tools = vec![TaskTool::ReadFile];
    for name in ["unadvertised", "text-only", "process-only"] {
        assert!(!resolve(&binding, name)?);
    }
    assert!(resolve(&binding, "all-tools")?);
    binding.access = TaskProjectAccess::Write;
    binding.settings.allow_changes = true;
    binding.paths.first_mut().ok_or("missing path")?.write = true;
    binding.tools = vec![TaskTool::WriteFile];
    assert!(!resolve(&binding, "process-only")?);
    assert!(resolve(&binding, "all-tools")?);
    binding.settings.environment = ProjectEnvironment::Process {
        capability: "local-tool".into(),
        operation: "process.execute".into(),
        generation: 1,
    };
    binding.tools = vec![TaskTool::Process {
        capability: CapabilityRequirement::new(OperationId::new("process.execute")?)
            .exact(CapabilityId::new("local-tool")?),
    }];
    assert!(!resolve(&binding, "text-only")?);
    assert!(resolve(&binding, "process-only")?);
    let next = descriptor("process-only", 2, "fixture", 1)?;
    registry.register(
        next.clone(),
        lifecycle::configured_model(next.identity().clone(), false, false)?,
        Some(observation(&next, 100, true)?),
    )?;
    assert!(!resolve(&binding, "process-only")?);
    Ok(())
}

#[test]
fn retained_project_binding_is_refused_by_current_operator_protection_before_adapter_entry()
-> TestResult {
    let directory = tempfile::tempdir()?;
    let project = directory.path().join("project");
    std::fs::create_dir(&project)?;
    let binding = read_binding(&project)?;
    let accepted_bytes = serde_json::to_vec(&binding)?;
    let descriptor = descriptor("protected-project", 1, "fixture", 1)?;
    let snapshot = ResolvedCapabilitySnapshot::from_descriptor(
        &descriptor,
        &OperationId::new("model.generate")?,
    )?;
    let request = request(&snapshot, "accepted-before-config-change")?;
    let context = AdapterExecutionContext::direct(DirectInputSelection::new(&request, 1024)?)
        .with_project_binding_for_test(binding.clone());
    let store = Arc::new(RedbStore::open(directory.path().join("store"))?);
    let earlier = host(BTreeMap::new(), 1)?;
    earlier.install_native_path_store(store.clone(), Vec::new())?;
    let old_adapter = Arc::new(FakeAdapter::new(descriptor.identity().clone()));
    earlier.register(
        descriptor.clone(),
        old_adapter.clone(),
        Some(observation(&descriptor, 100, true)?),
    )?;
    earlier.execute_exact_with_context(
        &snapshot,
        &request,
        &context,
        &CountingReporter::default(),
    )?;
    assert_eq!(old_adapter.execute_count.load(Ordering::SeqCst), 1);
    drop(earlier);

    let operator_file = project.join("new-operator.token");
    std::fs::write(&operator_file, b"protected bytes")?;
    let current = host(BTreeMap::new(), 1)?;
    current.install_native_path_store(store, vec![operator_file.clone()])?;
    let current_adapter = Arc::new(FakeAdapter::new(descriptor.identity().clone()));
    current.register(
        descriptor.clone(),
        current_adapter.clone(),
        Some(observation(&descriptor, 100, true)?),
    )?;
    let reporter = CountingReporter::default();
    let Err(error) = current.execute_exact_with_context(&snapshot, &request, &context, &reporter)
    else {
        return Err("current protected inputs must refuse the retained binding".into());
    };
    assert!(
        error
            .to_string()
            .contains("current protected operator files")
    );
    assert_eq!(current_adapter.execute_count.load(Ordering::SeqCst), 0);
    assert_eq!(reporter.0.load(Ordering::SeqCst), 0);
    assert_eq!(serde_json::to_vec(&binding)?, accepted_bytes);
    assert_eq!(
        capture_native_project_root(&project, false)?.identity,
        binding.folder.identity
    );
    assert_eq!(std::fs::read(operator_file)?, b"protected bytes");
    Ok(())
}
