# Status

Milkdrift has a durable daemon-owned task workflow exposed through the CLI, public JSON requests
and a standalone Svelte client. [Roadmap](roadmap.md) describes the authorized implementation.
User acceptance and a deployed end-to-end operator journey remain open.

## Implemented now

People and permitted models use the same guarded commands to create work, add tasks, supply text or
captured text files, revise queued definitions and adopt corrections for future consumers. Explicit
dependencies and named inputs determine readiness. Starts freeze instructions, selected inputs,
capability generation and authority; later edits preserve those facts. Failed work remains failed,
and a stop request remains distinct from proof that execution stopped.
The owner can opt into [manual steering](../operations/daemon.md#review-a-change-of-direction)
on the same workflow. A person can review the impact of a redirect, retain
independent tasks, protect a verifier and its inputs, approve the actual
evidence and finish. The CLI and browser show the same current direction
and recent request keys for the signed-in actor. With a separate [assessment grant](../operations/daemon.md#leave-a-review-running),
an owner can allow an external reviewer to investigate or correct failed
work while clients are away. Both clients show the gap, the last decisions,
charges and the reason a check is waiting. The request separates advice,
task changes and any offered method choices. A complete but unusable reply
can spend one authorized round on a format correction. An uncertain review
keeps its place until resolved. The owner still chooses whether to adopt a
correction or finish. An open check directs the viewer to inspect
the evidence. For a verifier with several outputs, compare the named
publication with the required verdict. The daemon checks the actual bytes,
sources and current authority at approval.

The preview distinguishes direction membership from a request to stop.
An owner with current withdrawal permission can end a review even after
a grant change prevents funding new work. The reviewer loses implicit
access to a reader when its owner replaces the definition. Explicitly
chosen evidence remains available under its own permissions. Changing
the name and verdict together preserves spending, including on a later
replacement that restores the original verdict.

A direction can include an authenticated peer process visible to the
reviewer. That choice uses the selected peer generation and does not
grant tools or access to a local project. If a local process sees a stop
while reporting progress, it can still prove cleanup. A missing terminal
report keeps the outcome uncertain.

The daemon waits for changes and deadlines. A slow safety check looks up
the first pending work of each kind. It can deliver stops and account for
elapsed execution time even when every execution slot is occupied. A busy
resource can be retried on release or after one second. After five minutes
of contention the workflow asks for help before retrying.

The CLI and browser show the limits and waits across a workflow's
task pages. With detailed daemon health access they also show how much
space across all workflows is already committed to accepted work.
A [storage manager](../operations/authority.md#storage-management) can
raise shared history and receipt ceilings within fixed maximums. The
approval preserves existing spending and holds. Each approval reserves
space for the next one. Exact receipts can keep submitted text.

An independent operator can [preview and change retention](../operations/daemon.md#review-workflow-retention)
across workflows. Fresh stores start at 30 days and sources before physical 41 wait for
approval. The CLI and browser show how many tasks have left the detail window.
Search covers retained tasks. Collection keeps compact evidence, spending and
exact command receipts. Tasks with unresolved effects, artifact references or
other protected evidence can stay indefinitely. Project files and independent
artifact publications remain in place.

Each accepted supplied input now has its own stored value. If an edit replaces the same
name twice, future starts see the last value. Both bindings remain in history and count
toward storage. Clients still read the current value and each start's captured inputs.

An operator can generate a first daemon configuration from a reviewed endpoint profile. The CLI
can start one task from instructions and optional UTF-8 text using a sole or explicitly selected
executor. With a model that supports proposals, [`workflow start --delegate`](../../apps/cli/README.md#delegate-a-workflow)
and [**Delegate this workflow**](../../apps/web/README.md#start-with-a-goal)
let the model split a goal into connected tasks. For [one goal without
attachments](../reference/control-api.md#planning-a-single-goal) the planner
can select the project, name dependencies and give each worker a completion
criterion. The daemon limits the plan using remaining task slots and
known worker costs, including project tools. Unknown costs or time spent
after planning can still prevent a start. A command check requires a successful final process call.
Text criteria still depend on the worker's judgment. Accepted work runs within
the existing grant and limits. Both choices enable format retries and the
browser lets the owner turn them off. Ongoing assessment needs a separate grant.
Fresh clients can discover the workflow and read its results. Both the CLI and the browser
can add a model task using a completed answer as its input. The daemon chooses the
named answer for both clients after checking access.

An ordinary project workflow can [pair a tool helper with a second model](../guides/local-model-endpoint.md#reuse-a-tool-helper-and-a-second-model).
A saved method can repeat those choices with new inputs. Each model
receives the evidence selected for its task. On Linux a project owner
can also choose a **Tool assistant** once. A single-goal planner can ask
that model to read files and report findings. Other steps, including a
required final check, stay on the planner's model. The assistant is off
by default. The project choice does not redirect existing tool calls.

Configured external processes and models perform tasks. Authorized models can
propose future work. Control checks the proposal through the ordinary admission
path and records the original response and exact receipt. Invalid proposals
remain inspectable and wait, or create a bounded feedback task
under explicit policy. The capability host supports bounded model/file/process tool calls with
authority checks at entry. Workflow admission, concurrency, execution time and corrective lineages
have cumulative limits. Completion requires an explicit finish condition and satisfied work.

For a writable Podman project, an owner can choose **Run project checks**
or [`--check-project`](../../apps/cli/README.md#require-a-project-check).
Use it directly or combine it with delegation for a single goal without
attachments. Each planned worker gets the original goal, its step and
the answers it requested. The [last project worker](../reference/control-api.md#require-the-final-project-check)
must follow all other project work. Its image must include the
[project tools and checker](../../tools/project-worker/README.md). It
can inspect files, edit and retest within the call limit. A required
[check result](../reference/control-api.md#project-checks) records which
worker result passed. It covers only the checks supplied by the operator.
If the planner asks for a decision, start a new goal with the answer.

In the [Nightwatch trials](../development/verification-evidence.md#nightwatch-with-a-reserved-check)
one of five direct runs passed. The host blocked the other four. A
separate delegated plan produced a passing project. An independent
rebuild established that result. Without an owner requirement, a planner's
`check` step can still end on a successful command without certifying the final project.
In [one trial with the requirement](../development/verification-evidence.md#nightwatch-with-a-delegated-check),
Qwen planned the work, corrected a failed check and completed the goal
unattended. An independent rebuild agreed. A [second delegated run](../development/verification-evidence.md#nightwatch-with-stable-task-inputs)
reused most of its input through the endpoint cache but blocked on a
leftover executable. The final verifier could edit source and run checks
but could not remove that file. A clean copy of the source passed
independently. The submitted project failed.

An operator can now enable [temporary builds](../../tools/project-worker/README.md)
on a compatible Podman image. A model with ordinary command access can
choose a separate build tool. It can compile and test in one copy while
the original stays read-only for that call. A verifier can
check the existing project first and retain a short failure excerpt
when earlier messages leave its context. In the [third delegated run](../development/verification-evidence.md#nightwatch-after-temporary-builds),
Qwen made its own copies, corrected a compiler error and left a project
that passed independently. The next request exceeded the input budget
before the verifier could start. The workflow remained blocked.

Exact request replay and changed-request conflicts survive restart. An authorized client can
also check the original JSON and destination against a receipt without resubmitting work.
The current grant must allow inspection of the saved workflow before the daemon
discloses a conflict. New model requests require the fresh marker. Use a named
input to carry an answer to another task.
Authorized discovery, paged task summaries, labelled text previews and bounded result downloads
let a fresh client find retained work without a local recovery file. Discovery omits large
input/result bodies. SSE messages tell clients to refresh authoritative snapshots.

The Svelte client connects with an address and credential, learns the daemon's stable identity and
refuses an unexpected replacement. A shared daemon name and authorized rename persist across
clients and restart. The workspace presents tasks, text/file sources and result connections on a
canvas with pan, zoom, fit and an accessible list. Task editing and result reading share space
with the interactive graph. Desktop details sit beside the graph. Small screens offer an
expandable sheet below it. **New workflow** focuses the instructions.
**Resume draft** returns to the unsent workflow and its project. A project filter
offers a separate choice to create work in that project or without one.
**Follow up on this answer** prepares a draft connected to a named output.
A readable completed correction can be compared with the original without
changing either answer. Started tasks link back to their inputs. The visible **Model or agent** choice
uses daemon-configured capabilities. Explicit submission accepts related changes atomically.

Adapter-owned authoring metadata supplies input slots, output ports and configuration generations.
The task editor shows whether a model can propose tasks or use tools.
For ongoing review the client distinguishes models that can submit a proposal
and explains required write permission before previewing the objective. The daemon checks those
features before accepting a new or revised task. An answer can still support a manual follow-up.
For a completed model task with command access, reviewers can compare the
answer with the host's record of which calls failed or succeeded. The task
can opt into sharing an excerpt from the last command. The browser flags
missing calls and unsuccessful last calls when the full report fits the
visible preview. The reviewer still judges whether this proves the objective.
The review shows which tools each visible model result could use. A task
with no tools can describe a fix but cannot apply it. Repeated copies of
the same response fields can share prompt space. When a prompt is too
large, the [model adapter](../../adapters/model-provider/README.md#fit-the-available-context)
can link repeated evidence and keep older command output by reference.
If necessary, it can replace the arguments of older successful process
calls with their size and digest when it can verify the output. The
latest tool round stays intact. If the required context still cannot
fit, the task reports the byte shortfall before sending the request.
Shared admission validates connections to declared future outputs or actual retained named results,
including source permissions and correction compatibility. Contextual actions expose prospective
edits, correction, stop, removal, wait/resume, completion, limits and proposal dismissal. Exact pending
requests and up to eight dirty drawings remain scoped in memory to the daemon and actor. Conflicts
retain the drawing for review; lost replies offer exact recovery. Layout has no scheduling meaning.
After a rejected cursor or a first hint without a prior position, the
browser rechecks access before reusing earlier results, queued method
uses or folder choices. A permitted draft can survive that check without
restoring a folder the daemon no longer offers. **Check workflow
access** lets the user reopen a draft whose workflow is outside the current
views. A refusal removes that draft. A delayed page read cannot overwrite
a newer answer selected by its receipt.

The task scheduler uses the existing external preparation, final-entry and effect-lifetime owners.
Durable native path claims coordinate declared reads/writes, including aliases and uncertain writers.
Local artifact materialization checks the task actor's current read authority. Storage reserves
settlement/control headroom before ordinary admission. Independent direct invocation, authenticated
execution hosts and managed-resource generation/lifetime protections retain their own boundaries.
Managed editing claims stay with the use that acquired them. A historic grant
cannot transfer one to a second writer.
For a bound peer execution the daemon can recover an interrupted observation
after restart, even if it missed the acceptance reply. It can settle the old
clock without retrieving expired output. An authorized reviewer can
[check again](../operations/peers.md#check-an-interrupted-workflow-task)
after automatic checks stop. Unbound historical operations and contradictory
evidence still require independent investigation. There is no override that
can declare success or release a physical hold.
Execution time includes simultaneous open attempts; uncertainty and restart do not refund spending.

An explicit pause survives supplying inputs, unrelated edits and restart. An authorized resume
names the pause. It leaves policy and model holds intact. A frozen start can return to the
queue before entry, preserving its selection and inputs. Entered work can still finish.
The local model loop checks every turn and tool call. A pause between calls ends the partial
task with its reported evidence. Resume cannot automatically repeat those effects.

## Limitations now

A required flag alone still allows authorized removal of a queued task.
For a consequential decision, [protect the check](../operations/daemon.md#review-a-change-of-direction)
and require the original owner's approval of the evidence.

Workflows have finite lifetime admissions. Each unfinished task reserves output space.
Changing a task limit leaves the saved workspace ceiling in place. Earlier,
smaller workspaces can still run out of bytes or output slots. Raising the
task count alone cannot provide more space.
An entered producer draws only on its own allowance. Settled outputs count toward retained
storage and pending writes keep their charge until they commit or abort. Workflow lists
and worker selection use compact headers. Opening one task fetches that row and the
workflow metadata. The canvas reads one page at a time. Each search can fetch up to
50 tasks across workflows. When checking large or numerous publications,
[search yields sooner](../reference/control-api.md#reads-pages-and-streams) to
let other requests through. Continue to the next page even if no matches appeared.
Control checks just the referenced producers and correction inputs before an edit.
Selecting a proposal reads the workflow metadata and candidate sources. Ordinary
input replacements can skip the task rows when each final value fits its previous
escaped byte count and the workflow has a current input acceptance. For a new or
growing value it checks just the definitions using that name, including optional
slots. The first supply or a cutover with only observed inputs also requires the
open clocks. Mixed edits check the affected consumers, dependency paths
and correction lineages. An edit that can change the whole active graph
can still reach every task in it. A settled producer outside the changed
paths supplies its retained output without a scan of its predecessors.
When a batch only adds independent tasks, runtime checks their direct
producers, any proposing model, open starts, inputs and identity collisions.
Reopening a correction lineage keeps its earlier failures.
Issuing a pause, resume, continuation or finish request on its own reads the
open attempts. An individual stop or dismissal also checks the named task.
Worker preparation checks, return and failed-worker reconciliation read the
named task. Scheduling uses the work index and rechecks direct sources.
Large joins can take several turns. Each shares a 200-row and 516 MiB
selection allowance across workflows. A change to the workflow invalidates
the partial read. Final
entry and report writes include the other open clocks. Startup checks open starts and
the terminal tasks still awaiting executor cleanup. Recovery retries the
same release after an interruption. Acknowledged tasks need no further scan.
Storage commits changed task rows, new input bindings and workflow metadata together
with the receipt. Definition versions, frozen starts, preparation and entry decisions,
ordered observations and results have separate immutable records. Storage also
checks the original step reservation and every earlier call before appending a
new model or tool step to the live row. A task read still
assembles that task's full history. An existing database with a second hard link cannot open under
either name. [Offline copies](../operations/daemon.md#offline-inspection-and-backup)
also require independent files for artifacts, uploads and execution work.

On Linux, people with [project permission](../operations/authority.md#project-folders)
can attach existing daemon folders, group workflows, review effective access and change
defaults for future tasks. The CLI and browser also support standalone tasks. A project-aware
host process needs explicit write permission and a pinned working directory. File-only tasks
can use read-only scopes. Registration leaves files in place, including edits made outside
Milkdrift. Selecting an [installed Podman worker](../operations/managed-linux.md#use-a-project-folder)
gives a bounded command read-only or writable access to the whole folder at
`/project`. Ordinary worker invocations still use installation-owned volumes.

The owner found earlier interactions overwhelming. Controlled fixtures exercise task submission,
reconnect and follow-up. Whether a person can use the current setup and complete real work
without consulting the underlying contracts remains open.
Adding a model or process requires operator configuration, grants and daemon restart. Browser drafts
are memory-only and disappear on reload or disconnect. A new workflow requires its first task.
Rename receipts have a fixed capacity of 1,024; at capacity new renames refuse while reads and exact
replay remain available.

[Shared methods](../reference/control-api.md#shared-methods) support nested procedures
on one daemon. A queued use can pick up new wording until activation. A changed
interface or broader effects require review. The CLI and browser expose source
generations, pending uses and local edits. Activated tasks share the workflow's
existing account and pass their actual outputs to later tasks.
With ongoing assessment of the objective, an owner can offer up to eight
uses to a reviewer. Each review can select one offered use, including a
nested method. The owner still creates the workflow, chooses the offers
and decides whether to finish.
Each waiting use keeps room for withdrawal, including at the receipt and
byte ceilings. Receipt history still limits new saves and activations.

Persistent execution-host connection administration is absent.
An explicit search checks up to eight pages at a time and may link
directly to the first matching task or answer in a workflow. Live refresh
rechecks only the current page. Search has no advanced index. These gaps do not authorize the former sprint's remaining features automatically.

A separate actor can [renew the approved workflow account](../reference/control-api.md#renew-a-workflow)
from the CLI or browser. Ordinary limit edits stay within that account.
Renewal keeps prior spending and pauses. A reviewer can explicitly bind
a newly issued owner grant for future starts. Earlier starts keep their
original authority. A workflow can
retain 16,384 task rows, including removed tasks. At most 4,096 tasks can
be live. Unresolved proposals and pending executor releases can each limit
new work until reviewed or confirmed. Byte limits can bind earlier.
A [host-wide limit](../operations/daemon.md#configuration-and-startup)
can also refuse an addition when another workflow has reserved the last
slot. The refusal identifies the affected limit. A pending executor
release still consumes a reservation.

The same objective can continue across renewals. Definitions carry their
accepted direction. Releasing a carry, protected check, dissent or assessment
reference wakes collection after the last hold ends. A reviewer can compare
distinct settled results and revise a never-started reader after a failed
publication. The reviewer sees entry separately from a frozen selection.
An active review can keep that reader through a higher limit or a change
of approver. A new reader cannot require a publication already omitted.
Workflow-wide comparisons remember attempted operations across redirects.
Grants stay with the approved check, and exchanging names keeps each
requirement's spending. If a proposed ceiling is too low, the preview
can report the rounds already charged even after a grant disappears.
Earlier operations without comparable evidence or
ambiguous earlier grants can require manual work across every check.

The daemon opens fresh or verified physical 49 stores. Earlier graph and
controller implementations are retired. For supported [task store versions](../reference/versions.md),
the [offline check](../operations/daemon.md#convert-a-stopped-task-store)
preserves the source, guards a private copy and compares accepted records.
Missing input history, project membership, method origins and worker permissions
stay absent. Older planners can require individual review.
The store indexes
dependencies, captured artifacts, supplied uploads, leases and settlement times.
Once a corrective chain has no live work or unmet requirement,
its failure count leaves routine scheduler reads. Reopening the chain
requires that stored count, including when it was zero.
Large fan-out updates keep a durable page position. A consumer
waits until its page has been checked and runtime has rechecked its inputs.
Busy retries, time accounting, stops and proposal dismissals have protected
space. Reserved actions retain the editor's exact retry key.
Settled producers retain their
entry proofs outside the workflow's open list. Runtime and storage can
replace one eligible settled root with compact evidence while preserving
its identity, spending and receipts. The daemon checks one settlement
per turn after a 30-day delay on new stores. Conversion preserves the retention
policy from physical 41. Earlier sources start with collection disabled. Artifact content remains in place.
Subsequent changes to pauses,
waits, limits, finish requests and model decisions have a separate history.
The offline check reopens its copy and compares dependencies, frozen execution decisions,
reported results, charges and model receipts. It also checks the records that must
remain unchanged, including host identity and peer holds, and rechecks the copied files.
File owners can [resume an interrupted conversion and activate the verified
copy](../operations/daemon.md#convert-a-stopped-task-store). Activation keeps
the original database intact and fences its root before releasing the new one.
The operator must still quiesce the old installation and verify external ownership.
The expanded Controller preset changes its grant digest. Old frozen grants
can refuse later entry. Follow the
[upgrade guidance](../operations/daemon.md) and retain matching binaries/configurations for old work.
Generic managed lifecycle operations lack an enforced total deadline and refuse bounded task/peer
entry; their independent administrative owner remains available.

Models remain external capabilities. Controlled model tests establish plumbing within their bounds,
not real-model quality, agent interoperability or paid-provider support. Native model file tools
require Linux and bounded UTF-8 content; one model/tool task allows at most 16 tool calls within a
finite request envelope. Linux evidence does not qualify other platforms. Phone-sized browser checks
do not establish physical-phone or deployed HTTPS operation.

## Current validation/evidence snapshot

The [Linux review and recovery checks](../development/verification-evidence.md#review-authority-and-recovery-on-linux)
at `b8449ee8` passed the strict gate, 1,600 automatic Rust cases and all
ten manual cases. Web checks included 292 unit tests and 57 Chromium
cases. After a lost reply the CLI verified the receipt and revised
a reader to depend on the accepted task. The browser opened that
same off-page answer without submitting again. After exchanging
check names the owner saw which grant was historical and which
requirement had already spent a round.

The interrupted investigation kept its original receipts, late peer proof,
dissent and failed tasks. A real project worker read a disposable folder.
With unrelated intervals the comparison stayed blocked. With matched
browser evidence the owner approved and finished, then reopened under a
new direction that required fresh approval. A deliberately mixed pair
failed verification. A concurrent run exceeded the twelve-second peer
wait. With the same binaries and limit the quiet repeat passed. All four
runs confirmed installation removal and service shutdown. Earlier
timeouts still lack removal receipts.

Both ordinary and steered workflows reached 8,192 admissions through two
renewals and expired 8,161 tasks. The pinned evidence remained available.
A stop cancelled an entered process while a second remained held.
A late stop preserved a completed report and its charge.
Receipts still grow. In the [pressure trials](../development/verification-evidence.md#growth-and-competing-requests)
stops and new tasks reached the queue during discovery. Reading a large
workflow can still take many turns. The cause of the earlier 40.7-second
return including setup remains unknown.

Earlier [Windows observations](../development/verification-evidence.md#durable-pause-and-one-off-return)
cover a different revision. The Linux tests used disposable identities,
separate clients on one machine and controlled providers. Human acceptance,
physical second-device operation and hosted CI remain unverified.

[Verification evidence](../development/verification-evidence.md) owns exact commands, reports,
source identity, earlier negative results and qualification limits.
[Current contract versions](../reference/versions.md) remain checked against their owners.
