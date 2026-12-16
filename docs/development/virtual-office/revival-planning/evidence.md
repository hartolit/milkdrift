# Where the two journeys hold and break

The [cases](journeys.md) supplied the expectations. Juniper-20261216 inspected and exercised
`fdee7a66027e7b5a362b65137f8221b925d3f7ab` on Windows with Rust 1.95.0. Paths below are
relative to that checkout. Only observations labelled as run here are new experimental evidence.
The [December 15 account](../../verification-evidence.md#first-workflow-and-result) is earlier
Linux evidence. Its browser timeout and later 40.7-second pass do not isolate an interval or a cause.

## From the report to another person's screen

1. **Compose.** In [CLI start and follow-up](../../../../apps/cli/src/command/workflow/start.rs)
   the session supplies executor contracts and a daemon identity. Start captures bounded UTF-8
   inline and requests finish on settlement. Follow-up reads the workflow and producer, prefers
   available plain `final_text` or the sole text output and rejects ambiguity, restriction or
   a changed implicit executor. It submits a generation-guarded add with a dependency and required
   output binding. [CanvasWorkspace](../../../../apps/web/src/components/CanvasWorkspace.svelte)
   captures a file via task-input upload. Follow-up stages a connected draft for deliberate
   submission. Both avoid inheriting tools or planner authority. The matching selectors in
   these two clients can drift. The daemon still checks the connection.
2. **Submit or recover.** [Control client](../../../../crates/control-client/src/tasks.rs)
   and the browser use [the public requests](../../../../crates/control-protocol/src/tasks.rs).
   [HTTP](../../../../apps/daemon/src/http/tasks.rs) and the authenticated
   [owner queue](../../../../apps/daemon/src/host/queue.rs) lead to
   [commands](../../../../apps/daemon/src/host/tasks/commands.rs). Exact public replay precedes
   mapping, current defaults and upload resolution. Actor, destination and canonical request
   matter. The receipt lookup rechecks inspection. The browser keeps a frozen pending submission
   in memory and can look it up or resend it exactly. A new CLI follow-up may read a newer
   generation. Recover by original key first. After browser reload discovery can find accepted
   work but an unsent draft and its in-memory request identity are lost.
3. **Allow.** [Task control](../../../../crates/control/src/tasks.rs) checks CreateRun and
   StartRun at creation, Apply for mutations other than stop and Cancel for stops.
   [Source checks](../../../../crates/control/src/tasks/sources.rs) protect actual publication.
   The [evaluator](../../../../crates/authority/src/evaluator.rs) checks the exact grant,
   actor, revocation, time, operation and resource scope. [Admission](../../../../crates/runtime/src/tasks/admission.rs)
   validates aliases, versions, prospective definitions and cycles. One redb transaction commits
   the workflow and receipt. Failure to receive the reply cannot distinguish a refusal from
   a committed change.
4. **Start.** [Maintenance](../../../../apps/daemon/src/host/maintenance.rs) invokes pending
   model admission before polling [effect workers](../../../../crates/capability-host/src/worker.rs).
   This is a bounded pass. Admission errors are logged and polling can still proceed. It is
   unsafe to assume a global drain. [Scheduling](../../../../crates/runtime/src/tasks/scheduling.rs)
   inspects a page, resolves [inputs](../../../../crates/runtime/src/tasks/inputs.rs) and freezes
   definition, inputs and selected dispatch before handing off. A missing required value waits.
   A failed producer can supply a settled outcome without satisfying a required successful
   output. A correction waits for settlement, then needs explicit compatible adoption to redirect
   future consumers. A running task may still have no entry intent.
5. **Execute.** The [registry](../../../../crates/capability-host/src/registry/execution.rs)
   acquires native claims and exact generation permits. [Runtime effects](../../../../crates/runtime/src/tasks/effects.rs)
   prepare, recheck stop, reserve duration and allowance, evaluate the current grant and persist
   entry before calling out. [Materialization](../../../../crates/capability-host/src/materialization.rs)
   reads selected bytes. The [model loop](../../../../crates/capability-host/src/model_loop.rs)
   resolves permitted tools and checks steps within one invocation. The
   [provider reporter](../../../../adapters/model-provider/src/adapter/report.rs) publishes
   response and answer outputs. The runtime checks invocation, report sequence and terminal
   output contracts. Publication verifies entry in the store transaction. An accepted POST
   alone proves none of those later facts.
6. **Return.** [Reads](../../../../apps/daemon/src/host/tasks/reads.rs) filter discovery by
   current scope, page tasks and restrict source/result bytes. In
   [App.svelte](../../../../apps/web/src/App.svelte), `observe` awaits `refreshObserved`.
   Session and list refresh run together. List refresh can then await `readSelection`.
   Generation guards discard obsolete responses. The HTTP stream emits an invalidation at
   connection and roughly every two seconds, even without a change. Resync reloads snapshots.
   List, selection, queue delay, stream delivery and render all remain plausible contributors.
   A long local record read would be relevant, but cannot attribute the original delay.

## What changes under review

The CLI's general edit path and the canvas expose future changes, wait, continue and stop.
Neither protocol nor workflow record has a protected comparison, a redirect with explicit
survivors, or a decision explaining which evidence still counts. `required` belongs to an
editable definition. In [completion](../../../../crates/runtime/src/tasks.rs) removed tasks
are excluded. Even a fresh generation cannot prove agreement about the goal.

[Model control](../../../../crates/control/src/tasks/model_actions.rs) reads the retained
structured response, rechecks Apply, cancellation and sources, and commits through the ordinary
edit owner. [Runtime model admission](../../../../crates/runtime/src/tasks/model_actions.rs)
compares the source's expected decision generation. Another task start can invalidate it even
if unrelated. SetLimits and DismissAdmission are barred. Automatic feedback can preserve the
old instructions and inline frozen inputs while dropping dependencies. A refreshed snapshot
lists at most the first 32 tasks within a 16 KiB prompt bound. It has no redirect fact. New aliases
can reset the rejection streak. A fresh-looking plan can therefore repeat an obsolete investigation.
The design needs to distinguish an obsolete premise, a malformed response and real new evidence.

For M, [remote execution](../../../../adapters/peer-http/src/remote.rs) selects catalog generations,
tracks the serving operation during observation and reports uncertainty on interrupted observation.
The [serving owner](../../../../crates/capability-host/src/serving.rs) retains its own invocation
and cancellation facts. Its scoped lookup binds the authenticated peer and request key.
The [client](../../../../adapters/peer-http/src/client.rs) already checks the returned digest
after a submission failure. The request ID derives from the invocation, but the outgoing request
also binds a deadline computed at execution. Rebuilding it with a new time can change its digest.
Recovery on the workflow daemon marks interrupted entered work uncertain.
The live reporter rejects changed sequence reuse and refuses new reports once a result exists,
including an uncertain terminal result. There is no public task command to reconcile a later
serving proof into that workflow after restart. An old timing file cannot release a claim.

For K and C the [local process](../../../../adapters/local-process/src/process.rs) uses a configured
working directory. Declared native paths coordinate access. The [Podman worker](../../../../adapters/managed-linux/src/worker.rs)
checks an owned volume mounted at `/workspace`. A path choice in the browser supplies neither
a shared project identity nor an attached project mount. [Independent execution](../../../decisions/0038-independent-host-execution.md)
and [managed resources](../../../decisions/0039-managed-resource-ownership.md) have separate
owners for good reason. Deleting a workflow result cannot prove a process or installation is idle.

## Observations on the current owners

A disposable Rust diagnostic reused the durable-runtime test request, deterministic executor,
manual clock, permitting test evaluator, production control, runtime and redb. Each case used
a fresh temporary store. The executor counts entries. Reopen dropped the original owners and
reconstructed them. This tests saved state boundaries. No device lost power during the test.

| Controlled sequence | Observed outcome | Consequence |
| --- | --- | --- |
| Ready task, Wait, bind unused text, tick | No wait left, one dispatch | BindInput clears both wait fields. Supplying data can accidentally resume work. |
| Freeze, Wait, execute saved dispatch | Failed, zero entries | Final pause check turns an interruption into task failure. |
| Freeze, Wait, reopen, recover, Continue, three ticks | Zero recovered, zero dispatched, still Running, unentered, zero entries | Recovery skips the paused start. Normal scheduling selects queued tasks. Resume leaves this start stranded on that path. |
| Freeze, reopen without pause, recover and execute | One identical dispatch, one entry, Completed | Preserve exact redispatch when non-entry is known. |
| Reissue original creation after each reopen, then change title under same key | Identical receipt, then idempotency conflict in both cases | Keep replay independent of later generations. |

### Why a rolling window needs different accounting

[WorkflowLimits](../../../../crates/blueprint/src/task.rs) defaults to 256 admissions and refuses
more than 4,096. Removed tasks remain charged. New model batches also have a 4,096 ceiling.
[TaskRuntime::save](../../../../crates/runtime/src/tasks.rs) serializes the whole record, including
removed tasks, checks [remaining document reserves](../../../../crates/runtime/src/tasks/capacity.rs)
against 256 MiB and, while any work is pending, budgets 2 MiB of output per lifetime admission.
[redb](../../../../adapters/redb-store/src/task.rs) replaces the whole snapshot, credits existing
output usage and [checks capacity](../../../../adapters/redb-store/src/task/capacity.rs) including
pending writes and retained physical bytes. Default history capacity is 1 GiB, separate from
[receipt limits](../../../../crates/persistence/src/task.rs). Workflow pages decode snapshots.
Scheduling, model admission and recovery also reload records. A short wire page alone cannot
bound this work independently of history.

Run here with task ceiling 4,096 and default storage. Leave one required input absent. Add 32
copies of the same small task and remove 32 unstarted tasks per pair of edits. No outputs or
external work. After each selected pair measure the serialized JSON document as in save and the
median of 11 sequential `TaskRuntime::workflow` reads including decode and drop, debug build.

| Lifetime admitted | Queued | Document bytes | Median read in microseconds |
| ---: | ---: | ---: | ---: |
| 1 | 1 | 2,674 | 437 |
| 33 | 1 | 31,299 | 4,499 |
| 257 | 1 | 232,098 | 29,837 |
| 481 | 1 | 433,026 | 57,271 |

The first run stopped on storage refusal. A second run recorded the boundary. The batch from
481 to 513 refused and left 481 saved. Output reservation alone would reach 1,026 MiB.
The boundary depends on batch size and workload. Validation also refused 4,097. The first
run's median at 257 was 111,045 microseconds. Machine load and debug overhead vary. These
are record sizes and local reads. Disk consumption, release throughput and browser latency remain unmeasured.
A flat cost at fixed active work with correct replay would have favored keeping this representation.
The increasing bytes and early refusal make a cap-only fix untenable.

### Can an authorized proposal erase the test for success?

Kite's counterexample predicts that removing the last unstarted required comparison can make
the workflow complete. Refusal would have favored using existing required flags as protection.
A second case of the Rust diagnostic reused [the model admission fixture](../../../../crates/control/tests/model_admission.rs).
Keep its permitting test actor and structured-response executor. Add a required comparison with
one missing supplied input and no consumers alongside the opted-in planner. Give the planner
a valid current-generation batch removing that task by exact version and requesting Finish.
Publish the response, settle and run production `process_model_admissions`.

**Observed** · Before admission the comparison was required and queued. Admission was Accepted,
the comparison was marked removed and the workflow became Completed. No provider was called.
This is permitted editing under today's contract. It disproves the stronger claim that task
requiredness protects an owner's checks during automatic reconsideration. It says nothing about
the likelihood of an actual model choosing those changes.

## Reuse decisions from Git

Inspected the local tracking ref `origin/codex/daemon-projects-and-environments` at
`0e330408`. Its merge base with main is `bf7f74d0`, before the first-workflow changes under
review. These are source and test readings only. No branch code was merged, built or run.

- [Projects, bbae7a6f](https://github.com/hartolit/milkdrift/commit/bbae7a6fb5199f4e6e57f8275b48f65b5c539ad6).
  `crates/control/src/tasks/projects.rs` resolves guarded defaults, explicit empty access and
  write consent. The daemon's project commands and `adapters/redb-store/src/project.rs` separate
  creation intent from filesystem creation and settlement. Daemon project tests cover conflicting
  aliases, restricted views, replacement and ambiguous creation. The managed worker's
  `project.rs` and pin helper bind a verified descriptor at `/project` and check actual mounts,
  mapping and cwd. This depends on native identity, project authority, settings generations,
  workload claims, process profiles, managed lifetime and platform support. Reuse those constraints
  and refusal cases. Decline mandatory project creation for text work, preset digest changes by
  default and automatic adoption of the branch's physical schema 21 and control 3.4.
- [Pause, 1225fa0e](https://github.com/hartolit/milkdrift/commit/1225fa0ea7849e185f106d69e04cdabc5e6e68ee).
  The admission diff removes implicit resume and distinguishes control generations.
  `effects.rs::recover` defers proven unentered starts through the queue and treats duration
  evidence conservatively. `recovery.rs` retains failed handoffs. Scheduling, occupancy,
  worker dispatch, native contention, host cleanup and the public entered flag change together.
  Lifecycle, fault and effect-worker deferral tests cover restart, pause during preparation,
  contention, revocation and cleanup uncertainty. Adapt the lifecycle as one unit to current
  callers. Copying only the wait fix strands starts. It follows projects, assumes the changed
  contracts and moves control to 3.5. It does not solve whole-history scanning.
- [Saved authoring, 6c34677b](https://github.com/hartolit/milkdrift/commit/6c34677b5c1a172a04c6add44f53a08274ffc09b).
  `crates/blueprint/src/authoring.rs` permits incomplete choices. Control's
  `tasks/authoring/construction.rs` checks selected scope, edited sources and predecessor
  choices. `run_authoring` binds sketch and workflow generations. Storage protects sources and
  accounts separately for sketches and positions. Daemon saved-authoring tests exercise subset
  admission, refusal and reopen. Useful lessons are explicit predecessor selection, success
  versus settlement ordering and source protection. The full path also needs project bindings,
  blank workflows, changed dependency readers, topology, position storage, control 3.6 and
  physical schema 22. It solves interrupted drafting, a different need from resuming accepted
  work. Leave unsent edits local. Revisit if real use shows unfinished drafts are the obstacle.

The branch's physical 22 and main's **internal** 22 are different dimensions. A numeric
match cannot select a reader. Main's [schema](../../../../adapters/redb-store/src/schema.rs)
is physical 20, internal 22. The [public protocol](../../../../crates/control-protocol/src/lib.rs)
is 3.3. No tracked redb file or running process named `milkdrift-daemon` appeared in the narrow
local check. No live stores were opened. This does not inventory deployments or justify discarding
active work. Known consumers include CLI, Svelte, independent JSON clients, the connected harness,
operator examples and peer hosts.

## Focused checks run here

Rust 1.95.0 on Windows, December 16–17. Built daemon, CLI and process helper using the workflow
prerequisite build. All test targets below used all features. Build warnings included unused
imports, variables and a dead function. These were ordinary builds, without a strict warning gate.

| Target and selection | Passed | What the assertions establish |
| --- | ---: | --- |
| runtime · durable_runtime | 50 | Includes stale proposal rejection, adoption and frozen inputs. The child-entry fault test distinguishes a pre-commit retry from a lost post-commit reply with zero re-entry. Acknowledged cancel plus restart kept 5,000 ms charged and the dispatch unchanged. |
| control · model_admission and task_authority | 8 + 1 | Pending immutable response, fault recovery, scoped refusal and explicit wait during rejection. The latter does not bind unrelated input. |
| redb-store · task_workflows | 10 | Lost commit reply, exact replay, artifact accounting, reserved stop and settlement, older schema refusal. |
| CLI · automation filtered to follow_up | 3 | Named answer, lost reply guidance without resubmission and refusal of changed or unavailable choices. |
| daemon · control_plane, three selected cases | 3 | `tasks::exact_requests_missing_inputs_and_frozen_file_bytes_survive_restart`, `model::controlled_model_receives_selected_text_and_uploaded_file_and_retains_its_response` and `streams::task_stream_cursor_is_actor_bound_and_resynchronizes_after_restart`. |

**Negative result** · The separate `connected-tasks check` stopped during setup on both a relative
and an absolute new root. Authority rejected the filesystem scope. [Fixture setup](../../../../tools/evidence/src/bin/connected-tasks/setup.rs)
puts native paths into grant JSON. The [authority reader](../../../../crates/authority/src/model/resource.rs)
rejects backslashes and provides a canonical host-path conversion. This mismatch is a likely
explanation. Do not relax the reader. The three loopback tests above passed independently.
No successful connected binary journey, browser timing attribution, real user, paid model,
remote deployment, physical host recovery or attached Podman qualification is claimed here.
A repeated two-client timing with unchanged daemon intervals and growing display delay would
shift optimization to refresh and rendering. The capacity and pause findings would still stand.
