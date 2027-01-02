use super::enforcement::private_id_mappings;

#[test]
fn temporary_results_explain_output_lifetime_within_the_original_bound()
-> Result<(), Box<dyn std::error::Error>> {
    let result = super::result_document("\0", "\n", false, Some(i32::MIN), true);
    assert_eq!(result.get("stdout"), Some(&serde_json::json!("\0")));
    assert_eq!(result.get("stderr"), Some(&serde_json::json!("\n")));
    assert!(
        result
            .get("mutable_tooling")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|text| text.contains("No files copied back"))
    );
    let overhead = super::result_document("", "", false, Some(i32::MIN), true);
    assert!(
        u64::try_from(serde_json::to_vec(&overhead)?.len())? <= super::output_artifact_limit(0)?
    );
    Ok(())
}

#[test]
fn worker_duration_reserves_task_and_every_cleanup_helper_without_overflow() {
    assert_eq!(super::execution_duration_ms(1_000, false), Some(692_240));
    assert_eq!(super::execution_duration_ms(1_000, true), Some(738_255));
    assert_eq!(super::execution_duration_ms(u64::MAX, false), None);
    assert_eq!(super::execution_duration_ms(u64::MAX, true), None);
}

#[test]
fn failed_creator_registration_leaves_both_ownership_views_unchanged()
-> Result<(), Box<dyn std::error::Error>> {
    use std::sync::{Arc, Mutex, atomic::AtomicBool};
    let platform = Mutex::new(std::collections::BTreeMap::new());
    let adapter = Mutex::new(std::collections::BTreeSet::new());
    let poisoned = std::panic::catch_unwind(|| {
        let _guard = adapter.lock();
        #[expect(
            clippy::panic,
            reason = "Inject lock poisoning before creator registration to prove no partial publication"
        )]
        {
            panic!("injected adapter lock failure");
        }
    });
    assert!(poisoned.is_err());
    assert!(
        super::register_creator(
            &platform,
            &adapter,
            "owned",
            Arc::new(AtomicBool::new(false))
        )
        .is_err()
    );
    assert!(
        platform
            .lock()
            .map_err(|_| "platform lock poisoned")?
            .is_empty()
    );
    assert!(adapter.lock().unwrap_or_else(|e| e.into_inner()).is_empty());
    Ok(())
}

#[test]
fn task_cleanup_runs_once_after_failure_or_panic_and_requires_absence()
-> Result<(), Box<dyn std::error::Error>> {
    use std::cell::Cell;
    for panic in [false, true] {
        for removed in [false, true] {
            let removals = Cell::new(0);
            let result = super::run_and_remove_task(
                || {
                    if panic {
                        #[expect(
                            clippy::panic,
                            reason = "Inject observation unwinding at the task owner to verify cleanup still runs"
                        )]
                        {
                            panic!("injected task observation failure");
                        }
                    }
                    Err(crate::platform_error("injected task failure"))
                },
                || {
                    removals.set(removals.get() + 1);
                    if removed {
                        Ok(())
                    } else {
                        Err(crate::platform_error("injected removal failure"))
                    }
                },
            );
            assert_eq!(removals.get(), 1);
            let original = if panic {
                "worker observation panicked"
            } else {
                "injected task failure"
            };
            match result {
                Ok(stopped) => {
                    assert!(removed);
                    assert!(
                        stopped
                            .output
                            .is_err_and(|error| error.to_string().contains(original))
                    );
                }
                Err(error) => {
                    assert!(!removed);
                    assert!(error.to_string().contains("injected removal failure"));
                    assert!(error.to_string().contains(original));
                }
            }
        }
    }
    Ok(())
}

fn inspected_limits() -> (crate::ContainerLimits, serde_json::Value) {
    let limits = crate::ContainerLimits {
        memory_bytes: 268_435_456,
        cpu_percent: 100,
        pids: 64,
        temporary_bytes: 16_777_216,
    };
    let value = serde_json::json!({
        "EffectiveCaps": [],
        "HostConfig": {
            "Privileged": false,
            "ReadonlyRootfs": true,
            "Memory": limits.memory_bytes,
            "MemorySwap": limits.memory_bytes,
            "PidsLimit": limits.pids,
            "CpuQuota": 100_000,
            "CpuPeriod": 100_000,
            "NetworkMode": "none",
            "SecurityOpt": ["no-new-privileges"],
            "Tmpfs": {"/tmp": format!("rw,nodev,nosuid,size={}", limits.temporary_bytes)},
            "IDMappings": {"UidMap": ["0:1:65536"], "GidMap": ["0:1:65536"]}
        }
    });
    (limits, value)
}

#[test]
fn observed_cpu_limits_require_a_positive_exact_ratio() -> Result<(), Box<dyn std::error::Error>> {
    let (limits, value) = inspected_limits();
    assert!(super::verify_limits(&value, &limits).is_ok());
    for (quota, period) in [(0, 0), (0, 100_000), (100_000, 0), (u64::MAX, u64::MAX / 2)] {
        let mut changed = value.clone();
        *changed
            .pointer_mut("/HostConfig/CpuQuota")
            .ok_or("quota absent")? = quota.into();
        *changed
            .pointer_mut("/HostConfig/CpuPeriod")
            .ok_or("period absent")? = period.into();
        assert!(
            super::verify_limits(&changed, &limits).is_err(),
            "unverified CPU enforcement: quota={quota}, period={period}"
        );
    }
    Ok(())
}

#[test]
fn observed_privilege_restriction_must_be_explicitly_enabled()
-> Result<(), Box<dyn std::error::Error>> {
    let (limits, mut value) = inspected_limits();
    for enabled in ["no-new-privileges", "no-new-privileges=true"] {
        *value
            .pointer_mut("/HostConfig/SecurityOpt")
            .ok_or("security options absent")? = serde_json::json!([enabled]);
        assert!(super::verify_limits(&value, &limits).is_ok());
    }
    for options in [
        serde_json::json!([]),
        serde_json::json!(["no-new-privileges=false"]),
        serde_json::json!(["no-new-privileges-unknown"]),
        serde_json::json!(["no-new-privileges", "no-new-privileges=false"]),
    ] {
        *value
            .pointer_mut("/HostConfig/SecurityOpt")
            .ok_or("security options absent")? = options;
        assert!(super::verify_limits(&value, &limits).is_err());
    }
    Ok(())
}

#[test]
fn task_commands_require_the_inspected_identity_and_owned_generation()
-> Result<(), Box<dyn std::error::Error>> {
    let setup = milkdrift_persistence::managed::ApprovedSetup {
        protection: None,
        recipe: crate::LinuxRecipe::from_json(include_bytes!(
            "../../tests/fixtures/owned-recipe-v2.json"
        ))?
        .reference()?,
        mechanism: "linux-quadlet-v4".to_owned(),
        configuration: milkdrift_capability::BoundedJson::new(serde_json::json!({}))?,
        platform_owner: "test-platform".to_owned(),
        ownership: crate::digest("test-task-owner"),
        resources: Vec::new(),
        capabilities: Vec::new(),
    };
    let id = "a".repeat(64);
    let name = "mdtask-owned";
    let value = serde_json::json!({
        "Id": id, "Name": name, "Config": {"Labels": {
            "org.milkdrift.owner": setup.ownership,
            "org.milkdrift.platform": setup.platform_owner,
            "org.milkdrift.recipe": setup.recipe.digest
        }}
    });
    assert_eq!(super::task_identity(&value, &setup, name)?, id);
    assert!(super::task_identity(&value, &setup, "mdtask-other").is_err());
    for invalid in ["", "--all", "short-id", &"z".repeat(64)] {
        let mut changed = value.clone();
        *changed.get_mut("Id").ok_or("id absent")? = invalid.into();
        assert!(super::task_identity(&changed, &setup, name).is_err());
    }
    for key in [
        "org.milkdrift.owner",
        "org.milkdrift.platform",
        "org.milkdrift.recipe",
    ] {
        let mut changed = value.clone();
        *changed
            .pointer_mut("/Config/Labels")
            .and_then(|v| v.get_mut(key))
            .ok_or("label absent")? = "foreign".into();
        assert!(super::task_identity(&changed, &setup, name).is_err());
    }
    Ok(())
}

#[test]
fn realized_user_maps_exclude_the_manager_identity() -> Result<(), Box<dyn std::error::Error>> {
    for offset in [1, 65537] {
        assert!(private_id_mappings(Some(&serde_json::json!({
            "UidMap":[format!("0:{offset}:65536")], "GidMap":[format!("0:{offset}:65536")]
        }))));
    }
    for invalid in [
        "0:0:65536",
        "0:1:65535",
        "1:1:65536",
        "0:1:0",
        "bad",
        "0:18446744073709551615:65536",
    ] {
        for key in ["UidMap", "GidMap"] {
            let mut maps = serde_json::json!({"UidMap":["0:1:65536"],"GidMap":["0:1:65536"]});
            *maps.get_mut(key).ok_or("user map absent")? = serde_json::json!([invalid]);
            assert!(!private_id_mappings(Some(&maps)), "{key}: {invalid}");
        }
    }
    assert!(!private_id_mappings(None));
    assert!(!private_id_mappings(Some(&serde_json::json!({}))));
    Ok(())
}

#[test]
fn encoded_output_bound_covers_escaping_replacement_and_extreme_exit_codes()
-> Result<(), Box<dyn std::error::Error>> {
    let stdout = [0, 1, b'"', b'\\', 255];
    let stderr = [254, 0];
    let document = super::result_document(
        &String::from_utf8_lossy(&stdout),
        &String::from_utf8_lossy(&stderr),
        false,
        Some(i32::MIN),
        false,
    );
    let bound = super::output_artifact_limit((stdout.len() + stderr.len()) as u64)?;
    assert!(serde_json::to_vec(&document)?.len() as u64 <= bound);
    assert!(super::output_artifact_limit(u64::MAX).is_err());
    Ok(())
}
