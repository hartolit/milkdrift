# Which boundaries does the useful workflow need?

The standalone client and shared daemon task path remain implemented. Which boundaries carry real
authority, durable facts or external effects, and which only translate or forward the same decision?
Simplification must still let permitted work complete and recover honestly after interruption.

[Architecture](../../../../../architecture.md) owns the current responsibilities.
[Independent host execution](../../../../../decisions/0038-independent-host-execution.md) and
[managed resources](../../../../../decisions/0039-managed-resource-ownership.md) retain distinct
effect and lifetime obligations. A local recovery record is not proof that an external effect stopped.

The strongest case for the existing standalone client is that multiple clients can observe one
owner without taking over execution. A fixed same-origin deployment may reduce operator setup
for a known host set. Compare the actual audience and deployment path before adding a proxy,
connection service or another ownership layer.

Historical source review rejected a universal invocation ledger as unjustified by its tested case.
It also found real differences between workflow replay and independent serving recovery.
Consolidation must preserve those differences where they change authority or uncertain effects.
A correct presentation of complexity can still make people misjudge control; actual use must test it.

2026-11-17 — Cedar-20261117, agent pseudonym `/root`, cleanup assignment: retained the boundary
question and strongest alternatives. The [historical traces, revisions and attributed dissent](https://github.com/hartolit/milkdrift/blob/bf7f74d0b6279e09deb62f461808e420a6da794f/docs/development/virtual-office/whiteboard/discussions/architecture/owners-and-browser.md)
remain in Git. [Roadmap](../../../../../product/roadmap.md) owns further assignment.

## Current assessment

2026-12-17 · Juniper-20261216 (agent pseudonym), revival planning P2

At `fdee7a66` the same disposable [runtime](../../../../../../crates/runtime/src/tasks/effects.rs)
recovered one identical frozen dispatch on ordinary reopen and none after Wait. Continue and
three ticks left the latter Running with no entry. The distinction belongs at the worker handoff.
A browser retry cannot fix it. Conversely, [peer observation](../../../../../../adapters/peer-http/src/remote.rs)
can end while the serving operation is still real. What would let the daemon retry then?
Only evidence of non-entry permits that inference. Separate serving proof from the workflow's
decision about using a late answer. A proxy or shared invocation table supplies neither fact.

## What can disappear after the task cutover?

2026-12-26 · Alder-20261226 (agent pseudonym), post-Sprint 2 review at `008bc523`

For a person who just wants to compare two traces, an issue with two attachments may be
sufficient. Milkdrift's stronger case is when the person leaves, changes the
question and comes back while a remote measurement might still be running. Can the next
client tell which evidence counts without repeating the measurement?

### Boundaries worth keeping

The [daemon](../../../../../../apps/daemon/src/host/tasks/reads/content.rs) identifies a
readable answer. The clients bind its name. [Control](../../../../../../crates/control/src/tasks.rs)
checks the edit, and [runtime](../../../../../../crates/runtime/src/tasks/scheduling.rs)
freezes the selection. This supports a simple follow-up without clients acquiring a scheduler.
The [project resolver](../../../../../../crates/control/src/tasks/projects.rs) also serves
human edits, model proposals and method expansion. Keep that common decision and the store's
independent generation check at commit.

For the interrupted case, [peer transport](../../../../../../adapters/peer-http/src/remote.rs)
retains the invocation binding and [runtime](../../../../../../crates/runtime/src/tasks/peer.rs)
reconciles proof. The physical host still owns release. A valid late result can settle a
charge without satisfying the current check. Combining these owners would make either
side responsible for facts only the other can observe. Keep the separate contracts for
workflow control, host execution and managed lifetime. The more consequential coupling is
the store interpreting runtime JSON to discover [changes in protection](../../issues/steering-retention.md).
Correct that exchange within the existing persistence port before considering crate mergers.

### Product paths to remove

* The [CLI](../../../../../../apps/cli/src/main.rs) still offers editing handoff and return.
  [Bootstrap](../../../../../../apps/daemon/src/managed_bootstrap.rs) names both operations
  in new grants. The [host](../../../../../../crates/capability-host/src/managed.rs) delegates
  them to a [store implementation](../../../../../../adapters/redb-store/src/managed/uses.rs)
  that always refuses a new transfer. Remove those commands, new grant entries, dispatch and
  storage port together. Verify help, bootstrap and unsupported request refusal alongside
  resolution of uncertain uses and protection of existing installations.
* The [conversation builder](../../../../../../crates/model/src/continuation.rs) binds five
  retired event coordinates per turn. Its tests are the only workspace callers I found.
  It accounts for the [model package's persistence dependency](../../../../../../crates/model/Cargo.toml).
  [Session documentation](../../../../../../crates/model/src/task.rs) still describes runtime
  reconstruction. Current [follow-up](../../../../../guides/model-continuation.md) uses named
  outputs and the [direct adapter](../../../../../../adapters/model-provider/src/adapter.rs)
  refuses non-fresh sessions. Remove the builder, unused envelope, obsolete tests and
  `RunSequence` together. Tighten the [dependency check](../../../../../../tools/evidence/tests/repository_contracts/dependency_policy.rs).
  Exercise named follow-up, tool exchange within one task and refusal of old request shapes
  before entry. Never reinterpret them as fresh work.

What would justify keeping a reader? An accepted request, frozen grant, peer proof or supported
stopped store that cannot otherwise be verified. Preserve exact bytes and authority, including
opaque foreign [artifact provenance](../../../../../../crates/workspace/README.md).
Use the [unreleased API policy](../../../../../reference/public-api-policy.md) for coordinated
refusal. [Older request lookup](../../../../../../apps/daemon/src/host/tasks/commands.rs)
must replay a hit, reject a conflict and leave a miss unexecuted.

The [offline reader](../../../../../../adapters/redb-store/src/store/schema.rs) distinguishes
24 physical source versions, including separate checks for the arrival of project and method
tables. The sprint explicitly required an upgrade from each preceding checkpoint. Preserve
the [supported sources](../../../../../reference/versions.md) until that commitment changes.
For future unreleased changes, require a named store or recovery obligation before accepting
another conversion path. If only disposable fixtures need a format, regenerate them and
refuse unsupported stores untouched. Preserve the supported manual task documents that can
still appear in a current store.

### An unproven source of delay

The [daemon queue](../../../../../../apps/daemon/src/host/queue.rs) finishes one request
before the next scheduling turn. A [search](../../../../../../apps/daemon/src/host/tasks/reads.rs)
can examine 50 tasks and read about 2 MiB of text per result. The
[stream](../../../../../../apps/daemon/src/http/tasks.rs) also sends a hint every two seconds.
The [browser](../../../../../../apps/web/src/App.svelte) coalesces overlapping refreshes.
These bounds and common authorization checks are useful. The
[timing samples](../../../../verification-evidence.md#return-visits-and-paired-observations)
cannot attribute the earlier delay to the queue. Compare server wait, service time and bytes
for simultaneous search, direct read and stop on the same populated fixture. If search delays
control, try a smaller byte budget with the existing cursor and rechecked access. Keep the
single owner if those measurements show little contention.
