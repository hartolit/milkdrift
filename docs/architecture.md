# Architecture

Milkdrift owns durable tasks and the authority to advance them. A browser, CLI, person or agent
submits the same scoped commands to a daemon. The daemon decides when inputs and dependencies
permit a task to start, records that start, and delegates external work to a configured capability.
Closing a client changes neither the accepted work nor its recorded outcome.

[Vision](product/vision.md) owns product intent. [ADR 0051](decisions/0051-daemon-task-workflows.md)
records the original task-workflow decision. [ADR 0054](decisions/0054-continuous-workflows.md)
owns the accepted evolution. [Status](product/status.md) distinguishes working behavior and
gaps. [Roadmap](product/roadmap.md) owns implementation order. The ordinary graph, revision,
proposal, controller and published-workflow engines have been retired. Existing stores are not
converted into task workflows. Their readers remain in the preservation checkpoints.

## Terminology

A **workflow** is the daemon-owned collection of task obligations, supplied inputs and cumulative
limits. A **task definition** describes future work: instructions, a configured capability,
named input bindings, dependencies, outputs and optional filesystem claims. Queued definitions
can be revised using exact version guards; their prior accepted definitions remain in history.

A **start** freezes the accepted definition, selected input bytes, capability generation and
authority. An **entry intent** records that an external invocation is about to cross its final
entry boundary. A **result** is the retained terminal evidence and its immutable output artifacts.
An acknowledged stop request is a separate fact from evidence that the invocation stopped.
The cancellation worker follows the index of open attempts with requested stops.
It continues from the first unread identity when it reaches its read limit. A
queued request identifies one task, attempt and invocation. Runtime checks those
coordinates again before asking the owning adapter to cancel.

The public API allocates workflow and task identities. Client aliases are temporary names within
one atomic request. Mechanical `RunId`, `RevisionId`, `NodeId` and attempt coordinates still carry
frozen task provenance through independent capability and peer contracts; they do not identify
an alternate graph scheduler.

## Owners and dependency direction

| Owner | Responsibility |
| --- | --- |
| `blueprint` | Task definitions, input/dependency/output contracts and finite workflow limits. |
| `authority` | Scoped grants, resource facts and current authorization decisions. |
| `control` | Shared authenticated admission of create and prospective edit commands. |
| `runtime` | Task readiness, frozen starts, entry, reports, cancellation, completion and recovery. |
| `persistence` | Atomic workflow and daemon-name receipts, artifacts, native claims, managed and peer storage ports. |
| `redb-store` | Durable transactions, bounded accounting, integrity and fresh-format refusal. |
| `capability` and `workspace` | External operation contracts, immutable artifacts and causal identities. |
| `capability-host` | Selected generation permits, preparation, execution lifetime, materialization and resource claims. |
| Process/model/peer adapters | Bounded external transport and truthful effect observations. |
| `control-protocol` | Public DTOs, closed readers, bounded encoding and cursor contracts. |
| `control-client`, CLI and Svelte | Transport, presentation, request recovery and explicit client selection. |
| Daemon | Configuration, authenticated owner queue, serving, health and shutdown composition. |
| `tools/evidence` | Rust fixtures and actual-binary observations; no production dependency imports it. |
| `tools/project-worker` | Optional Rust executable in a Podman image. It reads or edits the mounted project and starts the image's fixed checker. |

Dependencies point toward semantic contracts. Adapters do not decide workflow readiness, clients
do not schedule continuation, and views do not own durable facts. Rust owns backend executables,
fixtures and evidence orchestration. Svelte uses TypeScript generated from the public Rust DTOs.

## Definitions and prospective control

For ongoing work, runtime owns direction versions, protected requirements, outstanding triggers,
accepted assessments and cumulative accounts on the same workflow. Control checks the proposed
changes under current authority. The model chooses how to proceed. Projects and methods have
separate guarded records under the daemon owner. The workflow retains its actual selections
and copies. The store indexes active work and retains evidence under separate limits. This is
the target in [0054](decisions/0054-continuous-workflows.md). The following describes the
current task path during adoption.

For projects, the daemon filters folder discovery and owns registration commands.
Control resolves new selections for people and model proposals through the same
path. Runtime submits the reviewed generation with the task change. Redb checks
the association and generation in the accepting transaction. A later rename or
settings edit leaves the task binding untouched. Capability host checks native
directory identities and claims for file tools and configured processes during
preparation and entry. For a selected Podman worker, managed Linux pins the
directory for the bounded start. Redb ties the managed use to the same frozen
task or model tool step. An approved temporary build keeps that claim
but narrows the actual mount to read-only. The worker image helper copies
the project into the container's temporary filesystem and runs the command
there. The daemon never merges those files into the project. An uncertain stop keeps the installation and the
overlapping host paths protected. The browser and CLI only project this decision.

The daemon keeps a shared method separate from the workflow that will use it.
Blueprint resolves local names and nested exports within one library snapshot.
Control checks the consumer and the workflow execution grant, resolves project
choices and compares the effects with those reviewed at queue time. Runtime
admits the resulting tasks in an ordinary edit. The store consumes the use only
if its revision still matches and the whole edit, receipt and source snapshot
commit together. Each task then follows the ordinary scheduler and retains its
original source even when someone revises the local instructions.
For objective assessment, runtime freezes the owner’s offers in the review
task. Control resolves a choice against that menu and checks the current use.
The activation receipt links the review to its tasks, so a restart cannot
consume the use without also recording the decision.
Accepting a waiting use also reserves one withdrawal. A failed activation
leaves the use and that space intact. Only closing that use can spend or
release its reservation.

A person can enroll an existing workflow in manual steering. Blueprint owns
the decision and predicate vocabulary. Control checks the direct grant and
reads the selected evidence under the actor's current scope. Runtime selects
the affected tasks and checks the same review again under the admission lock.
The resulting direction controls scheduler selection, final entry and each
mediated step. An earlier start keeps its original evidence and spending.
The accepted definition records its direction. A redirect can separately
carry specific versions across the boundary. Runtime uses the same evidence
selection for a reader's inputs and for the decision to allow further
investigation. Storage binds changes to the accepting receipt. The daemon projects the
authorized return view for both clients.

Missing required supplied inputs keep tasks queued. Task-output bindings require either a declared
producer output or an actual retained named result, with publication and access checks for the latter.
Settled-outcome bindings explicitly permit a failed producer's retained outcome.
Explicit dependencies and input dependencies are validated for cycles before acceptance. Display
order, task names and browser selection do not establish execution order.

Changes use the workflow generation and affected task versions. An accepted start makes that
task's definition immutable. A supplied value has a separate row for each accepted binding.
The workflow points to the latest row by name. Binding a replacement affects future starts only. Removing
unstarted work retains its accepted history. Correction adoption names a successful corrective task
and explicit, version-guarded future bindings; it never rewrites the original failed result.

Task admission, model-batch admission and execution allowances are cumulative. Removing a task does
not refund task admission; accepted external entry consumes its reserved allowance. Rejection
streaks, corrective lineages, concurrency and tool calls have their own bounded policies.
Runtime advances one cumulative elapsed-time account across simultaneous open attempts and
reserves each adapter's enforced duration before entry. Unknown outcomes retain their reservation
and clock; a limit stop is not terminal proof. Task documents retain those watermarks and model admission linkage.
The [version rules](reference/versions.md) distinguish the runtime reader from the physical store.

An opted-in model task's accepted response output and pending admission are one durable transition.
Control reads the immutable structured batch after successful settlement and uses the same checked
future-edit transaction as a person. That transaction also records the source link, alias map and
receipt. Storage appends the changed controls and proposal decisions at that
generation. A pending or rejected proposal stays in the current workflow for review.
An acceptance, repair or dismissal closes it. A reader can then look up that decision
by the source task or a task it created without loading the other decisions.
Each maintenance pass tries a bounded page of pending admissions before polling workers.
Runtime selects settled sources in identity order. Control checks referenced task outputs
at the generation it observed. Runtime checks the proposal again before committing and
preserves a feedback opportunity if a separate pause won the race with a refusal.
An error is logged and polling can still proceed. Edits and starts change
the authoring generation; the source's progress reports do not. Conflicts retain the response and
require a refreshed proposal. Explicitly permitted feedback is ordinary work under the same account;
denied authority waits for a person. Required-success and settled-outcome inputs remain separate,
including when both refer to the same failed producer.

The capability host owns a bounded model/tool conversation inside an entered task. It uses the
configured provider mapping, exact process generations and declared native path claims, rechecking
authority on each step. It retains response/tool evidence before continuing and never schedules
workflow tasks. Prospective limit edits and resumes preserve spent allowance and uncertain effects.
The host identifies a model turn by its dispatch context. The provider shows the original
input selection in the prompt and validates the current request, including the tool history,
against the selection for that turn. A request extension cannot opt into loop behavior.

## One command and external-effect path

```text
browser / CLI / independent JSON client
                  |
      authentication and owner queue
                  |
        control -> authority -> runtime
                  |
       atomic task state and receipt
                  |
 frozen inputs + selected capability generation
                  |
  host preparation -> final authority check
                  |
       durable entry -> external adapter
                  |
        durable reports and artifacts
```

Receipt identity binds the canonical public request before defaults, alias allocation or uploaded
content resolution. Exact replay returns the durable acceptance. Changed reuse conflicts. A client
whose POST reply is lost can inspect the request receipt and discover the workflow without a local
recovery file. A new request identity can create new work and is not an automatic recovery action.

Host preparation and final entry retain the existing generation, admission and lifetime checks.
For a locally mediated model loop, runtime serializes each call with workflow edits. Its durable
position, selected generation, request digest and maximum charge draw on the parent reservation.
Only the live caller can cross that boundary. Recovery preserves any unresolved entry.
A task's native filesystem claims are durable read/write claims over resolved paths. Overlapping
writers conflict; uncertain writers retain claims across restart. Captured text is copied into the
frozen start rather than read from a later version of a local file.

### Direct and remotely served operations

Independent direct execution has its own host invocation owner and exact request recovery. An
execution-only daemon does not gain local workflow ownership by receiving an originating task's
provenance. Peer catalogs, authenticated delegation, exact selected generations, bounded transfers
and cancellation acknowledgements remain independent of the task scheduler.

Managed installations keep their own generation guards, editing claims, execution holds, platform
verifiers and uncertainty. An editing claim stays with the use that acquired it until
the managed owner can release it. Task ancestry confers no right to take that claim.

## Scoped authority and disclosure

Create, edit, inspect, artifact access and external entry each use the authority owner. Persisting
a request does not preserve permission forever: final entry rechecks current authority, and reads
recheck their scope. Discovery examines all permitted workflow scopes without requiring a known
workflow identity. Cursor signatures bind the daemon/feed, actor, grant and query; a cursor cannot
widen a later request's authority.

Browser origins are exact configuration entries. Bearer credentials remain in memory; neither
cookies nor URL tokens provide browser authentication. The standalone static client checks daemon
identity and separates credentials, selection and cached results for each connection.
Non-loopback access requires a browser-trusted HTTPS endpoint; loopback HTTP is the development
exception. TLS termination and origin configuration are deployment responsibilities, not workflow
semantics.

## Daemon connections and names

A first browser connection needs an endpoint and credential. Authenticated session bootstrap returns
the daemon's stable identity and shared name; the client saves the identity with the endpoint and
binds subsequent requests to it. Reconnect checks the saved identity before loading work. A different
installation at the address ends ordinary use and requires deliberately forgetting that connection
before connecting afresh. Discovery is first-use endpoint trust under the existing transport policy,
not a separate identity-verification service. Native/JSON callers may supply the same identity header;
the server continues to accept unpinned callers. A name neither proves identity nor grants authority.

The daemon's private metadata module runs under the existing Owner queue and authorization path.
`DaemonMetadataStore` is its narrow persistence port; redb owns atomic name, generation and exact
rename-receipt storage. `DaemonDisplayName` owns normalization and validation. A configured name,
or `Milkdrift` when omitted, seeds absent metadata once. Later configuration changes cannot undo an
accepted rename. A rename requires Controller's separate `RenameDaemon` operation and configuration
scope, independently of workflow editing, in both daemon roles. Metadata never lives in a workflow.

CLI and Svelte use the same generation-guarded rename command and actor-scoped recovery receipt.
Receipt lookup precedes stale-generation and capacity rejection; changed canonical requests conflict.
The bounded receipt family refuses new names at capacity while preserving current reads and exact
replay. The [control API](reference/control-api.md#shared-daemon-name) owns the public fields and bounds.

The existing two-second invalidation stream coalesces session metadata refresh with workflow reads,
including clients with no workflows. Checked identity and name generations reject obsolete responses;
disconnect clears active state. Names stored in browser profiles are explicitly cached observations.
Legacy profiles preserve their endpoint, identity pin and selection ID, replacing local labels with
the returned name after authentication. Cache failures do not replace current in-memory metadata.

The browser cannot infer continued workflow access from a first stream hint
without a previous cursor. It invalidates cached titles and task details,
checks the session and reloads the selection. Earlier responses cannot fill
those views. A saved drawing can outlast its place in discovery. Its label
stays hidden until a current read shows the workflow again.

## History, capacity and recovery

Atomic workflow commits retain the runtime's append-only facts and exact command receipt together.
Runtime sends all bindings in command order, including repeated values. Storage assigns
their positions and charges the rows before publishing the latest addresses. A read at
an older generation must retry if the addresses have changed.

An ordinary edit containing only replacements can reuse the accepted graph when
each final value costs at most as many escaped bytes as before. Each occurrence
of a supplied name then fits its original slot, even in a task that uses it twice.
For a new or larger value runtime checks the affected definitions at the
selected generation. The reverse index includes optional slots, even before
the first value arrives. Frozen starts retain their captured bytes and artifact
identities. Runtime checks every intermediate value and records the whole
batch or refuses it. An input edit with no previous acceptance also checks
open clocks and policy holds.

Storage indexes references in both directions. A producer can still be
needed after satisfying a dependency. Lease times and settlement times
have separate orders. An uncertain terminal can already own retained
artifacts while its settlement time remains unknown.
Runtime and storage use the same persistence reader for direction and
assessment holds. Storage compares the previous and incoming records to
schedule another check when the last hold disappears. The writer still checks the current
generation, storage references and runtime eligibility before collecting detail.

The storage owner reserves space for settlement and mandatory stop actions before ordinary
admission can consume it. Artifact publication proves the entered task invocation in the same
transaction that exposes its metadata. Each invocation keeps its own proof.
The workflow lists open entries and unsettled managed selections. Storage
compares each change with the task's frozen dispatch. Settlement closes
output credit and keeps the entry evidence for later provenance checks.
Pending and retained artifact bytes participate in capacity
accounting. A full store refuses new ordinary work rather than silently discarding accepted facts.

Restart restores the durable task records. A proven unentered start returns to ordinary
scheduling with its exact selection, bytes and grant. The daemon drops prepared handles before
releasing claims. It rechecks authority at redispatch and final entry. A pause survives restart
and input changes until an authorized resume names it. An entered invocation without terminal
evidence becomes uncertain. After entry, release of native or managed resource holds requires
the owning terminal or physical stop proof. A timeout or cancellation acknowledgement cannot
establish settlement.

The peer adapter must receive a durable acknowledgement for the exact
outbound request before staging inputs. Runtime binds the caller, peer,
capability revision, catalog generation, invocation, key and digest including
the original deadline. A separate due time selects uncertain operations.
The daemon runs one peer lookup at a time outside its control queue and
rechecks the relationship when the response arrives. Authenticated terminal
proof can append a resolution and close that clock. Earlier uncertainty and
the original reports remain available. Direct invocation recovery and
physical release stay with their existing owners.

The worker checks its frozen start and workflow metadata at one generation before
preparing local resources and when it returns. A failed worker uses the same read
to determine whether its original attempt can release a claim. A terminal state
after entry must agree with the ordered reports, result and final clock. Offline
conversion shares those checks and also verifies producers and aggregate spending.
Runtime indexes open attempts and queued work in the same commit as the task
rows. A worker changing one attempt reads every open clock at the selected
generation. This includes uncertainty, so an unrelated settlement cannot
refund time. A single pause, resume, continuation or finish request also
uses these clocks. Stop and proposal dismissal add the named task. Those
commands cannot change the dependency graph. Scheduling reads the selected
tasks and their direct sources.
It resolves the actual inputs before freezing a new start. A planner starting
[one goal](reference/control-api.md#planning-a-single-goal) can name workers
and their direct predecessors. Control expands those choices into required
tasks with success dependencies and named answers. The frozen selection
supplies the capability and reviewed project generation.
For an [inspection](reference/control-api.md#planning-a-single-goal),
the project supplies a second model and its reviewed revision. Control
binds that worker to native file reads on the selected folder. Runtime
checks the selected model at admission and dispatch. The primary model
still owns any required final check. The host executes the tools and
stores each worker's answer through the ordinary task path.
[Planning](../crates/runtime/src/tasks/planning.rs) asks control for the
reviewed project defaults and the host for the cost of the selected model
and tools. Runtime applies the same cumulative account rules used at entry
to a private copy. It checks each worker against the live clock separately
because the clock measures elapsed time. The saved request carries the
resulting step limit and access choices. Admission checks the proposed
workers together without preparing tools or spending the grant.

Control puts the original goal on each named worker and binds only the
answers of its direct dependencies. A format retry uses the previous
planner's saved response. The runtime checks that link against the
selected predecessor before offering another compact plan.

For a [required final check](reference/control-api.md#require-the-final-project-check),
runtime retains the planner identity across rejected proposals and
format retries. Control identifies the last project worker from the
success dependencies. Runtime checks the resolved graph and the installed
check contract before transferring the obligation to the required workers.
This keeps a question, a dismissed proposal or a later edit from bypassing
the check. The ordinary settlement counts still apply when a task page
omits the worker. A correction keeps the original contract and needs
explicit adoption.

An owner can also give a model [a checked task](reference/control-api.md#project-checks)
directly. The host offers a smaller set of calls on the selected worker.
The image supplies the project operations and decides what its check tests.
The host retains the worker's result and returns diagnostic text to the
model within the same task. The image has no workflow authority.

A planner editing work
sees its own task, direct dependencies and correction target, with an omitted count.
The [authoring message](../crates/runtime/src/tasks/authoring.rs) describes
the accepted start. It leaves out the predecessors of those dependencies.
The planner gets a worker example and the number of tasks and proposals left
at that start. Admission checks current limits again.
When both the original settlement and a linked correction's output are explicit
inputs, the index supplies the IDs and versions of queued consumers blocked on
that publication. Their instructions, other inputs and results stay private.
For [ongoing assessment](reference/control-api.md#ongoing-assessment), runtime
tracks the observations selected for each check. Each observation names
the input that carries its result. The model adapter supplies the verified
artifact reference once in the frozen selection. A short label connects
the result to that selection. Control rechecks the grant
and publications before a review starts and before its recommendation can
change work. The workflow retains one outstanding review and any newer wake.
Its decision and any approved edits share the ordinary receipt transaction.
Spending follows the verifier, output and required result across changes of
name. A separate workflow-wide comparison protects against repeated work.
Runtime reserves proposed definitions and records attempts at durable entry,
including directed work while the reviewer is disabled.
An active review can keep an unchanged queued reader in view when the
owner extends its allowance. A failed producer can leave that reader
waiting for a revision. Runtime refuses a new request for an output
already known to be absent. At freeze, redb checks that each reservation
for the frozen version has resolved its inputs. At entry it checks that
the appended comparison matches the resolved reservation.

An append can validate just the new tasks and their direct producers.
Fresh identities cannot be predecessors of earlier tasks. Only new tasks
can form a cycle in this batch. When an edit changes existing definitions,
runtime checks their consumers, proposed dependencies and affected
correction lineages at one generation. A stopped task can still have
a predecessor that never ran. Reverse links show whether a settled
producer could lead back to a changed definition. If it cannot, the
producer's own declarations and retained result suffice.

The work index keeps the number of failures and unmet obligations under
each affected root. Replacing a correction link moves the affected
descendants' contributions. Adopting a result can satisfy an obligation
without refunding a failure. Continue sees changes preceding it in the batch.
The runtime compares the index against the tasks on a complete read.

Settlement and executor cleanup can fail independently. Storage records a pending
release for the exact task, attempt and invocation in the terminal transaction.
Only successful cleanup permits an acknowledgment. That removes the outstanding
charge without changing a workflow generation, command receipt or terminal fact.
Startup pages pending releases and checks each frozen dispatch before retrying.
An unresolved start stays in the work index. It cannot authorize cleanup.

Discovery returns compact workflow summaries. A search cursor can continue inside a workflow.
The daemon rechecks scope on each page and pins the task reads to that workflow's observed
generation. The same result permissions apply to search, preview and combined download.
Workflow task lists are paged and a selected task is read separately.
Large captured text and result text have labelled previews with retained
digests, while complete result content has a separate bounded download. SSE supplies invalidation
hints, not a second event journal: clients refresh authoritative snapshots and resynchronize after
a daemon incarnation changes.

## Daemon lifecycle and compatibility

The daemon owns one bounded request queue and external worker pools. Admission closes during
shutdown before workers drain, cancel or retain uncertainty under the configured policy. The clock
uses one durable high-water owner for request and worker paths, avoiding clock rollback and owner
queue lock inversion.

Unsupported configuration, protocol and store formats are refused explicitly. Only the
[offline copy](reference/versions.md) can adopt older daemon metadata. Storage verifies
the copied rows, receipt bytes and artifact content. Runtime reads the reopened generation
through a read-only port to check task relationships and execution evidence. This check
cannot release a hold or submit a saved proposal. Online open checks
the current markers on a private copy before opening an existing source for writes. Keep
the old executable and installation together until a replacement is verified.
Resumable conversion binds the copied inventory to the stopped source. Each
converted workflow commits with its progress record and charge. The final
transaction replaces temporary progress with the current counters and format
markers. The file owner must select the verified database pair for activation.
Storage fences the original before releasing the destination. A retry can
complete that handover but cannot switch back to the original.
Daemon configuration stays at version 14 because the optional name seed preserves existing reads;
the [current control protocol](reference/versions.md) requires coordinated client upgrades. Do not stop existing services, reset a
store or repoint an existing installation merely to try the new task client. See
[operation](operations/daemon.md), [authority](operations/authority.md) and the
[public API](reference/control-api.md) for configuration and transport details.
