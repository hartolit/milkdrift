# milkdrift-persistence

[`MethodStore`](src/method.rs) reads the bounded source library and waiting
uses under one revision. Only a workflow commit can consume a use. It retains
the selected sources and the mapping to real tasks alongside the receipt.
A later library edit cannot change those facts.

`ProjectStore` owns registration changes, workflow associations and their command
receipts. A workflow commit checks the project generation in the same transaction
as its tasks and receipt. Native claims retain a separate identity for each
configured writer so a model cannot use that claim as file permission.

This package defines the facts that must be saved together so accepted work survives reopening.
[Runtime](../runtime/README.md) owns task meaning and legal state changes; storage adapters implement
these synchronous ports without scheduling tasks or interpreting model output.

## Accept work and recover its reply

Ordinary daemon tasks use [`WorkflowStore`](src/task.rs). Runtime supplies the workflow metadata,
the task rows it changed and the ordered supplied input bindings. A task read assembles
its retained definitions, frozen start, observations and result. The redb writer can
append to that history while updating live fields such as the execution clock.
A compare-and-swap commit saves the changes with capacity reservations and the exact
actor-scoped request receipt. The same transaction updates a compact, separately readable
header. Discovery can page through titles and counts without decoding task history. Workers
select due workflows from a separate ordered index. The transaction that
changes activity also replaces its wake times and updates the global count
of occupied starts. Recovery uses stable identities to visit open attempts
and pending releases even if their timestamps change during recovery. Runtime's work index selects open clocks
and candidates within that generation. During scheduling, pass the same
[`SchedulingBudget`](src/task/scheduling.rs) to each read in the turn.
An exhausted budget leaves the next row unread. Never substitute a
missing task, an empty input or a completed page for that outcome.
Only runtime can decide whether work may proceed. Typed entry and managed-execution facts let storage enforce artifact
provenance and resource holds in the same transaction. The workflow lists only
open entries and unsettled managed selections. When closing an entry, include
the task's settlement in the same commit. Storage keeps the invocation proof
and releases its remaining output credit.

When checking an older work index, `WorkflowIndexUpgrade` identifies the
planners that must wait for individual review. Apply those holds with the
replacement index so a restart cannot admit a suggestion using an old grant.
Install any reconstructed operation comparisons in the same transaction.
The [review reader](src/task/review.rs) identifies which tasks a current
decision still protects. Compare both generations to recheck settlements
when their last protection disappears.

`WorkflowReader` supplies task pages, input values, closed proposals and exact receipts to a verifier
of a reopened copy. It has no operation to change that copy or schedule work.
[Active charges](src/task/load.rs) protect the unfinished work of all
workflows sharing a store. Combine a workflow's charge with its outstanding
executor releases. Replace the previous contribution before checking
growth against the current limits. This lets a stop or cleanup proceed
after an operator lowers a limit. Keep retained history and command
receipts in their separate accounts.

`WorkflowStorageManagement` changes shared storage independently of any
workflow. Retain the exact canonical request and approval for that actor,
installation and key. Check replay before the generation or proposed limits.
Publish the increased limits only if the next approval can still fit. Count
its protected slot in `WorkflowStorageUsage::reserved_receipts`.

The workflow keeps the address of the latest supplied value for each name. Use
`workflow_inputs` with the selected generation to get those values. If an edit wins
the race, discard the partial read and select the workflow again. The address identifies
an accepted binding or an observation on an offline copy. A cutover observation cannot
tell a reader which earlier command supplied that value.

Receipt lookup requires the authenticated actor and original request key. Identical canonical bytes
return the saved result before stale-generation or capacity checks; changed bytes conflict. An I/O
error may arrive after commit. Read the receipt or redeliver the exact request to discover acceptance;
an error alone does not establish rollback or prove that an external action did not occur.

Use `workflow_dependents` to find tasks referring to a producer, a supplied name
or an artifact. `workflow_deadlines` orders leases and settlements separately.
Both require the observed generation. Retain the last time and identity together
when continuing a time query, because several tasks can settle at once.

Use `workflow_artifact_budget` to check the immutable workspace at the
workflow generation selected for a start. Initialize that workspace with
the start if necessary. Later policies can change the number of tasks
without changing the workspace. Invocation outputs require their own
ceiling even after settlement.

Each accepted task reserves its remaining document and index growth, output allowance and mandatory stop
receipt. A planner also reserves one dismissal receipt. A standalone stop
or dismissal binds its target to one actor and retry key. An ordinary batch
must fit before it releases any control slots. History and accepted
keys are never evicted to admit new work. The storage usage query exposes the same counters used by
admission, including pending artifact writes and retained content bytes.

Discovery uses bounded pages and requires no previously retained workflow ID. The public boundary
filters those pages against current grants. Storage cursors and recorded actor identities do not
grant access, and corruption remains an error rather than an empty result.

A closed corrective root has a stored count even if no task failed.
Apply `WorkflowCommit::lineage_changes` with the task rows. Resolve only
the roots selected for the edit through `workflow_closed_lineage`. A
stale generation or missing proof must refuse the read.

Return the pending count from `workflow_pending_releases` at the
requested generation. A release acknowledgement updates the count
without changing that generation. Report a stale generation even if the
new count is zero.

## Select the durable owner

| Operation | Contract and consequence |
| --- | --- |
| Accept or change ordinary work | [`WorkflowStore`](src/task.rs) saves one generation and its exact command result atomically. |
| Name the daemon | [`DaemonMetadataStore`](src/daemon.rs) binds one shared display name to the installation, with guarded changes and exact actor-scoped replay. A startup seed never overwrites an accepted rename. |
| Publish or read artifact content | [`ArtifactStore`](src/artifact.rs) owns resumable chunks, verified publication, accounting and bounded reads. Content integrity and read authorization are separate requirements. |
| Hold a native directory | [`NativePathClaimStore`](src/native_paths.rs) atomically claims complete physical path sets; equal or nested writers conflict, while readers may share. |
| Protect a managed installation | [Managed resource ports](src/managed.rs) preserve frozen descriptor bindings, active uses, physical fences, independent evaluation evidence and update/removal guards. |
| Save remote acceptance and worker ownership | [`PeerExecutionStore`](src/peer.rs) retains canonical requests, claims, observations and compact terminal dispositions independently of any originating workflow. |
| Retain security audit | [`SecurityAuditStore`](src/security.rs) preserves a bounded ordered window with monotonic sequence identities. |
| Remember observed time | [`ClockWatermarkStore`](src/clock.rs) compares observations against durable high-water evidence; a rejected rollback cannot be used as current time. |
| Inspect storage | [`StorageAdmin`](src/admin.rs) exposes schema, sampled health and resumable integrity scans. A health sample is not a full historical scan. |

Retain an integrity cursor intact between pages. Its opaque position can occupy
[`MAX_INTEGRITY_SCAN_CURSOR_KEY_BYTES`](src/admin.rs) bytes because a command receipt
can include both a full actor identity and a full command key. Truncating the position
can lose the distinction between adjacent acceptances.

Native claims do not expire on elapsed time or restart. The host captures canonical physical roots;
runtime releases claims only after durable settlement. An uncertain writer continues to block
conflicting work. Managed holds likewise distinguish physical stop evidence from a workflow's logical
outcome; neither a cancellation request nor an uncertain outcome proves that a process stopped.

Artifact publication saves its intent before accepting chunks and verifies content before exposing a
committed reference. Task artifacts require the owning workflow's durable entry proof. Cumulative
output ceilings cover committed and pending output, while global capacity includes unrelated uploads
and retained content. Aborting a publication releases its reservation without manufacturing a result.

Peer tombstones retain acceptance and final disposition while eligible detailed observations retire.
Audit may evict its oldest rows. Artifact cleanup follows independent ownership and retention checks.
These mechanisms do not remove accepted ordinary task history or request identities.

For settled task detail, [the workflow port](src/task.rs) keeps the
selected task, cutoff and proposed replacement in one guarded operation.
A stale generation requires a new read. A deferred candidate keeps its
original detail. A successful write keeps the task identity occupied and
the exact receipt available. Only full verification needs to read all
compact pages.

[`WorkflowRetentionManagement`](src/retention.rs) serializes an operator's
decision with collection. It preserves the exact request and charges
ordinary receipts. This keeps the capacity increase reservation available
when the next policy change cannot fit.

## Verify a change

Run `cargo test -p milkdrift-persistence --all-features` for contract checks and the
[redb suite](../../adapters/redb-store/README.md) for durable implementation obligations.
The [development workflow](../../docs/development/workflow.md) owns focused commands and required gates.
Failure/reopen tests establish tested software boundaries, not filesystem power-loss behavior or
exactly-once external effects.
