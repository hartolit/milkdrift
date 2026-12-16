# 05 · Settle a late measurement without executing it again

**Proposed owner** · Capability-host and peer maintainer after [04](04-steering.md).

Use the [packet rules](README.md#rules-for-each-prompt), [implementation](../../practices/implementation.md),
[documentation](../../practices/documentation.md) and [cohesive review](../../practices/cohesive-review.md).

Start at `adapters/peer-http/src/{remote,client}.rs`, `crates/peer-protocol/src/execution.rs`,
`crates/capability-host/src/{serving,registry/execution,managed,native_paths}.rs`,
`crates/runtime/src/tasks/{effects,account,duration}.rs`, workflow and peer persistence, redb
artifact publication and daemon task controls. Preserve the independent
[host](../../../decisions/0038-independent-host-execution.md) and
[managed](../../../decisions/0039-managed-resource-ownership.md) owners.

Before staging inputs or calling the peer, require runtime acknowledgement of the exact host,
generation, invocation, caller, peer key and request digest binding the original deadline.
Do not regenerate that digest from a later clock. Recover through peer 1.6 authenticated lookup by
request, validate the digest and read hot observations or archived summary. Remove dependence on
the process-local observation map for post-restart recovery. Never call submit to learn whether
an operation ran. A racing miss, uncertainty summary, denied or unreachable host leaves the hold.
Use finite due retries and then an actionable wait.

Expose the same scoped reconciliation through daemon, CLI, JSON and Svelte. Record evidence with
the old operation, validate sequence and artifacts, deduplicate repeats, flag conflicting proof
and append a resolution without replacing prior uncertainty. Late M can settle and release only
its proven reservations. It cannot satisfy the redirected comparison, activate discarded work
or revive a proposal. Treat absent content separately from terminal status. Physical release
still requires the appropriate host or resource owner. A user can abandon planning with visible
unresolved effects. No generic force-success or force-release. For pre-upgrade calls missing a
verifiable binding, preserve uncertainty and require separately verified evidence. Keep independent
direct invocation recovery intact.

Run peer protocol, peer_service, two_daemon_peer, capability-host, redb-store, durable_runtime
and client suites. Reproduce disconnect before receipt, crash after acceptance, expired deadline,
archived success and archived uncertainty, changed digest, duplicate and foreign proofs, missing
artifact and cancel acknowledgement. Test late proof after budget exhaustion. Keep an overlapping
writer blocked while independent calibration proceeds. Stop unless the authorized positive case
settles once with no second external invocation and every ambiguous case stays honest.
