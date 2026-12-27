# milkdrift-redb-store

This adapter implements Milkdrift's [persistence contracts](../../crates/persistence/README.md) with
one redb database and owned artifact directories. Runtime decides what task transitions mean; this
package makes accepted snapshots, receipts, resource holds and artifacts durable.

Online open checks [current format markers](../../docs/reference/versions.md) on a private
copy before redb housekeeping can change an existing database. Use a fresh private directory
for development. Keep earlier generations with their matching executable.

An existing database must have exactly one hard link. Otherwise the same
database could open under a second root without its inspection marker.
The store also checks this on opened artifacts, including uploads resumed
from a temporary file. Offline copy and verification make the same check
for execution files. Keep the data root private while these operations run.

`offline::LegacyCopy::stage` locks the stopped source and copies it to a new directory
under a private parent. Only that guarded copy may acquire the two daemon metadata tables.
The source stays locked for the lifetime of the handle. Unexpected tables, partial adoption,
invalid accounting and incompatible formats refuse staging. A staged copy cannot run.
The tests compare source bytes and modification time across software failures. They do
not establish power-loss durability.

The [offline check](../../docs/operations/daemon.md) writes one historical workflow per
transaction on a disposable copy. It compares current rows with the runtime projection,
checks historical balances and verifies that receipts retain their exact bytes. It commits
the new counters and markers together, then reopens the guarded copy for integrity and
artifact checks. It compares a digest of the unchanged tables and metadata with the
staged generation. Rechecking the file inventory catches changes to temporary output
and unfinished execution files that have no published artifact. The runtime verifier
receives a read-only view of that copy. The scan
must reach the original workflow count in identity order while the source stays locked.
An interrupted rehearsal has no serving owner and must start over.

For a [resumable cutover](../../docs/operations/daemon.md#convert-a-stopped-task-store),
use `LegacyCopy::convert_tasks` with `ConversionOperation::Prepare`. A fresh
reference copy keeps the original rows available while each transaction
records a verified workflow and its running balance. The temporary tables
disappear when the current format commits. A separate seal lets a retry
check the result even after that commit. Activation requires the two
reported database fingerprints and both file locks. It fences the original
root permanently before releasing the new one.

Runtime identifies the planners whose replies require review. Physical 25
adds the hold as part of the task split. Physical 26 already records
some holds and ordered input changes. Its conversion checks all those rows,
including superseded values, and preserves their original addresses.
Physical 27 also has separate immutable task records. The check leaves those
rows in place. Physical 28 already has the index of open attempts and queued
work. Runtime checks it against the staged rows before publication and after
reopening. Through physical 28 the copy reserves space for an outstanding
executor release for each settled dispatch. Physical 29 keeps its release index
intact, so acknowledged attempts stay closed. The current writer records the same obligation at settlement and
removes its charge only after the executor confirms release.

The [decision writer](src/task/decisions.rs) appends changes to controls and
proposals alongside the task rows and command receipt. It keeps open proposals
in workflow metadata and links each closed decision to its source and any tasks
it created. Integrity checks the sequence against the current controls, the links
and the exact receipts. Conversion records only what the old owner retained.

The [reference index](src/task/references.rs) pairs each current source with
its consumers, including satisfied dependencies and optional inputs. The ordered
links also identify lease and settlement times. A workflow marker guards even
an empty range. Input history separately retains a link per uploaded artifact
and binding position. Physical 30 already has the decision sequence. Conversion
checks and preserves it before building the new links.

Physical 31 already carries these links and their reservations. Conversion
checks the [invocation proofs](src/task/proofs.rs) in both directions against
frozen dispatches. A settled entry leaves the workflow's active inventory.
The proof stays at its original address. Publishing a late artifact still
requires that proof but can no longer draw on an output reservation.

The first new frozen dispatch initializes its workflow's workspace in
the same transaction. Earlier workspaces keep their original ceilings.
Open starts must agree with each other and with any saved budget.
Admission and publication check both the logical bytes and the number
of output records still promised, including a pending upload. A partial
upload uses one slot and reserves its entire declared size.

Physical 32 through 48 already have the compact proof list. For historical work
indexes, the converter compares the earlier projection with the saved
one before asking runtime to derive current failure and obligation counts.
An interruption after this step must preserve the new index byte for byte.

Physical 34 added the workflow account to the control history. When
converting an earlier format, revision 1 must match the saved policy exactly. The existing
head remains valid for that precise account until the next accepted
write includes it in the decision chain. A new approval and its receipt
commit together. Previous decisions and receipts keep their original bytes.

Physical 35 keeps one checked record and six ordered wake positions per
workflow. Due and parked positions have the same size, so acknowledging a
release or delaying a retry needs no new history allowance. A link to the
preceding key lets reads detect a missing due position even when no work
matches. The store limits new workflow creation to 100,000 workflows.
Conversion preserves existing accounts, counts occupied starts and
refuses to publish a copy whose wake records exceed the history allowance.

Physical 36 protects space for scheduler updates, proposal decisions and
clock changes. The [counter reserve](src/task/rows/reserve.rs) falls as
timestamps and generation numbers occupy more digits. A longer diagnostic
likewise draws on the remaining space for that task. Conversion checks
the previous balances before adding these charges and preserves a saved
retry or an already acknowledged release.

Physical 37 adds [active charges](src/task/active.rs) across workflows.
Updating a workflow replaces its previous contribution under the same
generation check. A terminal start transfers its reservation to the pending
release list until the executor confirms cleanup. Conversion checks the
previous task and proposal reserves before building the total. Restarting
a conversion under lower ceilings still checks the combined inventory.

Physical 38 keeps [closed corrective roots](src/task/references/lineages.rs)
in their own ordered index. Opening a chain reads its failure count
at the same generation as the edited tasks. A missing record refuses
the edit. The write charges the changed records and checks their totals
against the new workflow state. Offline conversion rebuilds the counts
from the original tasks, including roots without failures.

Physical 39 stores [capacity approvals](src/task/management.rs) by
generation and indexes them by installation, actor and request ID. The
store checks ordered links even when a key appears unused. Approval
publishes both records and the new limits together. Reopening uses the
approved limits. Without an approval, the configured limits apply. The
receipt account protects an additional entry and 8,192 bytes, including
on an empty or converted store.

Physical 40 checks the [retention period](src/task/collection.rs) and
the saved counts of model admission links and task output producers
before replacing detail. The writer holds the generation while runtime
checks one settled task and storage checks the remaining references.
The [compact record](src/task/retention.rs) and its identity links share
the history charge. Each workflow has a separate 256 MiB ceiling for
these records and links. Exhaustion leaves the original detail in place.
New input or dependency links cannot revive an expired task. A repeated
executor release must still match its original attempt and invocation.

Physical 41 [orders settlements](src/task/expiry_queue.rs) within each
workflow. Only its first pending time participates in global selection.
A protected task moves to an equally sized parked key. A change to a
dependency, lineage, pending page or executor release can put it back.
Each charge includes the workflow head, its position in global order and
the individual task keys. The store owns one count and rotation cursor.
The [retention ledger](src/task/collection/approvals.rs) publishes a new
period and its exact approval in the same commit. The actor and key
resolve the original decision even after the period changes again.
Approvals charge ordinary receipt bytes and entries. If a task cannot
fit its permanent compact evidence, it stays parked so another workflow
can still release detail.

Physical 42 keeps steering changes and up to eight recent direct acceptances
in the [control history](src/task/decisions.rs). The writer and integrity
reader check each new entry against the preceding list and the actor, key
and generation of its receipt. Older entries leave the list but retain
their decisions and exact receipts for replay and conflict detection.

Conversion from physical 41 through 48 preserves any pause, the collection
period, approvals, parked tasks and queue position. Earlier formats
require approval before collection starts.
Through physical 41 the writer refuses steering and recent acceptance
fields on the stopped source. The first ordinary edit starts the list
without inferring earlier entries or enrolling the workflow in steering.

Physical 43 protects the [peer request](src/task/rows/peer.rs) between
entry and staging. Only a fresh entry can bind a request before the first
report. Conversion leaves earlier dispatches without a binding, even when
they have no reports. Each bound request reserves space for 64 late output
links and a wake. Only an uncertain task with a scheduled lookup needs
the additional wake key, so earlier workflows keep their original charge.

A late observation keeps the first result and reports intact. Before a
resolution can expose output, the writer matches its references to
committed transfers from the original serving invocation. A status alone
cannot supply missing content. Settlement releases the open allowance
and records one executor release. The first competing digest stays with
the task and cannot replace a resolution. Collection preserves this
detail for investigation.

Physical 44 introduced [individual review](src/task/conversion/planners.rs)
of pending and later replies from planners accepted through physical 43. The offline check
compares the old index with the original tasks before adding any missing
holds, including on frozen starts. It parks the assessment wake and charges
the changed rows. Other retry times, peer lookups, execution facts, previous
decisions and receipts stay intact. A source containing newer assessment
fields cannot supply its own authorization.

On an enrolled workflow, the [decision chain](src/task/decisions/assessment.rs)
binds the current review state. Grant, reviewer, source selection and spending
limits require a command receipt. A result can wake a check or explain a
failed review without a new command. The immutable start identifies a
review and must match its outstanding source. Dismissing its response
still spends the source's reserved receipt. Each changed check appends its new
decision once. Inspection reconstructs the eight most recent decisions per
check and compares them with the saved workflow. Selected evidence, observed
tasks and outstanding reviews keep their detail until the last reference
is released. The same transaction schedules released tasks for expiry review.

Physical 45 added project registrations, command receipts and workflow associations.
Physical 46 added the method catalog, operation receipts, activation snapshots
and task origins. For a stopped physical 44 or 45 source the
[copy procedure](src/offline/conversion.rs) adds the missing tables,
leaves them empty and changes both format markers in one transaction. Existing
project associations stay intact. Earlier tasks acquire no method origin.

Physical 47 checks an attached managed use against the frozen task or
model step and the installed generation. The offline check of physical 46
preserves each managed row. No existing managed use gains access to a project.
The converter refuses earlier projects, methods or tasks that claim a Podman selection.

Physical 48 appends [changes to steering](src/task/decisions/steering.rs)
alongside the existing decisions. Each new definition records the direction
that admitted it. On a stopped copy from physical 42 through 47, the expiry cursor
also records a [single pass over parked tasks](src/task/expiry_queue/revisit.rs)
so an earlier release cannot strand expired work. The next restart continues
from the last committed page. Every candidate still needs its usual checks.
Physical 48 copies preserve the cursor even during that pass.

Physical 49 keeps an older direction's permission list in its original
decisions. [Conversion](src/task/conversion/planners.rs) checks the source
and marks each retained member's accepted definition. A revision cannot
reuse that permission. The workflow carries only the list digest and the
live queue needs one direction number per permitted item. Stores from
physical 44 through 48 without steering can skip index reconstruction.

The [decision head](src/task/decisions.rs) binds the comparison history
rebuilt at cutover. Further decisions record its digest when it changes.
The [writer](src/task/decisions/operations.rs) checks that earlier entries
remain and each reservation still names a live, unentered version. Resubmitting
that task row cannot replace its reserved operation. At the first freeze
runtime must resolve pending inputs without changing the configuration.
Required evidence cannot become empty. A settlement must have been allowed
by the reservation. Entry must append that same resolved comparison before
the writer can release the reservation. If an
older operation cannot be compared, automatic review pauses for all checks
in that workflow. Manual control remains available. Changes to requirements,
grants and displaced spending still need an authorized command receipt.

During [scheduling](src/task/scheduling.rs) the adapter charges encoded
values before decoding them, including the header used to guard a task
or input and any proof or native claim checked with the task. The fact
inventory reserves room for a second copy of the definition in the
frozen start. An ordinary page can return one large task alone. A
scheduler page must wait for enough allowance even for its first task.

Space for future references comes from the same history allowance. Each
unsettled task protects 2 KiB per possible input capture, named publication,
terminal output and time entry. Freezing releases input credits. Publishing
uses a named credit. Terminal evidence releases remaining publication credits.
An uncertain result keeps its time credit until settlement. The actual links
are charged by key and value size.

Lookup and replay verify that the receipt belongs to the requested actor and key.
They read its workflow header in the same transaction. An earlier acceptance remains
valid after later changes. A missing workflow or a receipt ahead of its generation
fails the read. The offline receipt inventory and integrity check use the same test.
Receipt positions include both identities and the actor length. Inspection accepts
the full composite key and requires the previous row to exist on the stopped copy.
Other record families keep their 512-byte inspection key limit.

Input values occupy immutable rows. The latest address per name lives with the workflow.
The same transaction charges the new keys and rows and saves the command receipt.
Reopen compares the total row count with the account. The paged integrity scan checks
individual values, previous bindings and receipt links, including superseded values.
An offline copy of an earlier store gets only the values still present in its input map.

Workflow headers have their own bounded, checksummed rows. The writer accounts for each
replacement in the same transaction as the workflow and receipt. It refuses to overwrite
a projection that disagrees with the prior acceptance. Reopen checks row counts. Integrity
inspection compares the projected fields and exact stored bytes. Invocation rows identify
the workflow and producer together. The artifact writer checks entry and available output
on that row. The managed integrity reader compares the frozen selection, entry and settlement
against the resource use.

The bounded model step account stays in its task's live row. The
[write check](src/task/rows/history/steps.rs) compares its reservation
and all prior entries. Appending a call cannot remove an earlier call or
change its charge. An entered task that lacks this account cannot acquire
one from a later edit.

## Open and share a store

`RedbStore::open` uses the ordinary limits for an owned data directory. Compose `RedbStoreConfig`
with `open_with_config` for explicit artifact/read limits, task capacity, audit retention or a clock.
One `Arc<RedbStore>` supplies narrow traits to runtime and other consumers; callers receive no redb
transaction or table handle. Import the relevant persistence trait to call its methods.

Opening validates the directory, physical schema and required accounting anchors, then restores the
configured security-audit bound. The daemon name's finite receipt history is checked together with
its generation; opening does not scan every task record or recover external work.
The daemon's [startup composition](../../apps/daemon/src/host/startup.rs) owns recovery before admission.
Use [daemon operations](../../docs/operations/daemon.md) for setup, shutdown and backups.

`offline::OfflineStore::open` takes the exclusive source lock and opens a verified private database
copy. Its read-only facade exposes bounded redacted diagnostics, task/artifact queries and integrity
scans without normal open's clock or retention writes. Backup and restore preserve a complete
generation and mark each copy inspection-only. The [operator procedure](../../docs/operations/daemon.md#offline-inspection-and-backup)
explains private destinations, copy limits, completion verification and explicit activation.

## What a write makes durable

[`daemon.rs`](src/daemon.rs) binds a shared display name to the stable installation identity.
Initialization uses the configured seed only when metadata is absent. A guarded rename saves its
new name and actor-scoped exact receipt together, so losing the reply does not require another rename.
Its independent allowance retains 1,024 receipts with at most 16 KiB of canonical request and result
bytes per receipt. At capacity, reads and exact replay remain available; new renames refuse and no
accepted key is evicted. Startup scans at most that finite receipt set to verify its generation and
current name. These records neither create workflows nor consume task settlement reservations.

[`project.rs`](src/project.rs) links a registration to the receipt that established its
current name, folder and settings. Changes must match the reviewed generation and
keep the original folder identity. A new workflow and its project association commit
together. Grouping an existing workflow leaves its tasks and receipts intact. A
registration with workflows cannot be removed. Removing an unused registration
frees a slot and leaves the directory and prior receipts in place.

The store limits active registrations to 1,024 and retains up to 8,192 project
command receipts. The canonical request and result together may occupy 32 KiB.
At capacity the store refuses new commands that would exceed the limit. Reads
and exact replay still work. Startup checks the registration history and workflow
links against the receipts and retained workflow headers.

The [method catalog](src/task/method.rs) reads the library and pending uses at
one revision. A saved parent or pending use prevents deletion of its source.
A pending use also keeps its workflow prerequisites available. Replacing,
withdrawing or activating the last use of a settled prerequisite returns it
to expiry review.

[Activation](src/task/method/activation.rs) checks the selected sources and
workflow generation before committing the new tasks, removing the pending
use and saving the workflow receipt together. Each new task points to the
same copy of the selected templates, their content digests and the parameter
bindings. Local edits keep the original exports, and late text parameters
still require text when their input arrives. Collection releases the copy
when the final member expires. The receipt still identifies the assigned
tasks and exports for exact replay.

The [method limits](../../crates/persistence/src/method.rs) allow up to 128
templates and 128 pending uses in 8 MiB combined. Pending uses must also fit
512 KiB so the whole queue can be inspected. Up to 4,096 library and queue
receipts share 64 MiB with retained snapshots, origin links and closed
identities. Each pending use reserves a withdrawal before the store accepts
it. Uses waiting at adoption can spend a separate allowance exactly once.
The [history account](src/task/method/history.rs) keeps their receipt keys
even when the ordinary account is full. Activation retires the allowance.
Exact replay remains available. Reopening checks the charges, generations
and links against the retained receipts.

[`task.rs`](src/task.rs) commits workflow metadata, changed task rows, discovery fields, the exact
command result, managed-execution holds and capacity counters together. The writer accounts for
encoded row sizes and rejects task counts that would silently discard history. Unchanged rows
keep their original bytes and generation. Defaults admit at most 1 GiB of retained task documents,
reserved remaining growth, pending artifact writes and committed physical content combined. A separate
256 MiB or 100,000 receipt allowance stops admission at whichever limit is reached first.
`with_workflow_limits` selects explicit bounds. Missing accounting is corruption, never an empty store.

One workflow can retain 16,384 task rows. Live tasks and pending executor
releases share 4,096 slots. A terminal report transfers its slot to the
release queue until the executor acknowledges cleanup. Admission can fail
while that queue is full even when the workflow has spending left.

[Task history](src/task/rows/history.rs) stores each definition version once.
A start reuses its final definition and keeps its selected inputs and dispatch.
Entry appends the new authorization decision and leaves the preparation decision
intact. Reports have ordered addresses and a result closes the sequence. The
checksummed live row includes the total value bytes and a digest over the task
identity, addresses and values. A read verifies the sequence before returning a
task. A write compares existing values and appends only the new ones. The task
charge includes the encoded live row and each retained record value once.

Each unfinished task reserves its possible output and remaining state growth.
A stop and a proposal dismissal each reserve 8 KiB and one receipt entry.
The first standalone command binds the target to an exact actor and retry
key. New [owner records](src/task/actions.rs) share that 8 KiB with the
receipt. Physical 35 and earlier owners retain their original encoding and
charges. An ordinary batch cannot spend a slot it releases. Exact request
replay succeeds before
new capacity checks, including after reopening. No task record or accepted key is evicted to admit work.
Artifact bytes retain their charge after a workflow settles, while unused reservations are released.

Native-directory claims use a separate bounded table. Whole-set acquisition checks equal and nested
physical paths in the same transaction. Overlapping readers may coexist; any overlapping writer
conflicts. Restart and elapsed time do not release claims. Durable settlement releases them, while
uncertain work continues to block conflicting access. Reading an entered,
unsettled task checks its frozen directory requests against the same
snapshot's claim, including their order and write permissions.
For a project task the physical folder identities must also match its
accepted scopes. A configured process outside a project may append a
writer claim after the declared paths, even for a directory the file tool
can only read. Entry records a digest of that complete claim. A subsequent
read checks the digest while preserving the original file permissions.

Serving peers acquire claims under `serving:` owners only while their
pre-entry dispatch claim is current. Requeue before entry, cancellation
before entry and terminal settlement release the directory in the same
transaction as the peer update. Uncertain execution retains the claim.

Offline conversion compares the pending byte balance with the sum of
writable reservations across all owners. Partial uploads and distinct
uploads of matching content each need their full declared space.

Artifact publication crosses filesystem bytes and database records. The
[publication path](src/artifact/publication.rs) saves resumable intent, accepts bounded sequential
chunks, verifies and synchronizes content, then commits metadata and accounting. A failure between
content publication and metadata commit may leave an unreferenced blob. Exact publication replay and
bounded cleanup reconcile these states. Deduplicated content has independently charged logical
metadata, while physical content is charged once. Pending and committed output share a frozen
per-invocation ceiling; task provenance requires durable entry in the exact owning workflow.

Managed task acceptance acquires frozen installation holds in the task transaction. Descriptor
changes, physical fences, conflicting editors and removal guards remain enforced independently of
task state. Entered uses need physical stop evidence before release; an unentered accepted task can
release its hold on settlement. An editor holds its full claim until release.
Independent candidate evaluation and protected deployment evidence remain owned by managed resources.

For a Podman project, each [worker tool call](src/managed/project.rs) acquires the installation
hold in the transaction that appends its step. Without proof of physical stop, neither another
step nor parent settlement can pass that call. Verified cleanup lets a later tool call acquire
the working volume. Final task entry links the native claim to the exact workflow, task and
invocation. A release checks the frozen task for settlement before removing that claim.
If the parent result remains uncertain, the project still blocks conflicting work after restart.

Peer records retain their own durable admission and external-entry boundary. Eligible records become
compact tombstones preserving acceptance and terminal disposition while detailed observations retire.
Security audit keeps a bounded ordered window. Neither mechanism evicts task history or expires
artifact content implicitly. Managed installation/evaluation active-slot limits likewise preserve
historical evidence and block new admission when lowered below current obligations.

[`sample_clock`](src/clock.rs) samples after obtaining the write transaction so a waiting writer cannot
mistake another committed observation for a rollback. `ClockWatermarkStore` also accepts exact
caller-owned observations. The watermark remembers observed time across restart; it cannot establish
elapsed downtime independently of the clock.

Use `workflow_capacity` for a single observation of the balances checked
by the writer. Each charge includes protected space. Other writers can
use the remainder before a new command arrives. Exposing these totals
requires permission to inspect detailed daemon health.

## Read and verify

Reads verify checksums, identities and the relationships needed for their result. Discovery pages
compact headers in stable workflow order. Task pages bind to one workflow generation. Restart a
read when that generation changes. A row over the 4 MiB page target can travel alone within the
workflow byte limit. Boundary callers apply current authority filtering. Integrity
scans separately cover task documents, artifact content and retained indexes, returning bounded
continuations instead of silently dropping work. A sampled health result does not prove every record
or filesystem byte is sound.

Run `cargo test -p milkdrift-redb-store --all-features` for the adapter contracts. Focused tests cover
exact replay and conflict after lost responses, capacity reservations, schema refusal, native path
claims, managed protection, peer retention and artifact recovery. The
[development workflow](../../docs/development/workflow.md) owns the required verification schedule.
These tests do not establish power-loss behavior or exactly-once external effects.
