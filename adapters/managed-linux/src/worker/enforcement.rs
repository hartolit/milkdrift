//! Check actual container restrictions before accepting a managed start.
use crate::platform_error;
use milkdrift_capability_host::managed::ManagedError;
use std::collections::BTreeSet;

// Shared observed kernel contract for worker, model and protected application containers.
pub(crate) fn verify_limits<'a>(
    value: &'a serde_json::Value,
    limits: &crate::ContainerLimits,
) -> Result<&'a serde_json::Value, ManagedError> {
    let host = verify_enforcement(value, limits)?;
    if !private_id_mappings(host.get("IDMappings")) {
        return Err(platform_error(
            "container lacks the approved subordinate ID mappings",
        ));
    }
    Ok(host)
}

pub(super) fn verify_enforcement<'a>(
    value: &'a serde_json::Value,
    limits: &crate::ContainerLimits,
) -> Result<&'a serde_json::Value, ManagedError> {
    let host = value
        .get("HostConfig")
        .ok_or_else(|| platform_error("container enforcement inspection missing"))?;
    let temporary = host.get("Tmpfs").and_then(|v| v.as_object());
    let options = temporary
        .and_then(|v| v.get("/tmp"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .split(',')
        .collect::<BTreeSet<_>>();
    let size = format!("size={}", limits.temporary_bytes);
    if temporary.is_none_or(|v| v.len() != 1)
        || !["rw", "nodev", "nosuid", size.as_str()]
            .into_iter()
            .all(|v| options.contains(v))
    {
        return Err(platform_error(
            "actual temporary filesystem differs from its independent configured limit",
        ));
    }
    let has_no_new_privileges = host
        .get("SecurityOpt")
        .and_then(|v| v.as_array())
        .is_some_and(|a| {
            let mut settings = a
                .iter()
                .filter_map(|v| v.as_str())
                .filter(|s| s.starts_with("no-new-privileges"));
            matches!(
                settings.next(),
                Some("no-new-privileges" | "no-new-privileges=true")
            ) && settings.next().is_none()
        });
    if host.get("Privileged").and_then(|v| v.as_bool()) != Some(false)
        || host.get("ReadonlyRootfs").and_then(|v| v.as_bool()) != Some(true)
        || host.get("Memory").and_then(|v| v.as_u64()) != Some(limits.memory_bytes)
        || host.get("PidsLimit").and_then(|v| v.as_u64()) != Some(u64::from(limits.pids))
        || host
            .get("CpuQuota")
            .and_then(|v| v.as_u64())
            .zip(host.get("CpuPeriod").and_then(|v| v.as_u64()))
            .is_none_or(|(quota, period)| {
                quota == 0
                    || period == 0
                    || u128::from(quota) * 100
                        != u128::from(period) * u128::from(limits.cpu_percent)
            })
        || !has_no_new_privileges
        || host
            .get("NetworkMode")
            .and_then(|v| v.as_str())
            .is_none_or(|n| n == "host")
    {
        return Err(platform_error(
            "actual container namespace/resource enforcement differs from approved profile",
        ));
    }
    // Podman serializes an empty capability set as either null or []; absence is not evidence.
    if host.get("MemorySwap").and_then(|v| v.as_u64()) != Some(limits.memory_bytes)
        || !value
            .get("EffectiveCaps")
            .is_some_and(|v| v.is_null() || v.as_array().is_some_and(Vec::is_empty))
    {
        return Err(platform_error(
            "actual swap or effective capabilities differ from the protected profile",
        ));
    }
    Ok(host)
}

pub(super) fn private_id_mappings(value: Option<&serde_json::Value>) -> bool {
    // Inspect reports mappings in the rootless parent namespace. Offset zero is the manager's
    // identity; every container ID must instead map into subordinate IDs. UsernsMode is empty
    // in Podman 6 even for --userns=auto, so verify the realized maps rather than that hint.
    ["UidMap", "GidMap"].into_iter().all(|key| {
        value
            .and_then(|v| v.get(key))
            .and_then(|v| v.as_array())
            .is_some_and(|ranges| {
                let mut next = 0_u64;
                !ranges.is_empty()
                    && ranges.iter().all(|range| {
                        let Some(range) = range.as_str() else {
                            return false;
                        };
                        let parts: Vec<_> = range.split(':').map(str::parse::<u64>).collect();
                        let [Ok(container), Ok(host), Ok(size)] = parts.as_slice() else {
                            return false;
                        };
                        if *container != next
                            || *host == 0
                            || *size == 0
                            || host.checked_add(*size).is_none()
                        {
                            return false;
                        }
                        let Some(end) = next.checked_add(*size) else {
                            return false;
                        };
                        next = end;
                        true
                    })
                    && next >= crate::recipe::PRIVATE_USER_IDS
            })
    })
}
