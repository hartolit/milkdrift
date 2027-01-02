use super::{PROJECT_ID, PinnedProject, project_id_mappings};
use crate::{LinuxRecipe, ModelService, recipe::Deployment, units};
use milkdrift_capability::{BoundedJson, managed::ManagedName};
use milkdrift_persistence::managed::ApprovedSetup;
use std::path::Path;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn setup(image: Option<String>, temporary_builds: bool) -> Result<ApprovedSetup> {
    let generation = 1;
    let mut recipe = LinuxRecipe::from_json(include_bytes!(
        "../../../tests/fixtures/owned-recipe-v2.json"
    ))?;
    recipe.model_service = ModelService::Disabled {};
    recipe.temporary_builds = temporary_builds;
    if let Some(image) = image {
        recipe.worker_image = image;
    }
    let ownership = crate::digest("attached-project-test");
    let prefix = units::volume_prefix("project-fixture", &ownership);
    let reference = recipe.reference()?;
    let deployment = Deployment {
        recipe,
        installation: ManagedName::new("attachment-test")?,
        generation,
        unit: format!("{prefix}g{generation}"),
        volume_prefix: prefix,
        manager_root: "/manager".into(),
        systemd_directory: "/quadlets".into(),
        quadlet_directory: "/quadlets".into(),
    };
    Ok(ApprovedSetup {
        protection: None,
        recipe: reference,
        mechanism: "linux-quadlet-v4".to_owned(),
        configuration: BoundedJson::new(serde_json::to_value(deployment)?)?,
        platform_owner: "project-fixture".to_owned(),
        ownership,
        resources: Vec::new(),
        capabilities: Vec::new(),
    })
}

#[cfg(target_os = "linux")]
fn pinned(path: &Path, write: bool, temporary: bool) -> Result<PinnedProject> {
    let root = milkdrift_capability_host::capture_native_project_root(path, write)?;
    let mut project =
        PinnedProject::open(root, &std::env::current_exe()?.canonicalize()?, temporary)?;
    project.source = path.join("unused-test-target");
    Ok(project)
}

fn maps() -> serde_json::Value {
    serde_json::json!({
        "UidMap": ["0:1:65534", "65534:0:1", "65535:65535:1"],
        "GidMap": ["0:65537:65534", "65534:0:1", "65535:131071:1"]
    })
}

#[test]
#[cfg(target_os = "linux")]
fn project_cannot_contain_the_operator_pin_executable() -> Result {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    std::fs::create_dir(&project)?;
    let inside = project.join("daemon");
    std::fs::write(&inside, b"operator executable")?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&inside, std::fs::Permissions::from_mode(0o700))?;
    let root = milkdrift_capability_host::capture_native_project_root(&project, true)?;
    assert!(PinnedProject::open(root, &inside, false).is_err());
    Ok(())
}

#[test]
fn attached_maps_expose_only_one_explicit_nonroot_user_and_group() -> Result {
    assert!(project_id_mappings(Some(&maps())));
    let reordered = serde_json::json!({
        "UidMap": ["0:65537:65534", "65535:131071:1", "65534:0:1"],
        "GidMap": ["0:65537:65534", "65535:131071:1", "65534:0:1"]
    });
    assert!(project_id_mappings(Some(&reordered)));
    for invalid in [
        vec!["0:0:65536"],
        vec!["0:1:65536"],
        vec!["0:1:65534", "65534:0:1", "65535:1:1"],
        vec!["0:1:65534", "65534:0:2"],
        vec!["0:1:65534", "65534:0:1"],
        vec!["0:1:65535", "65535:0:1"],
        vec!["0:1:65534", "65534:0:1", "65535:18446744073709551615:1"],
    ] {
        for key in ["UidMap", "GidMap"] {
            let mut changed = maps();
            *changed.get_mut(key).ok_or("map missing")? = serde_json::json!(invalid);
            assert!(!project_id_mappings(Some(&changed)), "{key} {invalid:?}");
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn attachment_refuses_missing_helper_and_custom_engine_root_overlap() -> Result {
    let parent = tempfile::tempdir()?;
    let root = parent.path().join("project");
    std::fs::create_dir(&root)?;
    let project = pinned(&root, true, false)?;
    let d = units::deployment(&setup(None, false)?)?;
    assert!(PinnedProject::capture(project.root.clone(), &d, None, false).is_err());
    let outside = tempfile::tempdir()?;
    project.verify_engine_paths(
        &serde_json::json!({"host":{"security":{"rootless":true}},"store":{
            "graphRoot":outside.path(), "runRoot":outside.path()
        }}),
    )?;
    for overlap in [&root, parent.path()] {
        assert!(
            project
                .verify_engine_paths(
                    &serde_json::json!({"host":{"security":{"rootless":true}},"store":{
                        "graphRoot":overlap, "runRoot":outside.path()
                    }})
                )
                .is_err()
        );
    }
    assert!(project.verify_engine_paths(&serde_json::json!({})).is_err());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn attachment_pins_original_directory_and_refuses_path_replacement() -> Result {
    let parent = tempfile::tempdir()?;
    let path = parent.path().join("project");
    std::fs::create_dir(&path)?;
    std::fs::write(path.join("retained"), b"original")?;
    let project = pinned(&path, true, false)?;
    std::fs::rename(&path, parent.path().join("original"))?;
    std::fs::create_dir(&path)?;
    std::fs::write(path.join("retained"), b"replacement")?;
    assert!(project.revalidate().is_err());
    assert_eq!(
        std::fs::read(
            Path::new(&format!(
                "/proc/self/fd/{}",
                std::os::fd::AsRawFd::as_raw_fd(&project.directory)
            ))
            .join("retained")
        )?,
        b"original"
    );
    assert_eq!(std::fs::read(path.join("retained"))?, b"replacement");
    Ok(())
}

#[test]
fn temporary_approval_changes_only_the_worker_input_version() -> Result {
    for (enabled, version) in [(false, 2), (true, 3)] {
        let worker = super::super::descriptor(&setup(None, enabled)?)?;
        let operation = worker
            .operations()
            .get(&milkdrift_capability::OperationId::new(
                "workspace.execute",
            )?)
            .ok_or("missing operation")?;
        assert_eq!(operation.input().id().as_str(), "milkdrift.managed.worker");
        assert_eq!(operation.input().version(), version);
        assert_eq!(operation.output().version(), 2);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn temporary_entry_requires_the_exact_command_and_original_claim() -> Result {
    use super::super::request::decode;
    use serde_json::json;
    let setup = setup(None, true)?;
    let recipe = units::deployment(&setup)?.recipe;
    let root = tempfile::tempdir()?;
    let input = |value| -> Result<_> { Ok(decode(&BoundedJson::new(value)?, &recipe, true)?) };
    let command = json!({"argv":["/usr/bin/cat","two words"],"temporary":true});
    let request = input(command.clone())?;
    let project = pinned(root.path(), true, request.temporary)?;
    let current = input(json!(command.to_string()))?;
    request.check_entry(&current, Some(&project), Some(&project.root))?;
    let argv = super::super::task_arguments(&setup, "mdtask-test", &request.argv, Some(&project))?;
    let [.., entrypoint, entry, image, operation, program, path] = argv.as_slice() else {
        return Err("wrong arguments".into());
    };
    assert_eq!(entrypoint, "--entrypoint");
    assert_eq!(entry, "/usr/local/bin/milkdrift-project");
    assert_eq!(image, &recipe.worker_image);
    let actual = json!({"Path":entry,"Args":[operation,program,path]});
    super::verify_command(&actual, &request.argv)?;
    assert!(
        super::verify_command(
            &json!({"Path":"/usr/bin/cat","Args":["two words"]}),
            &request.argv
        )
        .is_err()
    );
    // Matching the physical argv alone would allow a writable, unwrapped call.
    let ordinary = input(json!({"argv":request.argv}))?;
    assert_eq!(ordinary.argv, request.argv);
    for changed in [
        ordinary,
        input(json!({"argv":["/usr/bin/cat","changed"],"temporary":true}))?,
        input(
            json!({"argv":["/usr/bin/cat","two words"],"temporary":true,"stdout_artifact":true}),
        )?,
    ] {
        assert!(
            request
                .check_entry(&changed, Some(&project), Some(&project.root))
                .is_err()
        );
    }
    assert!(request.check_entry(&current, None, None).is_err());
    let read = pinned(root.path(), false, true)?;
    assert!(
        request
            .check_entry(&current, Some(&project), Some(&read.root))
            .is_err()
    );
    let write = pinned(root.path(), true, false)?;
    assert!(
        request
            .check_entry(&current, Some(&write), Some(&project.root))
            .is_err()
    );
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn attachment_arguments_preserve_folder_ownership_without_relabel_or_owned_volume() -> Result {
    let root = tempfile::tempdir()?;
    for (write, temporary, mode) in [
        (false, false, "ro"),
        (true, false, "rw"),
        (true, true, "ro"),
        (false, true, "ro"),
    ] {
        let project = pinned(root.path(), write, temporary)?;
        assert_eq!(project.root.write, write);
        let args = super::super::task_arguments(
            &setup(None, temporary)?,
            "mdtask-test",
            &["/usr/bin/cargo".into(), "check".into()],
            Some(&project),
        )?;
        assert!(args.iter().any(|arg| arg == "--workdir=/project"));
        assert!(
            args.iter()
                .any(|arg| arg == &format!("--user={PROJECT_ID}:{PROJECT_ID}"))
        );
        assert!(
            args.iter()
                .any(|arg| arg.contains(&format!("dst=/project,{mode},")))
        );
        assert!(!args.iter().any(|arg| arg.contains("/workspace")
            || arg.contains(":U")
            || arg.contains("relabel")));
        assert!(!args.iter().any(|arg| arg == "--privileged"));
        assert!(
            args.iter()
                .any(|arg| arg.ends_with("bind-propagation=rprivate,bind-nonrecursive"))
        );
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn actual_attachment_requires_exact_source_access_cwd_user_and_no_extra_mounts() -> Result {
    let root = tempfile::tempdir()?;
    for (write, temporary, writable) in [
        (false, false, false),
        (true, false, true),
        (true, true, false),
        (false, true, false),
    ] {
        let project = pinned(root.path(), write, temporary)?;
        let mode = if writable { "rw" } else { "ro" };
        let wrong_mode = if writable { "ro" } else { "rw" };
        let value = serde_json::json!({
            "State":{"Status":"created"},
            "Config": { "WorkingDir": "/project", "User": format!("{PROJECT_ID}:{PROJECT_ID}"), "Timeout":30 },
            "HostConfig": {
                "IDMappings": maps(),
                "Binds":[format!("{}:/project:{mode},rprivate,bind,nosuid,nodev", project.source.display())],
                "GroupAdd":null,
                "RestartPolicy":{"Name":"no","MaximumRetryCount":0}
            },
            "Mounts": [
                {"Type":"bind", "Destination":"/project", "Source":project.source, "RW":writable, "Propagation":"rprivate",
                "Mode":"","Options":["bind","nosuid","nodev"]},
                {"Type":"tmpfs", "Destination":"/tmp"}
            ]
        });
        project.verify(&value, 30_000)?;
        for (pointer, replacement) in [
            ("/State/Status", serde_json::json!("running")),
            ("/Config/Timeout", serde_json::json!(0)),
            ("/Config/WorkingDir", serde_json::json!("/workspace")),
            ("/Config/User", serde_json::json!("0:0")),
            ("/HostConfig/GroupAdd", serde_json::json!(["0"])),
            (
                "/HostConfig/RestartPolicy/Name",
                serde_json::json!("always"),
            ),
            ("/HostConfig/Binds", serde_json::json!([])),
            (
                "/HostConfig/Binds/0",
                serde_json::json!(format!(
                    "{}:/project:{wrong_mode},rprivate,bind,nosuid,nodev",
                    project.source.display()
                )),
            ),
            ("/Mounts/0/Source", serde_json::json!(root.path())),
            ("/Mounts/0/RW", serde_json::json!(!writable)),
            ("/Mounts/0/Propagation", serde_json::json!("shared")),
            ("/Mounts/0/Type", serde_json::json!("volume")),
            ("/Mounts/0/Mode", serde_json::json!("Z")),
            (
                "/Mounts/0/Options",
                serde_json::json!(["rbind", "nosuid", "nodev"]),
            ),
            (
                "/Mounts/0/Options",
                serde_json::json!(["bind", "nosuid", "nodev", "U"]),
            ),
        ] {
            let mut changed = value.clone();
            *changed.pointer_mut(pointer).ok_or("field missing")? = replacement;
            assert!(project.verify(&changed, 30_000).is_err(), "{pointer}");
        }
        let mut changed = value.clone();
        changed.get_mut("Mounts").and_then(serde_json::Value::as_array_mut).ok_or("mounts missing")?
            .push(serde_json::json!({"Type":"bind","Source":"/run/podman/podman.sock","Destination":"/socket","RW":true}));
        assert!(project.verify(&changed, 30_000).is_err());
    }
    Ok(())
}

#[test]
#[ignore = "requires an approved image and disposable rootless Podman namespace"]
fn real_project_descriptor_mount_and_refusals() -> Result {
    use super::super::{
        cleanup_task, run_and_remove_task, run_task, task_arguments, task_identity,
        verify_container,
    };
    use crate::LinuxManagedPlatform;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let image = std::env::var("MILKDRIFT_PROJECT_WORKER_IMAGE")?;
    let helper = std::path::PathBuf::from(std::env::var("MILKDRIFT_PROJECT_PIN_HELPER")?);
    let mut setup = setup(Some(image), false)?;
    setup.ownership = crate::digest(format!("project-fixture-{}", std::process::id()));
    let mut deployment: Deployment = serde_json::from_value(setup.configuration.value().clone())?;
    deployment.recipe.task_timeout_ms = 30_000;
    deployment.volume_prefix = units::volume_prefix(&setup.platform_owner, &setup.ownership);
    deployment.unit = format!("{}g1", deployment.volume_prefix);
    setup.recipe = deployment.recipe.reference()?;
    setup.configuration = BoundedJson::new(serde_json::to_value(&deployment)?)?;
    let root = tempfile::Builder::new()
        .prefix("milkdrift-project-")
        .tempdir_in(
            std::env::var_os("MILKDRIFT_LINUX_EVIDENCE_PARENT")
                .map_or_else(std::env::temp_dir, std::path::PathBuf::from),
        )?
        .keep();
    #[expect(
        clippy::print_stderr,
        reason = "The physical lane retains evidence for review after failure"
    )]
    {
        eprintln!("Project evidence {}", root.display());
    }
    let path = root.join("project");
    std::fs::create_dir(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o750))?;
    let original = path.join("original");
    let edited = path.join("edited");
    std::fs::write(&original, b"original bytes")?;
    std::fs::write(&edited, b"initial")?;
    std::fs::set_permissions(&edited, std::fs::Permissions::from_mode(0o640))?;
    let before = edited.metadata()?;
    let capture = |write| {
        let root = milkdrift_capability_host::capture_native_project_root(&path, write)?;
        let mut project = PinnedProject::capture(root, &deployment, Some(&helper), false)?;
        project.stage()?;
        Result::Ok(project)
    };
    let run = |label: &str, write: bool, argv: &[&str]| -> Result<crate::command::CommandOutput> {
        let project = capture(write)?;
        let name = format!("mdtask-project-{}-{label}", std::process::id());
        let argv = argv.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        let output = run_and_remove_task(
            || {
                run_task(
                    &setup,
                    &name,
                    &argv,
                    Some(&project),
                    None,
                    std::time::Duration::from_secs(30),
                    65_536,
                )
            },
            || cleanup_task(&setup, &name),
        )?
        .output?;
        std::fs::write(
            root.join(format!("{label}.json")),
            serde_json::to_vec_pretty(&serde_json::json!({
                "stdout":String::from_utf8_lossy(&output.stdout),"stderr":String::from_utf8_lossy(&output.stderr),"exit":output.exit_code,
                "write":write,"worker_absent":true
            }))?,
        )?;
        Ok(output)
    };
    let read = run("read", false, &["/usr/bin/cat", "original"])?;
    assert!(read.success, "{}", String::from_utf8_lossy(&read.stderr));
    assert_eq!(read.stdout, b"original bytes");
    let cwd = run("cwd", false, &["/usr/bin/pwd"])?;
    assert_eq!(cwd.stdout, b"/project\n");
    let denied = run("denied", false, &["/usr/bin/cp", "original", "edited"])?;
    assert!(
        !denied.success
            && String::from_utf8_lossy(&denied.stderr).contains("Read-only file system"),
        "{}",
        String::from_utf8_lossy(&denied.stderr)
    );
    assert_eq!(std::fs::read(&edited)?, b"initial");
    let write = run("write", true, &["/usr/bin/cp", "original", "edited"])?;
    assert!(write.success, "{}", String::from_utf8_lossy(&write.stderr));
    let after = edited.metadata()?;
    assert_eq!(
        (after.uid(), after.gid(), after.mode()),
        (before.uid(), before.gid(), before.mode())
    );
    assert_eq!(std::fs::read(&edited)?, b"original bytes");
    for failure in ["wrong-source", "wrong-mapping", "replacement"] {
        let project = capture(true)?;
        let name = format!("mdtask-project-{}-{failure}", std::process::id());
        let mut args = task_arguments(
            &setup,
            &name,
            &["/usr/bin/touch".into(), "must-not-run".into()],
            Some(&project),
        )?;
        if failure == "wrong-source" {
            let mount = args
                .iter_mut()
                .find(|arg| arg.starts_with("type=bind"))
                .ok_or("missing mount")?;
            *mount = mount.replace(
                project.source.to_str().ok_or("missing source")?,
                path.to_str().ok_or("missing root")?,
            );
        } else if failure == "wrong-mapping" {
            let map = args
                .iter_mut()
                .find(|arg| arg.starts_with("--userns="))
                .ok_or("missing user mapping")?;
            *map = format!("--userns=auto:size={}", crate::recipe::PRIVATE_USER_IDS);
        }
        let inspect = || -> Result {
            if LinuxManagedPlatform::inspect("container", &name)?.is_some() {
                return Err("unexpected name collision".into());
            }
            LinuxManagedPlatform::podman(&args)?;
            let value =
                LinuxManagedPlatform::inspect("container", &name)?.ok_or("new task missing")?;
            task_identity(&value, &setup, &name)?;
            std::fs::write(
                root.join(format!("{failure}-inspection.json")),
                serde_json::to_vec_pretty(&serde_json::json!({
                    "mounts":value.get("Mounts"),"binds":value.pointer("/HostConfig/Binds"),
                    "maps":value.pointer("/HostConfig/IDMappings"),"groups":value.pointer("/HostConfig/GroupAdd"),
                    "restart":value.pointer("/HostConfig/RestartPolicy"),"timeout":value.pointer("/HostConfig/Timeout"),
                    "command_timeout":value.pointer("/Config/Timeout"),"lifetime":value.get("Timeout"),
                    "user":value.pointer("/Config/User"),"cwd":value.pointer("/Config/WorkingDir"),
                    "network":value.pointer("/HostConfig/NetworkMode"),"devices":value.pointer("/HostConfig/Devices"),
                    "status":value.pointer("/State/Status"),"image":value.get("Image"),"id":value.get("Id"),
                    "args":value.get("Args"),"path":value.get("Path"),
                }))?,
            )?;
            if failure == "replacement" {
                std::fs::rename(&path, root.join("original-project"))?;
                std::fs::create_dir(&path)?;
            }
            let error = verify_container(&value, &setup, true, Some(&project))
                .err()
                .ok_or("wrong physical setup accepted")?;
            std::fs::write(root.join(format!("{failure}.txt")), error.to_string())?;
            let expected = match failure {
                "wrong-source" => "mount",
                "wrong-mapping" => "mappings",
                _ => "changed",
            };
            if !error.to_string().contains(expected) {
                return Err(error.into());
            }
            Ok(())
        };
        let observed = inspect();
        cleanup_task(&setup, &name)?;
        observed?;
        assert!(!path.join("must-not-run").exists());
    }
    assert_eq!(
        std::fs::read(root.join("original-project/edited"))?,
        b"original bytes"
    );
    Ok(())
}
