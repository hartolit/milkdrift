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
            tool_assistant: None,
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

#[test]
fn podman_selection_requires_the_reviewed_local_worker_and_whole_folder() -> TestResult {
    use milkdrift_capability::{
        BoundedJson, CapabilityCategory, ExecutionTrustClass, ExtensionKey,
        managed::MANAGED_BINDING_EXTENSION,
    };
    use serde_json::json;
    let project = tempfile::tempdir()?;
    let folder = project.path().join("source");
    std::fs::create_dir(&folder)?;
    let mut binding = read_binding(&folder)?;
    let worker_id = CapabilityId::new("managed.build.worker")?;
    let operation = OperationId::new("workspace.execute")?;
    let model = descriptor("model", 1, "fixture", 1)?;
    let contract = model
        .operations()
        .values()
        .next()
        .ok_or("operation missing")?
        .clone();
    let worker = |generation, resource, mutation, locality, trust| -> TestResult<_> {
        let binding = BoundedJson::new(json!({
            "installation":"build","generation":generation,"recipe_digest":format!("b3_{}", "1".repeat(64)),
            "resources":[{"resource":resource,"mutation":mutation}]
        }))?;
        Ok(DescriptorBuilder::new(
            worker_id.clone(),
            7,
            CapabilityCategory::Process,
            AdmissionConstraints::new(1, 0)?,
            locality,
        )
        .execution_trust(trust)
        .operations(BTreeMap::from([(operation.clone(), contract.clone())]))
        .extensions(BTreeMap::from([(
            ExtensionKey::new(MANAGED_BINDING_EXTENSION)?,
            binding,
        )]))
        .build()?)
    };
    let sandboxed = ExecutionTrustClass::SandboxedProcess;
    let descriptor = worker(7, "working", true, Locality::Local, sandboxed)?;
    let snapshot = ResolvedCapabilitySnapshot::from_descriptor(&descriptor, &operation)?;
    let request = request(&snapshot, "podman-project")?;
    let context = AdapterExecutionContext::direct(DirectInputSelection::new(&request, 1024)?);
    let select = |binding: &TaskProjectBinding, descriptor: &CapabilityDescriptor| {
        context
            .clone()
            .with_project_binding_for_test(binding.clone())
            .podman_project(descriptor, &operation)
    };
    assert!(context.podman_project(&descriptor, &operation)?.is_none());
    assert!(select(&binding, &descriptor).is_err());
    binding.settings.environment = ProjectEnvironment::Podman {
        capability: worker_id.to_string(),
        operation: operation.to_string(),
        generation: 7,
    };
    assert_eq!(
        select(&binding, &descriptor)?,
        Some(capture_native_project_root(&folder, false)?)
    );
    for wrong in [
        worker(8, "working", true, Locality::Local, sandboxed)?,
        worker(7, "other", true, Locality::Local, sandboxed)?,
        worker(7, "working", false, Locality::Local, sandboxed)?,
        worker(7, "working", true, Locality::Remote, sandboxed)?,
        worker(
            7,
            "working",
            true,
            Locality::Local,
            ExecutionTrustClass::TrustedHostProcess,
        )?,
        milkdrift_capability_host::managed::managed_lifecycle_descriptor()?,
    ] {
        assert!(select(&binding, &wrong).is_err());
    }
    let registry = host(BTreeMap::new(), 1)?;
    registry.register(
        descriptor.clone(),
        Arc::new(FakeAdapter::new(worker_id.clone())),
        Some(observation(&descriptor, 100, true)?),
    )?;
    let (evaluator, authority) = selection::exact_authority(
        CapabilityAuthorityScope::allow_any(SideEffectClass::Unknown),
        BTreeSet::new(),
    )?;
    let resolve = |binding: &TaskProjectBinding, requirement: &CapabilityRequirement| {
        registry.resolve_authorized_at(
            requirement,
            &authority
                .clone()
                .with_project_binding(Some(binding.clone())),
            &evaluator,
            150,
        )
    };
    let requirement = CapabilityRequirement::new(operation.clone());
    assert!(resolve(&binding, &requirement).is_err());
    let exact = requirement.exact(worker_id.clone());
    assert_eq!(resolve(&binding, &exact)?.snapshot(), &snapshot);
    let mut changed = binding.clone();
    changed.settings.environment = ProjectEnvironment::Podman {
        capability: worker_id.to_string(),
        operation: operation.to_string(),
        generation: 6,
    };
    assert!(resolve(&changed, &exact).is_err());
    assert!(select(&changed, &descriptor).is_err());
    changed = binding.clone();
    changed.access = TaskProjectAccess::None;
    changed.paths.clear();
    changed.scopes.clear();
    assert!(select(&changed, &descriptor).is_err());
    let nested = folder.join("narrow");
    std::fs::create_dir(&nested)?;
    let mut narrowed = read_binding(&nested)?;
    narrowed.folder = binding.folder.clone();
    narrowed.settings = binding.settings.clone();
    assert!(select(&narrowed, &descriptor).is_err());
    binding.access = TaskProjectAccess::Write;
    binding.settings.allow_changes = true;
    assert!(select(&binding, &descriptor).is_err());
    binding.paths.first_mut().ok_or("missing scope")?.write = true;
    assert_eq!(
        select(&binding, &descriptor)?,
        Some(capture_native_project_root(&folder, true)?)
    );
    binding.settings.allow_changes = false;
    assert!(select(&binding, &descriptor).is_err());
    binding.settings.allow_changes = true;
    std::fs::rename(&folder, project.path().join("original"))?;
    std::fs::create_dir(&folder)?;
    assert!(select(&binding, &descriptor).is_err());
    assert!(resolve(&binding, &exact).is_err());
    Ok(())
}
