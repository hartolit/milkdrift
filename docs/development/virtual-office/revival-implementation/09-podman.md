# 09 · Use a project in a qualified Podman worker

**Proposed owner** · Managed Linux maintainer after [08](08-method.md), with an explicitly
available disposable Linux host, rootless Podman and approved local image. Missing access
keeps this qualification open.

Use the [packet rules](README.md#rules-for-each-prompt), [implementation](../../practices/implementation.md),
[documentation](../../practices/documentation.md) and [cohesive review](../../practices/cohesive-review.md).

Follow `adapters/managed-linux/src/{worker,platform,service}.rs`,
`crates/capability-host/src/{managed,registry/execution,native_paths}.rs`, managed and native
redb guards, project resolution from 07, method activation from 08 and daemon/CLI/Svelte
environment choices. Compare the descriptor pinning and actual mount tests in `bbae7a6f`
with the current [managed owner](../../../decisions/0039-managed-resource-ownership.md).

Add a distinct explicit project attachment to a configured, bounded worker. Use a pinned
directory, canonical shared claims, matching read or write mode and cwd at `/project`.
Verify the realized mount source and set, propagation, user and group mappings, identity,
generation and lifetime before execution. Refuse mismatches and unsupported hosts with useful
diagnostics. Retain claims on ambiguous stop. Show effective access on the task, expansion
and result. Preserve existing owned-volume installations, their exact generations, mounts,
cleanup and independent administration. Existing records imply no attachment. Retire any
temporary permissive mount paths. Never use recursive ownership change on user files,
automatic relabel, an engine socket, privileged fallback, live resources or generic lifecycle
actions as bounded tasks.

Run managed-linux lifecycle, linux_mechanism, protected_verification, recipe, capability-host,
native_path_claims, application_state and affected client checks. Use the real disposable
[managed evidence lane](../../verification-evidence.md#managed-linux-installations). Verify a
read, a permitted write with preserved ownership and permissions, denied writes, root replacement,
wrong mount, incompatible user mapping, a host writer contending with a worker, interrupted
cleanup and recovery. Remove or replace the test environment and collect eligible history.
Check original and edited project files survive. Stop on any unverified protection. A mock
mount inspection cannot establish physical qualification.
