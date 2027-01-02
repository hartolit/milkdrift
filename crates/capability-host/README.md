# Hosting external capabilities

This crate connects the durable runtime to live implementations of `CapabilityAdapter`. The
runtime decides which work may proceed and records what happens; the host owns registered adapter
generations, execution permits, and workers. Start here when changing that connection or implementing
an adapter. Operators configure existing adapters through the
[daemon guide](../../docs/operations/daemon.md).

Ordinary task, direct client and serving-peer execution share exact-generation acquisition, preparation,
and one-shot entry. Runtime atomically commits task entry and cumulative resource accounting; this crate's
serving owner commits direct/remote acceptance and entry. Ordinary builds expose no `execute_exact`
shortcut; test-support helpers exercise preparation without a durable owner. Public direct calls
use the [independent execution recipe](../../examples/operator/README.md#independent-execution-hosts).

`PeerService::prepare_client_invocation` turns explicit client choices into a reviewable request
using the current authorized catalog and durable clock. Clients need no snapshot/hash construction
or private profile rules. This performs no adapter preparation or execution: submission and final
entry still recheck their own authority and lifecycle boundaries.

For model calls, the host checks the [request document](../model/README.md)
when preparing a direct request and again before accepting a new submission.
An invalid inline document or direct upload leaves the request key free.
A peer can supply the document as an artifact after acceptance. The adapter
checks those bytes during preparation. A refusal then leaves a failed
execution with its original receipt and no provider call.

`DirectInputSelection` freezes explicit inputs. Ordinary task dispatch retains its real workflow
coordinates in `AdapterInputSelection::Task` and uses the same bounded materializer as direct work.
The accepted request carries the exact input bytes or immutable artifact references; no adapter
reconstructs a workflow history or causal manifest. Serving output names the real host invocation,
while task publication uses its owning workflow's durable entry proof and frozen artifact allowance.
Pending and committed output both consume that invocation's output ceiling.

The daemon configures `StoreInvocationDataAccess::with_task_authority` so local task artifact reads
check the accepted actor's grant against actual stored identity, sensitivity and byte count before
releasing content. Permission to invoke a capability alone does not grant artifact access. The final
execution check also rejects replacement or revocation of the frozen grant. Direct and peer inputs
keep their separate serving admission. Per-file and aggregate materialization limits remain with
this bridge and the configured adapter.

The daemon installs one durable native-directory claim store and supplies protected operator
paths. Project tasks retain the accepted directory identities, requested paths and physical
targets. The host checks them against the current filesystem and protected paths at preparation
and entry. A replaced directory, retargeted alias or escaped subdirectory refuses entry.
Native directory identity checks currently require Unix.

An adapter that can modify a configured working directory declares it through
`CapabilityAdapter::native_write_directories`. This includes process tools a model could choose
later. For work without a project, the host claims those directories alongside the task's file
permissions. Only the original task permissions reach file tools, even if a configured process
can write to a directory the task can only read. A configured host process needs the selected
project's whole writable scope and may not add another directory.

A Podman project selects one local managed worker generation for `workspace.execute`.
The worker receives the whole project as read-only or writable at `/project`. A model can
call that same worker through its admitted process tool. Each call checks the parent task's
native claim and the selected generation again before entry. The managed installation also
protects the worker's own working volume, even for read-only project access.

A model can describe work it never ran. The tool loop records process outcomes
from settled adapter reports before returning feedback to the model. A successful
model task with process access publishes those outcomes independently of its
answer, even when it never used a command. An uncertain process still prevents
normal settlement. To include a bounded excerpt from the last process, declare
[command results](../../docs/reference/control-api.md#command-results) with the
documented media type. Check what that program prints before sharing its result.

A worker that requires `successful_command` also needs a successful final
process call. The host takes the status from its own observations. Earlier
successes cannot hide a later failure. The small receipt contains no command
text and gives no verdict on the worker's instructions.

An overlapping writer blocks readers and writers, including callers using symlink aliases.
Workflow tasks wait and retry the frozen start through bounded scheduling. Direct and peer
invocations refuse contention before entry. Claims survive host loss and uncertain results.
The task or serving owner releases them on settlement or when it can prove non-entry and
return the work to its queue. These claims coordinate declared Milkdrift work. Trusted native
tools and other programs can still change files outside that coordination.

## Follow one task

The daemon's [capability construction](../../apps/daemon/src/host/capabilities.rs) loads validated
process/model profiles, creates adapters with explicit data and secret ports, registers descriptors,
and refreshes health. Registration calls `authority_requirements` and `start` before publishing the
generation. Re-registering the same descriptor replays the existing registration; it does not replace
the live adapter. Changed facts need a new descriptor revision.

For task editors, `CapabilityAdapter::task_authoring` supplies a `TaskAuthoringContract` with the
configured input slots and actual output names. The host validates and captures this finite map
at registration, then includes only permitted operations in `GenerationView::task_authoring`.
An adapter without metadata offers no direct connector choices. This read model carries no
credentials or execution configuration and grants no authority. It remains separate from the
hashed capability descriptor, so adding editor metadata does not change retained selections.

The runtime reaches the host through `TaskExecutor`. The following shows the local runtime path;
the [serving owner](src/serving.rs) supplies the remote durable acceptance boundary.

```text
task requirement
  -> host: match current descriptors, evaluate authority, check health/capacity
  -> runtime: persist the task start, exact selection and frozen inputs
  -> runtime: recheck the exact attempt/lease and current authority
  -> host: acquire exact-generation permit, prepare local data, derive resource bounds
  -> runtime: recheck authority after preparation
  -> runtime: atomically commit final entry, managed holds and cumulative resource usage
  -> adapter: consume prepared entry, enter external work, report observations
  -> runtime reporter: durably accept observations and update the owning task state
```

Resolution returns a selection, not a held permit. The later claim can fail if capacity or the
exact generation is gone. No entry or cancellation path substitutes another generation. New
resolution considers the highest non-draining revision per identity and ranks eligible candidates
by configured priority, capability identity, then revision. Missing, unavailable, or stale health
prevents new selection. The daemon periodically refreshes current generations using its boundary
clock; adapters must return that supplied timestamp.

A workflow peer adapter must first call `AdapterReporter::bind_peer`.
A refusal prevents staging and submission. Subsequent
[observation](../../docs/operations/peers.md#check-an-interrupted-workflow-task)
does not need a new execution permit.

## Implement an adapter

`ModelToolLoopAdapter` composes the configured provider adapter with the task's explicit `tools`
selection. It owns conversation turns, tool execution and final reporting inside one entered task;
runtime alone creates or schedules tasks. A task without tools keeps the ordinary single-request
path. A task with tools reserves the complete maximum conversation before its first request, using
the provider's profile-wide token/charge ceilings and the configured process tools' enforceable
duration/output bounds.

In an ordinary task with only process tools, the first tool description gives the shared call
limit. The descriptions stay the same between turns so a provider can reuse the beginning of
the conversation. If a reply requests several calls, the host runs them in order and includes
`remaining_calls` in the last result the model sees. Each earlier count stays with its result.
Only the current turn gets advice about the next call. The host records the original process
results before adding any guidance. If adding guidance would overflow a
tool result or the inline request, the observation takes priority. The
host drops optional advice or counts and checks the same limits again
locally. When native file tools are available, the descriptions
show the remaining count instead, so file contents reach the model unchanged.
When the task requires a successful command, the last two calls include
a reminder to check the work after editing. A successful command can be
a file write, so confirm which checks actually ran in the command output.
After the last call, the host withdraws the tools. It puts a final answer
reminder alongside the task before the tool history so a chat template
can alternate roles. The reminder asks what remains unverified.
The tool result stays intact. A command printed in the answer is text and
cannot run.
The host still refuses calls beyond the limit. The maximum is 16 calls.
Larger task policy values refuse preparation because the complete conversation must fit the
task owner's finite durable observation allowance.

When planning future tasks, the host can estimate a worker from the selected
model and process configurations. Adapters return their largest single call
through `planning_envelope`. A project mount adds a Podman inspection. The host
uses the same calculation as tool preparation, or just the model ceiling for
a task without tools. If any selected adapter lacks a bound, the estimate
is unavailable. Planning leaves permits and budgets untouched. Preparation
still checks the actual request before entry.

For a task requiring a [project check](../../docs/reference/control-api.md#project-checks),
the host maps each named edit, read or check to a fixed argument list
for the [image helper](../../tools/project-worker/README.md). The host
checks each process entry and reserves the final tool call for verification.
The verifier can check an existing solution before editing. A failure
shows the check number, exit status, remaining calls and standard error
before routine output. The host keeps raw observations as evidence.
If the inline request fills up, the host drops complete earlier exchanges
with a notice. When that removes the last failed check, the notice can
carry a short excerpt identified by call number. It may predate later
edits. The next check replaces it. The original messages and latest
exchange must fit. A passing check closes the tool catalog for the final answer.
Only the host can supply that task's check receipt.

For other Podman projects, use `process_0` for commands in `/project`.
Pass `inputs.command.argv` and optionally `inputs.command.stdout_artifact`.
The command must be an object and the only input. The separate
instructions supplied by the daemon for direct tasks have no place here.
Save source edits here if the project allows changes. A worker approved
for [temporary builds](../../tools/project-worker/README.md#build-without-leaving-files-in-the-project)
also offers `build_0`. It takes only `argv` and starts in a fresh copy.
Build and run tests in one call using relative paths. The original stays
read-only for the call and the copy disappears afterwards.

The host sets `temporary` on the worker command for `build_0`. Supplying
that field through `process_0` fails. A literal argument named `temporary`
remains an argument. Both actions use the same process selection, call
allowance and command result index. A successful build records a command
outcome. Only the separate project check can certify the submitted files.

For project tasks, both selection and preparation check the registered operation's tool support.
A text-only model can run with an explicit empty tool list. Selecting process calls requires
`supports_tools`. Selecting native file calls also requires `supports_file_tools` on this host.
The model's location grants no access to the project. A peer process requires an explicit peer
selection or placement and receives only supplied inputs, with project access set to none.

The host exposes `read_file` and `write_file` only when explicitly selected. Their arguments are
an absolute `path`, plus exact UTF-8 `text` for writes. Files and tool feedback are bounded at 32 KiB;
oversized content refuses without silent truncation. Writable parents must already exist. Linux
file operations pin the durable claimed directory by physical identity and open targets beneath it
with descriptor-relative resolution that refuses symlink traversal. Replacing a root or retargeting
an alias cannot widen an accepted claim. Reads refuse hard-linked files. Writes replace files
atomically through a pinned parent descriptor. Other platforms refuse these native tools.
Each successful write also publishes immutable `file_<call-number>` output and returns its reference.
These tools coordinate task claims; they do not contain an independently running trusted process.

Each process selection becomes `process_<catalog-index>` with an `inputs` JSON object. The existing
process profile owns executable, arguments, environment, outputs and containment. The loop resolves
its exact generation before entry, then prepares and invokes it through the host permit path.
Every model and tool entry rechecks current authority and native claims. Before each call
the host submits its exact selection, input digest and maximum charge to runtime. A pause or
revocation can end the conversation after a reply and before its tool call. An entered provider
or process with an unknown outcome retains its claims and cannot be retried automatically.

Intermediate adapter observations and exact tool feedback are retained in durable progress reports;
values exceeding the event bound become immutable artifacts referenced by those reports.
The final response keeps the provider's ordinary output names, including
`model_response`, `final_text` and `structured_output`, with combined observed usage and exact nested
entry counts. Original per-request usage remains in each canonical model response. Cancellation is
routed to the currently active model or process and closes later turns; its acknowledgement alone
does not establish that remote work stopped.

Read [`CapabilityAdapter`](src/adapter.rs) for the lifecycle contract, then a concrete implementation
such as [local process](../../adapters/local-process/README.md). One instance represents one
generation. Declare its filesystem, network, secret, and budget requirements before registration.
`admission_envelope` describes enforceable bounds for the exact request; an unavailable bound stays
unknown. It runs before durable entry, so it must not start the external operation.
Its duration must cover the enforced local attempt and bounded cleanup waits; it is not a promise
of physical remote termination. The generic managed-lifecycle platform port has no overall
deadline, so that adapter leaves duration unknown and finite workflow admission refuses it.
Independent administrative resource commands remain available through their existing owner.
Override `prepare` when local task checks and request construction can happen before that boundary.
Return an owned `PreparedAdapterExecution`; its closure receives the final execution context. The default freezes the envelope and defers execution to `execute`.
Preparation may use bounded authorized local reads, but must never contact a provider, create a
remote session, or start another external effect. The host contains preparation panics and releases
the same generation permit when preparation or final admission fails.

`execute` receives the selected request and durable provenance. Send incremental observations through
`AdapterReporter`; a successful report has crossed the caller's durable boundary. Propagate reporter
failures. Return `Rejected`/`Unavailable` only when external work was not entered; use
`ExternalFailure` if the outcome cannot be proven after entry. `ResponseObservedFailure` records
local publication/reporting loss after a complete provider response. Only pre-intent preparation
refusals become deterministic rejected attempts. After intent, error classifications alone cannot
erase uncertainty. Returning `Ok(())` without terminal
evidence does not complete the workflow. Runtime preserves an already durable terminal report even
if the worker later fails.

`InvocationDataAccess` lets adapters read selected inputs, lease an isolated directory, and publish
artifacts through persistence ports. `StoreInvocationDataAccess` verifies references and content,
uses the accepted workflow or independent host-invocation budget, and attaches invocation/input provenance to restricted
outputs. Callers supply authorized selections and artifact-read authority; this bridge is not a
fresh actor/grant evaluator. Distinct input names may reference the same exact artifact; produced
artifacts record that causal parent once while the invocation retains both bindings.
Dropping the materialization releases temporary files. Models can read
bounded bytes directly without creating a process directory. `SecretResolver` resolves explicit
references at the authorized adapter boundary; its production implementation is
[local-secret](../../adapters/local-secret/README.md).

## Cancellation and shutdown

An execution-only embedding has no `EffectWorkerHost`. After joining serving workers, it still
calls `CapabilityHost::shutdown_with_deadline` to close adapter lifecycle ownership. A completed
result joins the lifecycle thread; timeout reports no completion and keeps the host alive on that
thread. Both roles retain storage while owned workers can still report. The daemon applies its
single shutdown deadline rather than granting each phase a fresh timeout.

`EffectWorkerHost::start_tasks` recovers the open attempts before starting fixed
execution threads and one cancellation thread. The daemon calls `set_wake` once
before polling. A worker taking an item signals that its queue has space.
The callback must return immediately because the owner can be waiting for
the same runtime transition as a worker.

The [daemon owner](../../apps/daemon/src/host/maintenance.rs) checks the next
deadline and calls `poll_cancellations` and `poll_executions` independently.
Either call returns `None` if its queue is full. A stop can still proceed when
all execution slots are occupied. An empty cancellation page can mean the
requested invocations are already waiting in the queue. Runtime keeps the
outstanding requests discoverable and advances to later ones on the next turn.

```text
runtime cancellation effect -> host locates invocation's owning generation
  -> adapter.cancel -> acknowledgement for that exact request
  -> ongoing execution reports terminal evidence when its outcome is known
```

For example, a process adapter acknowledges a stop flag; its monitor delivers signals and observes
termination. The model route can close a local response but cannot prove remote termination.
Adapter hooks run outside the registry lock, with panic containment and permit release on return.
These mechanisms do not supply missing external completion evidence.

An adapter can learn about a stop first through a heartbeat or an accepted
progress report. The host exposes this as `AdapterFailureKind::StopRequested`.
Returning that signal without terminal proof leaves the outcome uncertain.
Failures to save a report still propagate as failures.

Draining removes a generation from new resolution while retained exact selections can still enter.
`finish_drain` requires all held permits to be released. For worker shutdown, `Drain` lets queued work
finish, `Cancel` asks adapters to terminate resources, and `Retain` skips queued entry so recovery
can account for it. The deadline result says whether shutdown was clean and lists known unresolved
invocations; a deadline does not forcibly join blocked threads. The embedding owner must keep
persistence available for final worker reports. The daemon owns that ordering in its
[shutdown path](../../apps/daemon/src/host/shutdown.rs).

`generations` and `catalog_generations` expose scoped read models rather than adapter handles.
Peer catalogs further filter these observations for their relationship and expiry. For adapter
tests, enable `test-support` and use `conformance::run_adapter_conformance` with a fresh fixture
per scenario. Keep mechanism-specific failure and cleanup tests alongside that shared contract;
[verification commands](../../docs/development/workflow.md#focused-suites) cover both.
