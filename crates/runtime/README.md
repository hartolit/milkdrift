# milkdrift-runtime

A [method activation](src/tasks/admission/method.rs) adds a reviewed batch
to an existing workflow. It uses ordinary task admission and scheduling.
The commit includes the use, selected sources, alias map and named exports.
Local revisions preserve the original mapping and cannot alter a frozen start.

When a task selects a [project](../../docs/reference/control-api.md#project-folders),
check its resolved selection before committing the task. The workflow write guards
the reviewed project generation. Scheduling freezes the accepted binding in the
dispatch and includes both requested and resolved filesystem scopes in the current
execution check. Changing defaults cannot redirect a waiting task.

`TaskRuntime` owns the ordinary task state machine. The daemon supplies its durable `WorkflowStore`,
capability executor, authority evaluator, clock, and identity generator. Runtime admits task batches,
freezes starts, accepts observations and preserves uncertainty. It has no inference engine and owns
no worker threads.

An [uncertain peer operation](src/tasks/peer.rs) can receive late terminal
proof for its original request. Use `TaskRecord::effective_result` for current
input selection. The original reports and result preserve what was known at
the loss of contact. The task stays unresolved without a verified terminal.

A command checks its exact actor-local request identity before applying a generation-guarded change.
Storage commits the workflow document, discovery fields, resource reservations and exact response in
one transaction. Changed reuse conflicts; retrying the original request recovers its accepted result.
`create_exact` and `edit_exact` additionally preserve the canonical public envelope before transport
mapping, so omitted defaults and different upload identities remain distinguishable.

Enrollment approves the selected versions of existing tasks. Each later
definition records the direction that accepted it, so a settled result
can remain available after its live slot is free. A redirect keeps only
the versions explicitly carried forward. Carry also protects those tasks
from expiry. Releasing the last protection schedules another expiry check.

The [manual review](../../docs/reference/control-api.md#manual-steering)
covers live work and selected evidence at one generation. The scheduler
checks permission before freeze, at entry and during tool use. An entered
effect still needs its own terminal evidence after permission changes.

For [ongoing assessment](src/tasks/assessment.rs), the workflow selects
one authorized check and captures its named observations. Control verifies
the grant and sources before launch and before admission. A new observation
invalidates a pending proposal for that check. An unrelated report can leave
it valid. A declined review and its remaining allowance survive restart.

An automatic investigation [reserves its task version](src/tasks/assessment/operations.rs)
when the daemon accepts it. A reader can require an output the producer
was allowed to omit. Even if that producer succeeded, the reader stays
queued across conversion and restart. As with a failed producer, the
reviewer can revise the reader to use another authorized publication. Only the
accepted replacement releases the old version's claim. A frozen start
keeps its claim through a pause. A proven stop or failure before entry
releases it.

At [external entry](src/tasks/effects.rs), the worker checks the actual
frozen inputs again. A manual measurement could have entered while that
worker was preparing. Enrollment records attempts still open or uncertain
at that point. Carrying an uncertain preparation preserves the reservation
without claiming the worker entered. Results already settled can supply initial evidence without
counting as attempts. Each later entry records the comparison in the same
commit, including carried tasks and manual work while review is disabled.
Older records may lack the timing to exclude an earlier result. All checks
consult that record after settlement, redirection or expiry. The workflow
holds up to 256 comparisons and reservations. If it fills, or earlier
history cannot rule out a repeat, the owner can still direct work manually.

Use `task_rows` for one task or page with its header. A supplied generation must match.
Use `task_window` when the caller also needs workflow inputs, limits and model decisions.
A page includes decisions for its sources. A single task can also show the
decision that created it. Neither read grants access to referenced artifacts. `next_model_response` selects a
settled source for control to check. A converted planner stays held for individual review.

For a complete record use `TaskRuntime::workflow` or
`WorkflowRecord::from_snapshot` with the store that supplied the snapshot.
Decoding `WorkflowSnapshot.document` alone misses task rows, supplied values and
closed model decisions. An assertion over an empty set of tasks can then pass without
examining any of the intended work.

The [offline check](../../docs/operations/daemon.md#offline-inspection-and-backup) calls
`WorkflowRecord::verify_import` on each reopened snapshot. It compares queued work with
current inputs and started work with the values captured at entry. It checks retained
reports and model decisions without calling an executor or reevaluating a historical grant.
Both projection paths identify planners before handing the result to storage. A saved
proposal, a reply still in flight and a planner still in the queue all require review.

The daemon uses `tick_due` for eligible workflows and `process_deadlines`
for running clocks. A resource release permits an early retry. Otherwise a
busy task waits one second between attempts. Five minutes of contention
requires a decision to continue. A workflow rotates behind its neighbors
and the oldest eligible task gets the next available position. Explicit
`tick` can inspect open clocks and request a retry before its scheduled time.

The scheduler freezes eligible tasks' definitions, named input bytes, capability
generation and authority lineage. A required missing input keeps work queued. Optional producer
outputs become absent only after settlement. Resolved dynamic outcomes are checked against the
same bounded content contract before a start is committed; an oversized immutable outcome fails
without entering an external capability. The worker calls `execute` outside the scheduler. Local
preparation precedes a fresh authority check and durable external-entry intent. Enforceable maximum
resource use is charged cumulatively before entry, including nested calls; restart and task removal
do not replenish the account. Native and managed resource owners enforce their additional guards.

A workflow's accepted task, model and elapsed time ceilings bound later
policy edits. The runtime checks the generation, account revision and
currency on a separate renewal and accrues open clocks before increasing
those ceilings. The caller must authorize the independent actor. The
workflow keeps its pauses and spent maxima. Binding a separately issued
owner grant changes only future starts. The old allowance cannot be
added to the new one. Earlier dispatches still need their own grant at
entry and must fit its original ceilings.
A new policy cannot undo an elapsed time stop.
When the last task in a corrective chain settles and its requirements
are met, the scheduler keeps only aggregate counts in the active index.
An edit that could reopen the chain restores its exact failures before
checking whether execution can continue. Editing another chain leaves
those records alone.

A `TaskWindow` includes a `WorkflowCapacity` sample across all pages.
Use its wait counts together with any explicit pause. A single queued
task can need both a producer and a supplied input. The count of pending
executor releases can fall without a workflow edit.

An explicit pause, generation-capacity refusal or temporary native-path overlap before entry returns
the exact accepted start to the ordinary queue. Prepared handles drop before the executor releases
claims proven safe to release. The start keeps its request and invocation identity without charging
execution allowance. Bounded rotating selection lets unrelated work progress past busy tasks.
A refusal that cannot establish exclusive non-entry remains uncertain and retains its claims.

Before preparation, after the executor returns and during a failed worker's
reconciliation, runtime checks the named task against the same generation's
workflow metadata. The saved definition, inputs, dispatch, clocks, claims
and reports have to agree. A process can receive the same JSON null for
typed absence and for an explicit null. The saved binding still has to permit
absence. Final entry, report writes and deferral also read the other open
attempts so every clock advances together. The work index carries forward
obligations outside that selection. A point read alone cannot supply a
workflow to a writer. Runtime projects open entries and outstanding managed
selections from these rows. During an offline upgrade it also checks closed
entries against the earlier owner's complete list. Storage keeps separate
proofs for those invocations after the upgrade.

The first new start fixes the workflow's artifact workspace if a prior
start or upload has not already done so. New workspaces allow at most
262,144 records and 8 GiB. Each unsettled task reserves at most 64
outputs totaling 2 MiB. The grant and store can have tighter ceilings.
Starts preserve earlier, smaller workspaces across a change to the task
limit. Contradictory open starts prevent selecting another task.

When a command only adds work, runtime checks new aliases and allocated identities
against earlier tasks, including withdrawn ones. The graph check reads direct
producers and the proposing model task, if any. New identities cannot already
be ancestors of earlier tasks. For mixed batches, runtime uses reverse
links to find affected consumers, then follows dependency paths and correction
origins. It can stop at an unchanged settled producer once the reverse links
rule out a path to any changed definition. Even a stopped task can have
a queued predecessor.

Reopening a corrective lineage draws on its existing failure count. An edit
removes the previous contributions of moved lineages and newly adopted
results from a temporary copy of the index. Each Continue sees their
contributions at that point in the batch. Withdrawing a revised task keeps
its final correction link, so that link must still resolve without a cycle.
A refused batch leaves both tasks and counts unchanged.

Supplying input never answers a human wait. An edit can bind the same name more than once.
Runtime sends every binding in order to storage, including equal replacements. Future tasks
use the last binding. A deferred start still uses its own frozen bytes after restart.
An ordinary replacement batch can reuse the accepted task checks when each final
value fits the previous escaped byte count for that name. Runtime reads the current
metadata and input values at one generation and keeps the accepted reservations,
start proofs and activity. For a new name or a larger final value,
runtime pages through all affected consumers. It checks each definition once
with the final values, including optional and repeated slots. If there are no
prior accepted bindings, runtime also checks open clocks. A historical pause may
still need a separate policy hold. Model-authored input edits and mixed batches
also check the affected consumers against the final values.
Resume names the accepted pause generation.
Continue checks a separate policy or model hold. Singleton controls tolerate intervening
progress but still refuse a superseded decision.
Exact replay returns the original receipt before considering today's question. Authoring edits keep
their exact generation guard. A paused accepted start can outlive its original lease timestamp:
ordinary task duration is charged at entry, not while waiting for the person or project.

Failed storage operations can have committed. The scheduler retains its bounded undelivered page
until it can read which exact starts committed. An interrupted worker retains exclusive ownership
until reconciliation can establish safe deferral, terminal cleanup or uncertainty. Neither a lost
entry-commit reply nor a failed cleanup becomes permission to enter again.

For a task with tools, the scheduler reserves room for the step record before entry.
`ExecutionReporter::enter_step` checks the current pause, stop, authority and remaining
reservation under the same gate as edits. A committed position identifies one provider
turn or tool call, even if its reply disappears. A later pause can block the next call.
A definitively blocked partial conversation ends as a failure. Resume cannot replay it.

`ExecutionReporter` accepts sequenced append-only observations. Progress, output references and
terminal results have independent bounds, with capacity reserved for terminal settlement and stop
receipts before admission. A successful provider terminal must satisfy the task's declared required
outputs. A correction can satisfy a failed obligation only through explicit adoption; it never changes
the original result or the bindings of an already started consumer.

At a heartbeat or after storing progress the reporter can return
`ExecutorError::StopRequested`. Check the duration flag to distinguish an
elapsed limit from a requested stop. The executor must stop further work.
It can still clean up and submit terminal proof. A stored progress message
has already used its sequence number.

A persisted entry with no terminal proof becomes uncertain after restart. It is never automatically
entered again. Recovery returns an accepted unentered start to ordinary scheduling, preserving a
human pause and its exact frozen inputs. Cancellation
acknowledgement alone does not establish stop. Proven terminal settlement permits the executor to
release native claims. On restart, runtime loads open attempts and pages any outstanding
releases. It checks the frozen attempt and invocation against the terminal task, retries
the same release and confirms success to storage. A lost reply can repeat that release
without repeating external work.

The runtime reserves one of 4,096 positions for each live task or open
proposal source. A source occupies a single position even when it reports
a proposal before settling. A batch that closes the proposal can use the
freed position for its replacement. Neither closure nor removal restores an
admission. The separate retained row bound includes closed tasks.

Each live task keeps a [charge](src/tasks/index/load.rs) for its definition
history, checks and potential execution. A guarded change reuses the charge
for each queued task it skipped. A freeze or retry draws on the same
allowance. A required failure can still need a check after settlement,
and an unresolved planner response keeps its review slot.

A producer that settles with many waiting consumers leaves a durable
[continuation](src/tasks/index/fanout.rs). Until a consumer's page is
visited, it stays blocked on that outcome. Pages rotate across producers.
The scheduler shares its selection budget between this work and ordinary
candidates. A turn visits at most 200 rows across workflow snapshots,
tasks, supplied values and dependent edges. The separate 516 MiB budget
allows for the guarded projection of a large task and its frozen definition.
An empty dispatch list can mean the oldest join needs another turn.
The [selection](src/tasks/selection/slice.rs) keeps the prefix in memory.
A changed generation discards it. After restart the durable wake selects
the work again. Each candidate still needs current input and authority checks.

An unsettled planner reserves space for the response, its possible refusal
and a dismissal. A published proposal takes over that reserve, even if its
source is still uncertain. A stop acknowledgment leaves the clock and
terminal reserve in place.

`cancellation_actions` reads up to 200 workflows with pending stops and
checks up to 200 indexed stop candidates per poll. Each lookup, including
a retry after a competing report, spends one position. Runtime continues
from the first unread identity. It rechecks the frozen start and any
acknowledgment before delivery. A poll can return no actions while later
requests remain. Pending stops survive restart. After detail expires,
the worker dismisses a queued stop or a delayed reply only if compact
evidence confirms the same attempt and invocation.

`begin_shutdown` closes new admission and scheduling while preserving exact receipt replay, stop
requests and settlement. The host separately chooses whether accepted workers drain or remain for
recovery. Public callers use [`TaskControlService`](../control/README.md), which rechecks scoped
authority for mutations and reads.

Only resolved model capabilities may opt into structured action admission or automatic feedback;
create, add and revise refuse other capability categories before accepting any partial change.
Opted-in model tasks publish an immutable `model_response`. Accepting its output report records
pending action admission in the same transaction, so a restart cannot detach that accepted response
from its proposal. Control admits actions only after successful task settlement; an interrupted
entered source remains uncertain with its pending response inspectable.
Control reads the structured proposal, checks current authority and calls the ordinary batch
transaction. [Single goals](../../docs/reference/control-api.md#planning-a-single-goal)
use names for workers and their direct answers. The frozen schema distinguishes
these starts from earlier requests for a complete batch. Source linkage, allocated
IDs and receipt commit together. Exact replay cannot add the
children again. The authoring generation changes with edits and starts; the source task's own progress
reports do not invalidate its snapshot. A competing edit/start requires a refreshed proposal.

[Planning](src/tasks/planning.rs) tries the planner and future workers
against a copy of the account. The request keeps the affordable step count
and access choices across restarts. A fresh retry sees the cost of earlier
attempts. Admission checks known costs for the actual selection again.
Only entry can reserve resources.

A project owner can choose a model for file questions. A single-goal
planner sees `inspect` only when the reviewed folder and model still
match, the grant permits the read and the estimated cost fits. This
step gets the original goal and a question about known paths. It can
read files but receives no earlier answers, commands or write access.
Other workers can depend on its findings. A checked goal still needs
a final project worker on the planner's model after every inspection.
If the assistant's registered version changes before dispatch, the
step cannot silently switch to a different model.

[Planner context](src/tasks/authoring.rs) for edits follows the task's direct connections.
The example keeps the selected executor and the scope of any tools but starts
with a worker. A planner must explicitly ask a later task to propose changes.
The example leaves out the planner's description, inputs and output obligations.
An assessment gets a separate answer-only example. Neither path asks another
model to summarize history. Saved starts replay their original messages and schema.

The offline projection marks planners present at conversion. Automatic admission and repair
skip their responses, including replies that arrive later. The runtime checks this again
before changing an admission. Once the source settles, an authorized editor can select work
and dismiss that proposal together. Its original response remains available under its own scope.

Rejected responses remain inspectable. Explicit automatic-repair policy may admit one ordinary
feedback task for that source response; otherwise entry waits for a human decision. Model batches,
rejection streaks and failed corrective lineages are bounded. `SetLimits` changes future ceilings;
`Continue` never refunds prior tasks, model batches, elapsed time or unresolved external work.
An accepted proposal that adds future tasks resets the rejection streak; automatic feedback does
not. Failed lineage counts remain in history, but only a lineage with an outstanding obligation or
open work pauses execution. A settled optional failure alone does not prevent finish. Reaching the
model-batch ceiling still permits already admitted tasks to run; the next proposal is refused.
An explicit wait or undecided response prevents completion even when all task results have settled.
The workflow records which model rejection owns a diagnostic wait. Repair or dismissal clears only
that source's wait; it cannot replace or release an explicit pause accepted during model execution.

[Task collection](src/tasks/expiry.rs) can retire detail for one settled
root with no remaining obligations or references. Runtime retains the
outcome and the original charge. A new generation invalidates stale
selections without changing the last work time or the authoring decision.
Tasks with corrections, model decisions, protected execution or artifacts
keep their detail. The daemon calls `process_expiry` after checking
active work. A partially read scheduler page retains its generation
until the scheduler can use or discard it.

The [durable runtime tests](tests/durable_runtime/tasks.rs) use production redb storage and controlled
external boundaries. They cover exact request recovery, edit/start races, input freezing, cumulative
allowances, revocation, correction, uncertainty and shutdown. Follow the repository's
[verification policy](../../docs/development/workflow.md#choose-verification-for-the-change) for the
checks required by a change.
