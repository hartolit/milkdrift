# Daemon operation and durable task state

Run one `milkdrift-daemon` for a configured data root. It owns persistence, task execution and
configured external adapters. Clients connect through authenticated HTTP. A second writer is
refused while the first holds the store lock. For a fresh installation, start with the
[model setup](../guides/local-model-endpoint.md#set-up-the-first-daemon) or the
[operator configuration](../../examples/operator/README.md). For an existing installation,
check the [store requirements](#offline-inspection-and-backup) before upgrading.

## Delegate a task

For one answer, leave delegation off and [follow up](../guides/model-continuation.md)
as needed. To delegate an outcome, choose a model that supports
[task proposals](../guides/local-model-endpoint.md#choose-model-features).
For example, attach two reports and ask the model to investigate discrepancies
and deliver a summary with evidence.

Before submitting, check the [workflow grant](authority.md#workflow-and-capability-scope)
and [task limits](../../apps/web/README.md#review-the-allowance). Even if the planner
has no tools itself, it can propose tasks that use other permitted tools and files.
Limit the grant to the access you are willing to give those tasks.

Select [**Delegate this workflow**](../../apps/web/README.md#start-with-a-goal)
before starting, or use [`workflow start --delegate`](../../apps/cli/README.md#delegate-a-workflow).
Both allow [format retries](../reference/control-api.md#correcting-a-proposal)
within the same budget. A failed task still needs a separate correction.

Once the daemon accepts the request, you can disconnect. Each planner's reply
can propose a batch of changes. The daemon checks the batch before it can add,
revise or remove future work, request stops or finish the workflow. For repeated
decisions as evidence arrives, use [ongoing review](#leave-a-review-running).
When you [return](#return-to-a-workflow), check which changes the daemon accepted.

## Configuration and startup

Configuration is TOML schema 14. `milkdrift-daemon --config PATH --check-config` validates configuration;
`--config PATH --print-effective-config` prints normalized redacted configuration. Neither proves storage
recovery or executable readiness. Check the binary's `--help` for the accepted argument form.
Paths resolve relative to the configuration file. Changes to grant content, profile sources,
worker limits or peer relationships require validation and restart. Credentials resolve from the
configured file or exact environment variable at use time; they can rotate without logging them.
The [authority guide](authority.md) owns scopes and revocation.

The scheduler limits current work separately from retained storage and
the number of workers. To change the host-wide ceilings, start with the
complete `[runtime]` section in the
[operator example](../../examples/operator/daemon.toml) and add this
table after its last setting. The example uses the defaults.

```toml
[runtime.active_limits]
rows = 65536
edges = 1048576
checks = 2097152
reservations = 65536
bytes = 34359738368
```

Omit the whole table to use the defaults. If present, supply all five
positive integers. Rows cover live tasks, unresolved proposals and the
workflow slot needed for waits. Edges cover dependencies and corrections.
Checks include input and output slots, required outcomes and reviews.
Reservations protect execution and cleanup until the executor confirms
release. Bytes cover the work that could remain at any stage, including
frozen input, output and terminal evidence. This ceiling does not allocate
memory or increase the separate retained storage allowance.

After a restart with tighter limits, an existing claim can exceed a
ceiling. Reads, receipt replay and work that leaves that claim unchanged
or reduces it can still proceed. A command increasing any claim beyond
its ceiling fails as a whole. Narrow its task batch, let work settle or
inspect unresolved execution and cleanup before retrying.

## Increase retained storage

Use a [storage manager](authority.md#storage-management) on a workflow
daemon. Check free disk and backup capacity before raising a limit.
The defaults are 1 GiB of history, 256 MiB of receipts and 100,000 receipt
slots. The ceilings can grow to 16 GiB, 2 GiB and 1,000,000 slots respectively.
A change affects every workflow on the installation and survives restart.
It cannot reduce any limit, grant workflow spending or raise an active
or artifact workspace ceiling.

Read `milkdrift workflow capacity` and use the daemon identity and storage
generation in the [request file](../reference/control-api.md#increase-storage).
Save the exact file privately before `milkdrift workflow increase-capacity FILE`.
If the reply is lost, check `milkdrift workflow capacity-receipt DAEMON_ID REQUEST_ID`
with the same actor. Preserve the request until confirmed. The receipt shows
totals when approved. Refresh capacity for the current balances.

One slot and 8,192 bytes stay protected for the next approval. At a full
receipt account, an increase must include room to replace what it consumes.
Adding at least one slot and 8,192 receipt bytes covers one approval when
both increments fit. At the maximums, new work can remain blocked. Exact
replay and reserved controls remain available. Never discard keys to free space.

## Review workflow retention

Fresh stores keep settled detail for 30 days. Conversion preserves an existing
physical 41 policy. Copies from earlier formats start with collection off. Choose a period for the entire installation with a separate
`retention_manager` credential. Give it both `configuration` and `detailed_health`
under `[actors.authority.resources.daemon]`. Read the daemon ID from
`milkdrift workflow capacity`. The example enables collection on a converted
store. The daemon refuses an unchanged period. In a private directory,
preview the change and review the reported cutoff, sample size and charges
before approving it.

```sh
milkdrift workflow preview-retention DAEMON_ID --period-seconds 2592000 --output preview.json
milkdrift workflow set-retention preview.json --request retain-30 --reason "Keep 30 days of settled detail"
milkdrift workflow retention-receipt DAEMON_ID retain-30
```

Use a new request ID and file for each decision. Keep the preview private.
Replace `--period-seconds 2592000` with `--disable` to stop future collection.
If the daemon restarts or credentials rotate before approval, preview again.
After a lost response check the original receipt first. The same actor can
also repeat the exact approved request after restart. New decisions use
ordinary receipt capacity. At saturation, arrange a
[storage increase](#increase-retained-storage) before changing the policy.

The preview samples up to 64 tasks with an 8 MiB target for detail and
workflow records. One larger first record can stand alone. Eligible bytes
measure detail before replacement. New work, aging and released references
can all change the result. A pause prevents new starts and still allows
settled detail to expire. Each collection turn checks the durable clock,
current generation and remaining references again.

The daemon retains detail for unresolved effects and evidence it cannot
safely release, including task publications and artifact references.
It preserves project files and independently stored artifacts. A compact
record keeps the task identity, digest, settlement and expiry times, cutoff,
reason and any start and terminal proof. When this record cannot fit,
the task stays in history. Capacity can still run out. Expiry never returns
spending, restores an earlier key or erases submitted text from receipts.
Longer periods cannot recover detail that already expired.

## Review a change of direction

Set a direction when you need to protect a requirement, reserve approval or
redirect an investigation. Choose [who may make each decision](authority.md#manual-workflow-decisions)
and check the executor generations in their session. A solo operator can use
`workflow_owner`. Reviewers need access to the relevant resources and evidence.
Once a direction is set, use [ongoing review](#leave-a-review-running) for automatic decisions.
Earlier planner replies need individual review, even if they arrive later.

To keep a process on another host, select its current authenticated peer
generation. The reviewer must be able to inspect that peer. Leave tools
off for the remote operation and check its declared effects. A local
project attachment supplies no files to that host. Give the remote work
its own fixture or bind an explicit input.

Use **Workflow** in the browser or
[`workflow preview-direction`](../../apps/cli/README.md#review-a-change-of-direction) to review a
decision. Pause first if the work might change while you compare it.
A redirect keeps only the tasks you select. Include every prerequisite
that must remain usable. A task with tools, path claims or write permission
cannot carry over. Submit new work for it under the new direction.
Check the pause separately before resuming.

For each open check, inspect the verifier's frozen inputs and named result.
Use the [CLI's output list](../../apps/cli/README.md#review-a-change-of-direction) to retrieve that
publication separately when the result contains several outputs.
Completion alone says nothing about whether the verdict was positive.
Check that the inputs match distinct original publications. If a preview
fails, refresh the direction and your permissions, then check the evidence
before trying again. A revoked grant, unreadable result or changed executor
can prevent approval or finish. A redirect or criteria change reopens the
checks and keeps earlier approvals in the history.
The [disposable comparison](../../tools/evidence/README.md) exercises the
steps on two local fixtures.

## Leave a review running

An external reviewer can inspect results and request investigations or
corrections while you are away. You decide whether to adopt a correction,
approve evidence and finish. The original owner needs the current workflow
execution grant with [assessment permission](authority.md#manual-workflow-decisions),
for example `workflow_assessor`. For a new investigation, leave delegation
off on the first task.

1. In **Workflow**, choose **Set objective and permissions**. Include a
   `model.generate` operation marked **Can review** and keep the tasks you
   need as evidence. Check each operation. Unknown effects require **Allow
   writes** even with tools off. File access still requires its own grants
   and claims. Preview and confirm the objective. Automatic review is still off.
2. Choose **Set up ongoing review**. Select an open protected check, or the
   objective if there are no checks. Choose a reviewer and the tasks it may
   read. Review waits for those tasks to settle. It shares **all** published
   outputs from successful sources, including any full model response, and
   the outcome of a failed task. The reviewer also receives the challenge
   and the check's verifier when present.
3. Set a total round limit and a limit on consecutive rounds without progress.
   Preview the decision and choose **Start ongoing review**. You can now
   disconnect. The [CLI](../../apps/cli/README.md#authorize-ongoing-review)
   uses the same two decisions.

Allow for a final review. Three method selections and a final recommendation
need at least four rounds under both limits for an objective without checks.
If the provider reports an output limit or the reviewer requests work without
specifying tasks, a [format correction](../reference/control-api.md#ongoing-assessment)
can use one more authorized round.

On return, open **Review direction**. Read the evidence gap and latest decision,
then inspect the cited results and any tasks the daemon accepted. A conflict
means the old recommendation could not change work. Check for a newer review.
If the reviewer asks for help, supply the missing evidence or change direction.
For a failed task, inspect any [linked correction](../guides/result-acceptance.md)
and adopt it explicitly for the future tasks that should use it.

If a task is waiting for a missing output, extend the same review. Keep its
earlier sources and add the settled producer and alternative evidence. Leave
the waiting task out of the source list so the review can start. The reviewer
can revise an unchanged task it commissioned before that task starts. If you
replaced the task or the daemon cannot establish who revised it, edit it
yourself or select it as a source to share its eventual result.

Choose **Disable review** for that check to end automatic reviews. This leaves
already admitted work in place. Use pause or stop for broader control.
Check other obligations before approving evidence or finishing.

## Return to a workflow

Reconnect to the same daemon and open **All workflows**, or use
`milkdrift workflow list` and `milkdrift workflow show WORKFLOW_ID`.
Check the wait reason, spending and tasks in progress before starting more work.

| What you see | What to do |
| --- | --- |
| A rejected proposal | Open the proposing task and read the reason. You can [dismiss the proposal](../reference/control-api.md#correcting-a-proposal) and submit reviewed changes together. |
| A pause | [Resume the named pause](../../apps/cli/README.md#pause-and-return) when ready. Other holds remain. |
| A policy hold | Address its cause, then choose **Continue after review**. Continuing can request a fresh review within the remaining limits. |
| A review reached a limit | Check both round counts and the evidence gap. Use **Edit review** to authorize higher limits if warranted, or direct the next task yourself. |
| Tasks, model batches or execution time ran out | Use **Review limits** within the approved totals. For more, a separate actor must [renew the allowance](../../apps/cli/README.md#review-an-allowance-or-replace-the-execution-grant). |
| An uncertain task or reviewer | Inspect the original attempt. It keeps its reservation and can still be running. For a peer, [check the original request](peers.md#check-an-interrupted-workflow-task). |

Continuing, resuming and renewing preserve spending. None can start a second
review in place of an uncertain one. Renewal also leaves pauses and holds intact.

After renaming or replacing a check, verify the exact result it requires.
A grant listed under its new name may concern a different result. Earlier
rounds still count, even if the old grant disappears. Preview the new total
and check [how replacements carry spending forward](../reference/control-api.md#ongoing-assessment).
Add an independent check alongside the existing ones before retiring any of them.

For renewals, configure a separate actor with preset `workflow_renewer` and
restrict its scope to the intended workflow. Keep its credentials independent
from the workflow owner. It needs no catalog or tool access.

To replace the owner's execution grant, pause first if queued work should
wait for the change. Issue the grant in the owner's configuration with
scope for this workflow and enough total budget to cover earlier charges.
Use a higher revision when keeping the grant ID. Restart the daemon and
have the reviewer inspect the [offered grant](../reference/control-api.md#renew-a-workflow).
Only selecting it during renewal changes the basis for future starts.
Check the receipt before resuming separately. A queued retry of an
already frozen task still needs its original authority. Withdrawing
that authority can prevent entry.

## Grant changes and daemon roles

The Controller preset now includes daemon renaming. Its expanded operation set changes the grant
digest; publish changed grant content under a new `grant_revision`. Existing workflows retain their
original execution claim. Storage adoption preserves that claim and its exact command receipts; it
does not authorize them under the expanded grant. Current authenticated clients can still inspect
retained work and recover their receipts, but a ready queued task whose original grant no longer
matches is refused before entry and records a failure. `Continue` does not replace that claim.
Finish or deliberately stop outstanding Controller work using its preserved executable and original
configuration before upgrading the preset. Never edit saved claims, digests or receipts to make a
new grant appear to have authorized earlier work.

`role = "workflow_enabled"` constructs the ordinary task runtime. `role = "execution_only"`
serves independent configured capabilities without a workflow scheduler and refuses retained
non-completed workflows. Both roles retain managed installations and independent serving guards.
The stable `host_id` is bound to the store; changing it is not a way to adopt another host's data.

Startup validates the compiled plan, acquires the store lock, checks the exact
[current formats](../reference/versions.md), establishes the durable clock, restores accepted
execution state and registers configured adapters. An interrupted task with durable entry intent
and no terminal evidence becomes uncertain; it is not blindly sent again. Claims and reservations
remain owned until durable settlement or physical proof from the responsible owner.
For an interrupted remote task, [check the original peer request](peers.md#check-an-interrupted-workflow-task).
Use a fresh private directory for this development build. It refuses earlier storage formats,
including the separate project branch. Keep each existing generation with its matching binary
and configuration for use, inspection and backup. Do not copy data over a live store or remove
a clone's inspection guard by hand. Only the [explicit cutover](#convert-a-stopped-task-store)
can release a verified generation. Upgrade clients and daemon together.

The optional top-level `name` seeds shared metadata only when absent; existing schema-14
configurations without it seed `Milkdrift`. Restart never overwrites an accepted rename. Names
trim surrounding whitespace, require 1–80 Unicode scalar values and refuse control characters.
The `host_id` remains the installation identity; equal display names do not join two installations.

An administrator can change the name in **Daemon settings** or with the
[CLI daemon commands](../../apps/cli/README.md). Controller authority must also permit
`authority.resources.daemon.configuration`; workflow-edit permission alone is insufficient.
Read the current generation before renaming and keep the exact request ID/name/generation if its
reply is lost. Receipt lookup or exact replay recovers the accepted result. Conflicts require a
fresh read and explicit review. At 1,024 accepted receipts the daemon refuses new renames while
retaining reads and replay; there is no eviction or automatic reset.

Readiness is coarse and authenticated; detailed health reports owner queue, worker and peer-serving
state without task content or credentials. Startup success alone does not qualify a configured
process, endpoint, managed installation or physical peer. Use a bounded real task to observe it.

## Attach an existing folder

Prepare a dedicated directory on the Linux workflow daemon. Keep configuration,
data, credential files, executables and installation state outside it. Give the
person [scoped project permission](authority.md#project-folders). In **Projects**
choose **Browse permitted folders**, select the directory and attach it. Start
with file reads. To run a trusted host process, configure a process profile with
`working_directory` set to `{"type":"project"}` and a writable root covering that
directory. Review the process generation and explicitly allow changes.

Use the [CLI](../../apps/cli/README.md#work-in-a-project) or the browser to review
the selection before submitting. If the folder moves, restore the pinned directory
or choose a new registration for new work. A replacement at the same path does
not acquire the old permissions. An uncertain writer retains its claim. Inspect
its outcome before retrying. Unregistering an unused project only removes its
registration. External editors remain outside Milkdrift's claim coordination.

## Bounds and shutdown

The runtime owner queue, effect threads, dispatch queue, cancellation queue and claim batch are
finite configuration values. Workflow policy also bounds admitted tasks and cumulative usage.
Persistence reserves room to record starts, settlement and the named stop action before ordinary
admission can consume that room. Capacity refusal is explicit. Continuing a workflow does not
refund consumed allowance; uncertainty does not manufacture an exactly-once outcome.

On shutdown, admission closes and task scheduling stops before effect workers drain or cancel under
the configured policy and deadline. A cancellation request is distinct from terminal cancellation
evidence. An unresolved stop remains eligible for delivery. Repeated identical
failures leave the workflow generation unchanged, so an operator can still inspect
the evidence. The open attempt continues to count toward the time limit.
Restart recovers from durable facts. A clock that cannot safely advance closes admission rather
than backdating effects or authority.

Independent peer/direct serving has separate active, dispatch, observation and retained-record
bounds. Its compact receipts preserve exact replay and conflict behavior. It never acquires local
workflow ownership merely because a remote task carries originating coordinates.

## Browser and static hosting

Configure exact `serving.browser_origins`, for example `http://127.0.0.1:5173`. An empty list disables
browser origins. Mismatched origins and malformed preflight requests are refused. Svelte is an
independent static application; it cannot read the database or invoke the CLI. Its bearer tokens
stay in memory. Connect with its address and credential. The client learns the daemon identity and
shared name, saves the identity with the endpoint, and binds subsequent task requests to it.
An address serving a different daemon requires deliberately forgetting that saved connection and
connecting afresh. The name refreshes across connected clients; disconnected names are explicitly
cached. First-use trust comes from the configured endpoint and transport, not the returned identity.
See [web hosting](../../apps/web/README.md) for build commands and connection setup.

The client shows the daemon's shared name in its navigation and contextual header. On a narrow
screen, open **Workspace navigation** to switch daemons or reach **Daemon settings**. **New workflow**
opens a draft. Choose **Start workflow** to submit it. Within a workflow,
**New task** opens another draft. **Run task**, **Send follow-up** or **Run correction**
submits the task. **Apply changes** submits a group of edits. When a project
is attached, review its access before confirming.
The sidebar keeps recent workflows available. **All workflows** includes
search and can open a matching answer directly. Task details sit beside the
canvas on wide screens and below it on narrow screens. Closing details
preserves an unfinished edit. Execution state and stop requests remain visible.
Task drafts remain in memory across navigation, bounded to eight per authenticated connection;
disconnect or lost authority clears them. See [client authoring and recovery](../../apps/web/README.md)
for exact replay, advanced editing and draft disposal.

For phone/LAN use, terminate browser-trusted HTTPS for both the static site and daemon proxy.
Keep the daemon's listener private, forward bearer/identity headers and disable buffering on the
fetch stream. Loopback HTTP is the development exception. Phone-sized local browser checks do not
qualify a physical phone, a proxy deployment or another network topology.

## Offline inspection and backup

Stop the writer before using `milkdrift-daemon storage-admin`. Inspection, paged record inventory,
integrity checks and manifest-backed backup read the current storage owner. They do not execute
work or reconstruct removed graph projections. Use `storage-admin --help` for exact subcommands;
record families include workflows, receipts, peers, peer tombstones, artifacts and managed state.

Keep the data directory under one owner's control. An existing database with
more than one hard link prevents startup and inspection. Another name for the
same file could put it outside the inspection guard. An alias of an artifact,
unfinished upload or execution file also prevents copying the generation.
Leave the source stopped and establish who owns each name before attempting
recovery. Backup tools that share files through hard links cannot provide
an independent generation.

For `records` and `scan`, pass the entire returned `next` string as `--after` until
`next` is null. Keep the same stopped source, record family and artifact hashing
choice. A receipt position includes the actor and command key. A truncated position
can lose the final distinguishing bytes. Use the same binary for the whole scan.

For a stopped physical 19 or 20 task store with internal format 22, or physical
25 through 48 with the matching internal format, use a private scratch directory outside the
data root with space for the complete store, the new task rows and an additional database
copy for verification. Run
`milkdrift-daemon storage-admin --root DATA --scratch PRIVATE check-legacy-tasks`.
From physical 42 through 47 the copy schedules a bounded recheck of parked
tasks. Physical 48 keeps any recheck already in progress.
It preserves the expiry position and all earlier decisions. For steered
workflows the copy binds any inherited permissions to the accepted task
versions and checks past entries and outstanding plans. Physical 47 and 48
keep existing worker selections. For physical 46 no existing task gains
permission to mount a project in a worker. For physical 45 the copy also gains
empty method tables. Tasks retain absent origin.
For physical 44 the copy also gains empty project tables. From physical
44 onward, the copy keeps the earlier review decisions and planner holds.
If the earlier writer left an opaque comparison or an ambiguous grant,
inspect the explanation on the review. Automatic assessments in that
workflow can no longer rule out a repeat. Inspect the old results before
using an authorized edit to choose individual tasks. Reauthorizing a check
cannot recover the missing evidence.
For earlier sources it verifies the historical task envelopes, frozen entries, reservations, receipt bytes
and counts on a disposable copy. It converts one workflow at a time, reads each task back
and compares every receipt byte. When the copy reopens, the checker compares the
unchanged database records with the staged copy, including the installation identity,
clock, peer and managed holds. It also checks the guard, directory inventory and contents
of copied files outside the database, including unfinished execution work. Allow time
to read those files again. The bounded integrity scan checks artifact content against
its recorded digest. The copy must still reserve every writable publication's
full declared size. An entered task that might still use native directories
must have its original claim for those paths and access modes. The check
uses saved evidence without resolving current symlinks.
Runtime reads every converted workflow again. It checks
which tasks could have started, the selected grant and dispatch, the order of reported
outputs, recorded execution time and the receipts for accepted model proposals. A mismatch
on the last page fails the entire check. Preserve the source and its matching binary if
this happens. The redacted report includes the source database digest.
A successful check leaves the existing owner in place. It cannot authorize execution,
prove host quiescence or turn the copy into a replacement store.

Through physical 43 the check identifies planners that already exist
at cutover. Their saved replies require individual review. The same applies if a
queued or frozen planner responds later. A reviewer can select changes and close
that proposal in one authorized edit. Reviewing one proposal leaves the others held.
The disposable check itself submits no decisions.

Sources through physical 25 retain only the supplied values still visible in the workflow.
They receive a cutover marker. Physical 26 through 43 preserve accepted replacements
and earlier holds. The check also holds any open planner from those stores.
Existing frozen starts keep their own captured values.
Allow space for open attempts, queued work, control decisions and outstanding releases. The check
compares any existing work index with the copied rows, counts the new records
against destination limits and verifies them after reopening. Failure leaves
the previous owner and its data in place. Through physical 28 the first restart
after activation can take longer as it retries releases for settled starts.
From physical 29 onward, acknowledgments carry over. Unresolved work stays on hold.
The copy retains each observed model decision and checks its saved acceptance.
Physical 30 through 43 retain earlier changes to these decisions. The new copy
indexes the tasks that use each producer or supplied name and the artifacts
referenced by stored inputs and task evidence. It reserves space for future
links before activation. Physical 31 through 43 carry over their existing links and reserves.
Conversion verifies each invocation against its frozen dispatch. Completed
entries leave the list of open work, but the proof still identifies the producer
of a stored artifact. The copy also checks the previous work index before
rebuilding each correction account, including failures from work that has
already ended. Conversion does not schedule any deletion.
For physical 33 and earlier, review the policy before conversion. Its current
cumulative limits become the initial approved account, even if an earlier
policy allowed more. Physical 34 through 43 preserve the existing account and any
renewals. Allow space for wake records, retries and pending decisions in
the destination. A proposal can require its own dismissal receipt in
addition to a task stop. When the check refuses for lack of space, keep
the source stopped and repeat with sufficient destination capacity.
Conversion preserves original retry times from physical 35 through 43.
The check needs an additional receipt slot and 8,192 receipt bytes for
storage management through physical 38. Physical 39 through 43 already have that
reservation. Their approved limits and original receipts carry forward.
The check verifies previously closed roots in physical 38 through 43.
The check reconstructs closed corrective chains and reserves space for
a failure count when each live chain closes. This can require additional
history space even when a workflow is paused. The conversion preserves
the failure count spent before closure.
The offline command checks all outstanding tasks and executor releases
against the default active ceilings before it publishes a converted copy.
It does not read a running daemon's configuration.
Physical 41 retains its collection policy, approvals and queue on conversion.
Copies from earlier formats start with task detail collection disabled. A fresh
store starts checking settled detail after 30 days. Each daemon turn
checks at most one due task after handling outstanding work. Protected
tasks stay in place until their owners release them. The conversion
charges the new queue positions to history and preserves compact
evidence from physical 40. A storage increase never authorizes removal.
An exact command receipt can retain submitted text even after its task
detail leaves the ordinary task window.

The daemon first checks pending cleanup and occupied slots before scheduling.
A later increase to an approved workflow total needs
[an independent renewal](#return-to-a-workflow).

Historical spending totals survive. Older records can lack the separate cost of nested
calls, so the check can compare those totals to the grant but cannot itemize each call.
The destination accepts up to 256 distinct supplied names per workflow, each 1–128 UTF-8
bytes. A source outside those bounds fails the check. Keep its original owner and files
together. Restart interrupted checks with fresh scratch. A previous integrity scan cursor
cannot continue across this format change.

### Convert a stopped task store

Stop the old daemon and disable automatic restarts. Keep its matching binary,
profiles, grant revisions and configuration. Check that the host identity, peer
relationships and managed resources still belong to this installation. Resolve
unverified owners or resource holds with the old owner before conversion.
The command checks stored evidence. It cannot stop an external process or
confirm that another machine has stopped using a resource.

Use the same [supported source formats](../reference/versions.md) as the
disposable check. Choose an unused destination under a private parent on the
same filesystem as the source. Keep scratch outside both data roots. Allow
space for the copied files, converted rows, progress records, a reference
database and a second database copy for verification. A storage failure can
leave a guarded partial copy.

```sh
milkdrift-daemon storage-admin --root OLD --scratch PRIVATE prepare-task-conversion --destination PRIVATE/NEW
```

Preparation retains the old database and leaves the new one guarded.
Keep the three sibling files ending in `.milkdrift-copy`, `.milkdrift-start`
and `.milkdrift-seal` with that directory. If interrupted, repeat the same
command. It compares the source inventory and completed files, checks the
copied prefix of an interrupted file, and verifies committed workflows before
continuing. A changed source, partial evidence that cannot be verified or an
unrelated folder requires investigation. If the old owner has done more work,
prepare a new destination from the newly stopped source.

Read the workflow and receipt counts. For deliberate cutover, use the
`source_database_blake3` and `destination_database_blake3` from the last
successful preparation as `SOURCE` and `DESTINATION` below.

```sh
milkdrift-daemon storage-admin --root OLD --scratch PRIVATE activate-task-conversion --destination PRIVATE/NEW --source-digest SOURCE --destination-digest DESTINATION
```

Activation verifies the closed databases again, writes a permanent inspection
guard in `OLD` and only then releases `PRIVATE/NEW`. Neither command starts
a service. A report with `activated` true means the new root may be opened
by the current daemon. Point the upgraded configuration at that root, keep
the same installation identity and verify recovery before enabling automatic
restart. An uncertain invocation still needs evidence or authorized
reconciliation. A held model response still needs individual review.

If activation stops with both roots guarded, repeat activation with the same
paths and hashes. If the source is fenced and the destination guard is absent,
the new owner may already have accepted work. Inspect the new root and recover
there. Never remove the old guard or restore a stale source. A backup or
inspection clone cannot be activated with these commands.

Keep database files, immutable artifact blobs, native claim records and their identity/accounting
metadata together. Copying only a database file can lose retained output. A successful backup check
means the declared files and digests matched; it does not prove a stopped process, network service
or physical installation was quiescent. Never edit redb rows to force recovery. Retain the original
root and establish a separate explicitly authorized restore root.

[Peer connectivity](peers.md) and [managed Linux operations](managed-linux.md) describe their
independent lifetimes and protections. The full validation gate remains governed by the
[development workflow](../development/workflow.md).
