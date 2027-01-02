# Public API policy

Milkdrift is unreleased. Workspace libraries, daemon and clients upgrade together. Rust APIs,
public protocols and durable development formats may change in one coherent revision; update
producers, consumers, fixtures and documentation together and refuse unsupported versions.
An incompatible upgrade must not reinterpret saved facts or silently give old requests authority.
Before adding another reader, name the supported data or recovery operation
that requires it. Include a fixture showing why the current reader cannot
serve that need. A development checkpoint alone creates no compatibility
obligation. Preserve the [supported sources](versions.md) until the owner
explicitly changes that boundary. Follow [0055](../decisions/0055-stopped-store-adoption.md)
for stopped copies and historical receipt checks.

## Classification

Every exported item has a current reason to cross its package boundary:

1. **External product contract:** intentionally consumed by an application or adapter.
2. **Workspace adapter contract:** implemented or consumed by another workspace package.
3. **Durable schema contract:** required to interpret accepted storage or exchanged data.
4. **Test-only exposure:** explicitly gated fixture/fault support.
5. **Accidental exposure:** no current consumer or invariant; remove or narrow it.

A workspace consumer can justify visibility without promising a stable third-party API. Root
re-exports make an intentional entry point or returned type nameable. Private implementation
modules stay private. Do not preserve a retired owner solely to keep an old API inventory unchanged.

The method graph and expansion are shared by Control and the store to check
the same alias and export contracts at review and commit. The persistence
port keeps library changes separate from workflow acceptance. Runtime's
selection and activation entry points let Control validate both grants and
admit the resolved tasks once. The public clients exchange selections and
receipts through [Control](control-api.md#shared-methods).
Control uses `AssessmentRequest::offer_methods` and
`ModelResponseSource::method_choice` to restrict the menu to the reviewer’s
frozen selection. `TaskRuntime::admit_assessment_method` commits the review
and activation together. The optional reviewer on a use crosses persistence
and Control so the browser can show who may choose it after reconnect.
`MAX_REVIEW_METHODS` bounds both queue admission and the reviewer input.

The command reader and store use `MAX_METHOD_WITHDRAWAL_REQUEST_BYTES`
and `METHOD_WITHDRAWAL_BYTES` to check the largest withdrawal and the space
that each pending use must keep available for its result.

Daemon setup and registration share the [profile reader](../../adapters/model-provider/README.md)
and execution requirements. Runtime exposes its ordinary task output allowance so setup can
reject an incompatible profile using the scheduler's actual value. The serving host and
provider share the [model request reader](../../crates/model/README.md). It checks the
message parts whether the request itself arrived inline or as an artifact.
The model provider uses `AdapterExecutionContext::model_input_origin` to
identify host-managed tool turns and show the original selection. Only
the host can set it. It grants no access to the original input bytes.

`LinuxRecipe::temporary_builds` binds the image operator's choice to
the approved recipe digest. Existing JSON recipes omit the field. Set
it to false in Rust literals to retain the original behavior. Managed
Linux uses the host's `worker_input_schema` to advertise which commands
the model can request. The worker still validates each command at entry.

## Surface ownership

Blueprint task definitions and bindings are semantic contracts consumed by runtime/control and
serialized in frozen starts. Runtime's task records expose immutable starts/results to persistence
and authorized daemon projections. Construction and transition ownership remain in runtime;
clients never write those records directly.

The daemon maps the public decision into blueprint's `WorkflowDecision`.
Control passes the direct grant into runtime's `preview_direction` and
`guide`. Both prepare the same decision against the selected evidence.
The daemon uses `CommandAuthorityClaim::matches_execution` to show when
the caller could authorize another round. `DirectionImpact::requests_stop`
separates a stop request from direction membership. The daemon projects the relevant
part of `Steering` on a task window. Grant credentials stay internal.
Pass the actual record to `Steering::permits` so projections check the
accepted definition under the same direction as runtime.
The daemon uses `Steering::write_requirement` to explain an executor's
declared effects when listing operations and reviewing a direction.
Runtime applies the same rule to the frozen executor when carrying a task
and to each new selection before entry.
Storage and runtime share `MAX_RECENT_WORKFLOW_ACCEPTANCES` to check the
same suffix against actor-scoped receipts.

The `workflow_assessor` preset adds `AssessWorkflow` to an owner's grant.
Control calls `next_assessment` and uses the returned `AssessmentRequest`
to check sources and execution authority. It can launch the exact request
or park the check. `ModelResponseSource` identifies the response contract.
Control deserializes `AssessmentProposal` and passes it to `admit_assessment`
or records a refusal with `reject_assessment`. Only runtime mutates
`Assessment` and its recent `AssessmentDecision` entries. Runtime exposes
`AssessmentStatus` for exhaustive handling. Only the daemon translates
that state to client labels. The daemon
projects them to [both clients](control-api.md#ongoing-assessment), checking
access to the published response before showing its explanation.
Control recognizes `RuntimeError::MissingAssessmentChanges` after runtime
checks the review's authority, spending and evidence. This lets it request a
format correction for an empty investigation or repair without interpreting
a refusal message. Consumers that exhaustively match runtime errors must
handle this variant. The stored decision still uses `malformed`.
`RuntimeError::AssessmentLimit` lets the daemon report the cumulative
charge of the selected requirement even when its old grant is no longer
listed. The CLI uses this count without interpreting diagnostic text. Offline
conversion uses `WorkflowIndexUpgrade::hold_planners` to keep pending or
future replies under individual review.

Persistence owns the shared review `Operations`, `Reservation`, `Operation`
and `Evidence` records. Both readers validate their shape and digest encoding.
Runtime determines which effective inputs match. Storage checks the frozen
claim, new entries and releases against the transaction's task and proof records.

Cumulative task and model-batch counts use `u64` in the blueprint, runtime
and client contracts. The retained row count stays `u32`. Read a guarded
page against that count, since the total ever admitted measures spending.
`MAX_LIVE_WORKFLOW_TASKS` bounds outstanding work for the runtime index
and storage's output reservations. An unresolved proposal or an outstanding
executor release still needs a slot after settlement. Persistence exports
`MAX_RETAINED_TASK_ROWS` so runtime and storage agree on the maximum task
inventory they can page and verify, including withdrawn tasks.

The daemon and runtime share the blueprint's `WorkflowGrant` for an
explicit prospective binding. A task window exposes the current basis
and committed spending for review. Runtime uses `AuthorityBudget::fits_within`
for the same ceiling check as the evaluator. Control obtains a model
response's original authority only when it still matches the workflow.

For one settled root, `TaskRuntime::collect_workflow_task` supplies the
runtime projection to `WorkflowStore::collect_workflow_task`. Storage
selects a `WorkflowExpiryCandidate` under its writer and checks the
returned `WorkflowExpiryProjection` against the original before publication.
`WorkflowReader` exposes one expired identity for collision checks and
bounded pages for full verification. `MAX_EXPIRED_TASK_BYTES` bounds one
record in both packages. `WorkflowActivity::expired_tasks` keeps the
lifetime count separate from the retained page count. These are internal
workspace contracts. The daemon uses `WorkflowStore::next_workflow_expiry`
and `TaskRuntime::process_expiry` to check one due item. The store
skips incomplete scheduler reads and rechecks pins under its writer.

For a [retention preview](control-api.md#workflow-retention), the daemon
calls `TaskRuntime::preview_workflow_retention`. Implement the corresponding
`WorkflowStore` method using the supplied runtime projection and the same
age, reference and space checks as automatic collection. Return a bounded
`WorkflowRetentionPreview` without removing detail. The daemon binds the
proposed period and policy generation to the installation and operator.
No sample reserves a particular set of tasks for collection.

The daemon checks [retention authority](../operations/authority.md#workflow-retention)
before calling `WorkflowRetentionManagement`. For a new decision it also
verifies the preview token. Serialize `set_workflow_retention` with collection.
Publish the period from `WorkflowRetentionChange` and the corresponding
`WorkflowRetentionReceipt` together. Include the exact canonical request
in the stored receipt. Charge the shared receipt account while protecting
the next storage increase. Keep the two approval generations independent.

The Rust client uses `ControlClient::preview_workflow_retention` with
`RetentionPreviewRequest` and returns a `RetentionPreviewDto`. Preserve the
token in `SetRetentionRequest` for `set_workflow_retention`. After a lost
reply, `workflow_retention_receipt` recovers the original actor's
`RetentionReceipt` without a new preview. All three methods pin the
installation. The daemon uses `RedbStore::workflow_retention_seconds` for
authorized session reads. Check `HostCapacityDto::can_manage_retention`
before displaying the period. On `WorkflowSummaryDto` and `WorkflowReadDto`,
`expired_tasks` counts compact records outside the retained task pages.

The blueprint's `WorkflowAccount` validates the accepted totals in runtime
and when redb adopts an older generation. `WorkflowRenewal` is the typed
increment in a standalone command. `TaskWindow` exposes the account and
spending currency to the daemon. The owner identity supports an eligibility
check and stays on the server. An explicit `WorkflowRenewer` grant adds
`RenewWorkflow` without changing an existing preset's expansion.

`MAX_TASK_OUTPUT_BYTES` and `TaskOutputDeclaration::validate_reference` expose the shared finite
output contract to runtime and daemon projections. `validate_task_set` takes a retained-output
resolver supplied by runtime so an actual historical publication can satisfy a future connection;
the browser cannot supply publication evidence. For an append, `validate_task_additions`
also takes a resolver for earlier, nonremoved dependencies. Runtime checks that the
new identities are fresh at the same generation and enforces the cumulative limit.
For revisions, removals and corrections use `validate_task_edits` with the
affected consumers and predecessors. Only mark an unchanged terminal
producer as a boundary after ruling out a path to a changed definition
through dependencies and correction links. The caller must still check
the full lineage of any correction whose account can change.
Pass an empty boundary when checking the entire graph.

`TaskControlService::workflow_receipt` checks current inspection authority
on the stored destination. Control's `replay_exact` checks the submitted
scope too. Runtime's `verify_exact`, `verify_edit` and `verify_create` compare
the original bytes without reading the receipt a second time. Native batches
retain the storage request bound. Public commands also have a smaller transport
bound. Only an ordinary submission can admit work after a miss. The
[verification route](control-api.md) reports the missing receipt.

`StoreInvocationDataAccess::with_task_authority` lets the daemon install its existing evaluator and
clock at local task materialization. The host checks actual stored artifact scope before releasing
bytes; this does not replace independent direct/peer admission or change the accepted grant.

`InvocationAdmissionEnvelope::execution_duration_ms` is an adapter contract: its bound must come
from an enforced attempt deadline, never a descriptor estimate. Runtime's `TaskExecutionDuration`
is durable evidence for an accepted reservation and its elapsed-time watermark. These exports
support the same cumulative workflow account; they do not create a second scheduling or budget owner.

`TaskActionPolicy` and `TaskTool` are task-definition contracts. Runtime's `ModelAdmission` and its
status retain the source response, decision and exact receipt linkage; control consumes them to
recover admission, while public DTOs expose a bounded projection. Control saves the original
proposal before resolving project defaults. It passes both to `admit_resolved_model_batch` so
replay can compare the proposal exactly as submitted. Only test fixtures can omit this step.
The host's `ModelToolLoopAdapter` consumes provider-neutral model
messages and the configured adapter's maximum envelope; its loop cannot create workflow tasks.
Frozen dispatch tool fields carry explicit permissions into that host boundary, never UI state.

`TaskRuntime::method_effects` checks the consumer decision and the workflow's
execution grant together. When a named executor is busy, control can repeat
these checks in preview mode to describe a waiting use. The capability host
reads `CapabilityResolutionContext::is_preview` for both this lookup and
worker estimates. Only runtime sets the flag. The host issues no permit
for either preview. Activation uses the ordinary checks.

For remote task execution, the host and runtime reporting traits carry a
`PeerBinding` before input transfer. Runtime issues a `PeerLookup` for one
stored operation. The daemon checks access and calls `PeerRegistry::lookup_operation`
outside the workflow lock. Its `PeerObservationProof` is internal evidence from
the authenticated adapter. Public clients can request observation but cannot
submit a proof. Runtime owns the retry decision and the appended `PeerResolution`.
Use `TaskRecord::effective_result` for usable output and the original reports
for what the worker knew at the time. The shared `serving_invocation_identity`
lets storage verify that recovered output belongs to the original serving operation.

`WorkflowPause` and the optional `StepAccount` with its ordered `StepEntry` records are durable
evidence. `StepKind` also crosses the workspace boundary with `StepRequest` on both reporting
traits. The host checks the same maximum tool count as runtime. Only runtime commits a step.
`WorkflowRecord::from_snapshot` is the checked read path shared by recovery and projections.
`TaskExecutor::defer_before_entry` lets runtime confirm that the host released preparation before
making a frozen start eligible again. The persistence error `NativePathContention` distinguishes a
busy directory from a failed claim or uncertain cleanup. Only proven non-entry allows a retry.

`WorkflowStore` commits changed task rows, ordered `WorkflowInputBinding` values, workflow
metadata and the exact receipt atomically. Runtime and redb use the blueprint name and
count bounds. Storage derives each `WorkflowInputPosition`, and `workflow_inputs` resolves
current values for runtime under the same generation guard. The `test-admin` point lookup
checks historical rows in disposable stores only.
`TaskInputValue::rendered_bytes` validates the value and counts its contribution
to one supplied slot in the blueprint's escaped input budget. Runtime compares
these counts per name before reusing a previously accepted size check.

In a current `WorkflowSnapshot`, supply `entered_invocations` in the same order
as the keys of `open_outputs` and only unsettled `managed_executions` in task
order. Include the affected task row on each entry and settlement. Retain the
invocation proof after settlement for artifact and managed execution checks.
Offline projectors still present the full earlier inventories for comparison.

Implement `WorkflowStore::workflow_artifact_budget` at the requested
generation. Return the immutable workflow workspace ceiling after the
first start or publication has established it. Check the matching usage
in the same read. A missing half of the pair must fail the lookup.
For a new workflow publication produced by an invocation, call
`BeginArtifactPublication::with_task_output_limit` with that invocation's
ceiling before beginning the upload. A retry retains the original request.

Implement both guarded `WorkflowStore` reads introduced in physical 31.
`workflow_dependents` returns the tasks referring to a `WorkflowDependency`.
A supplied name still has consumers when its value is absent. A frozen start
keeps its own artifact links. `workflow_deadlines` lists lease or settlement
times selected by `WorkflowDeadline`. Both reads take a limit from 1 to 200
and an exclusive cursor. Use the last returned task ID for dependencies or
the complete time and task ID pair for deadlines. An empty page proves
exhaustion. Discard the selection on generation conflict. A lease does not
prove that an effect ended.

The store must keep the `WorkflowSettlement` for each newly settled frozen
dispatch until cleanup succeeds. Page outstanding releases through
`workflow_settlements` at one generation, starting after the last task returned.
Use `acknowledge_workflow_settlement` only after releasing that exact attempt
and invocation. Repeating an acknowledgment preserves the stored receipt,
workflow generation and charge. Both methods belong to the runtime's storage
port. They grant no public client the ability to release a host claim.

Implement task pages, current inputs, model decisions and receipt lookup on
`WorkflowReader` when implementing `WorkflowStore`. The required
`workflow_admissions` method returns closed proposals by source. With
`WorkflowAdmissionSelection::One` return the task's own decision and the
decision that allocated it, when present. With `Page`, use the last source as
the exclusive cursor until an empty page proves exhaustion. Pending and
rejected proposals remain in the current document.
Passing the reader to `WorkflowRecord::from_snapshot` or `WorkflowRecord::verify_import`
allows reconstruction without handing the verifier a commit method. If a writer
advances, the partial read must be discarded. `WorkflowTasks` gives consumers read-only access
and tracks runtime changes. A serialized workflow document alone excludes task history.
`TaskRuntime::task_window` accepts a `TaskSelection` for one task or one page. It returns a
`TaskWindow` with the full count and only the selected tasks. This projection cannot be used
as a complete record for execution. The storage point read and pages share a generation guard.
`TaskRuntime::task_rows` returns just the header, selected tasks and continuation in
`TaskRows`. A caller combining several reads must pin the first generation. A conflict
invalidates the entire selection. Live reads retry twice. Control bounds its selection
with the blueprint's `MAX_TASK_INPUTS` and `MAX_CORRECTION_REDIRECTS`.

The runtime supplies `WorkflowSnapshot::work_index` so the same commit publishes
selection and clock information with the rows that justify it. The field can be
absent on an older copy before `WorkflowRecord::upgrade_work_index` builds it.
Storage accounts for its bytes. Runtime checks the projection and determines
whether any task may start.

Use `WorkflowLoad` to carry active charges and their host-wide ceilings.
Runtime supplies `WorkflowSnapshot::load` for current workflows and
`WorkflowIndexUpgrade::load` during offline conversion. Validate it
against the inventory and the work index. Include pending executor
releases in `WorkflowStorageUsage::active` until acknowledgment.
`RedbStoreConfig::with_active_limits` sets the ceilings for this owner.
Read them with `RedbStore::active_limits`. The zero default is an empty
charge. Use `WorkflowLoad::DEFAULT_LIMITS` for host defaults.

Use `milkdrift_persistence::review` for the durable direction actions,
assessment limits and task protections. Compare `review::pins` on both
documents inside the guarded commit. The store requeues newly unprotected
settlements for an eligibility check. A release alone cannot authorize
collection. Callers no longer supply a second list of released tasks.

Publish `WorkflowCommit::lineage_changes` atomically with the work index.
A present count records a closed corrective root. Removal restores the
account to the work index. Implement `WorkflowReader::workflow_closed_lineage`
at the requested generation. Refuse missing evidence rather than granting
a fresh allowance. Offline `WorkflowIndexUpgrade::closed_lineages` contains
the complete destination inventory.

Use `WorkflowStorageManagement` for installation-wide approvals. Bind each
request to the authenticated actor and installation. Protect the next
approval before publishing its predecessor. `WorkflowStorageCapacity::generation`
tracks approved totals, independent of workflow generations. Check current
authority before resolving an earlier receipt. Check
`TaskSessionDto::can_inspect_workflows` before attempting discovery.

Implement `WorkflowStore::workflow_pending_releases` with the same
generation guard as settlement paging. An acknowledgement can change
this count within one generation. Runtime now returns `WorkflowCapacity`
in `TaskWindow::capacity` before limiting the task page. Supply
`WorkflowReadDto::capacity` on all workflow reads. Populate
`TaskSessionDto::host_capacity` only with separate detailed health
authorization. `RedbStore::workflow_capacity` returns the sampled
`WorkflowStorageCapacity` using the writer's charge calculation.

Storage adapters must implement `WorkflowStore::workflow_wakes` with an
exclusive time and workflow cursor and an inclusive due time. Return the
earliest time with `next_workflow_wake`. Only reschedule a matching time
and generation. `active_workflow_starts` includes uncertain starts.
Commit the occupied count and the workflow's `WorkflowWakeTimes` together.
An older header with no times needs an initial check. A current header
can explicitly park one reason while another remains due.

Implement `WorkflowStore::scheduling_snapshot`, `scheduling_task`,
`scheduling_page` and `scheduling_inputs` with the caller's shared
`SchedulingBudget`. Charge each selected row, even an absent point,
and allow for encoded values, guards and restoration before decoding.
Use exclusive task and input cursors. A short page may advance only
through the last complete row. Return `SchedulingRead::Exhausted` if
the next row cannot fit. Only a fresh generation check can extend a
saved prefix. Report a stale generation as a conflict.

Daemon workers use `poll_executions` and `poll_cancellations` separately.
The owner installs coalescing callbacks with `TaskRuntime::with_wake`
and `EffectWorkerHost::set_wake`. Use `tick_due` for due work and service
`process_deadlines` and `retry_releases` even with no free execution slots.
Check pending dispatches, released resources and failed handoffs before
sleeping. Explicit `tick` can still request an early retry.

The offline reader projects one historical envelope into a `WorkflowImport`. It retains the
original generation and identifies planners whose responses require individual review.
`TaskRuntime::next_model_response` excludes them. It returns one `ModelResponseSource`
with the authority basis and generation needed to check the proposal. The scoped read uses
`TaskRecord::requires_review` to tell an editor when a specific response can be closed.
The point and paged header reads expose summary and worker activity facts. A caller must
apply the same scope as a full read and recheck actual state before performing work.
Unentered tasks reserve their future output together. Each entered, unsettled invocation
carries its own ceiling so that another producer's retained bytes never reduce its allowance.
`LegacyCopy::stage` holds the source database lock while preparing an inspection-only copy.
Dropping the handle releases that lock without selecting an execution owner.
`LegacyCopy::convert_tasks` serves the daemon's offline administration commands.
`ConversionOperation` separates resumable preparation from the file owner's
decision to activate the exact two fingerprints in `ConversionReport`. The
report distinguishes verified inventory from an activated root. No call
starts a worker or grants a workflow permission.
`LegacyWorkflowSnapshot` keeps the historical envelope field order for
`LegacyCopy::inspect_tasks`. Pass the destination limits in `RedbStoreConfig` and supply
`WorkflowRecord::project_legacy` for inline tasks and `WorkflowRecord::project_addressed`
for physical 25. Inspect the returned `WorkflowImport` on a private copy.
Both projectors receive the complete inventory of one workflow
so they can identify planners whose replies require individual review, even before a
reply exists. Physical 26 onward keeps its recorded bindings without either
historical projector. Through physical 43, hold open planners for individual
review. Supply
`WorkflowRecord::upgrade_work_index` and then `WorkflowRecord::verify_import`
for every source format. For physical 44 through 48 the store can skip the
upgrade when the entire source lacks steering. Always verify the reopened
workflows. Pass the source physical version to the upgrade
and supply the original index, if present, with the
complete invocation inventory. The first call checks the outstanding
reservations and returns a `WorkflowIndexUpgrade`. Compare its reconstructed
prior projection with the stored one before applying the new index and
balances. Install `WorkflowIndexUpgrade::operations` with the task versions
that prove inherited permissions. Preserve earlier ready positions and retry times.
Storage reopens the temporary generation under the inspection guard. Runtime checks each
reassembled workflow against its original starts, observations, charges and model decisions.
A refusal on any page prevents returning a successful count.

Administrative clients should use `MAX_INTEGRITY_SCAN_CURSOR_KEY_BYTES` for the
opaque position in `IntegrityScanCursor`. The bound increased from 512 to 1,062
bytes so a scan can advance past a receipt with two full-width identities.
Restart scans after a [cursor version change](versions.md). The public workflow
admission limits are unchanged.

Use `ControlClient::verify_workflow_receipt` with `WorkflowReceiptQuery` and the original JSON
to compare a retained request. Decoding it into today's authoring types first could add
defaults and turn a match into a conflict.

Artifact, entered-invocation and managed-use facts allow the durable owners to enforce holds
and publication without decoding a second copy of runtime semantics. Native-path claim ports
coordinate physical path identity and preserve uncertain writers. They are adapter contracts,
not alternate schedulers.

Artifact accounting exposes only the artifact limits in `WorkspaceBudget::new` and projected
artifact usage in `WorkspaceUsage::new`. Redb uses `WorkspaceUsage::covers` to compare all retained
accounting dimensions without exposing retired counters as an executable value API. Opaque scope
IDs and foreign provenance coordinates remain durable contracts; the unused local value model and
unsupported invocation-input variant are removed under
[ADR 0053](../decisions/0053-artifact-contracts-without-local-value-workspaces.md).

The [manual workflow grants](../operations/authority.md) add separate
`SteerWorkflow`, `AmendWorkflowCriteria` and `ApproveWorkflowEvidence`
operations. Only a direct request with matching workflow and run coordinates
can exercise them. Handle the error from `ExecutionAuthorityBasis::request`
when deriving a request for a running task. A frozen start cannot authorize
these decisions. The new presets are `WorkflowOwner`, `WorkflowSteward`,
`CriteriaEditor` and `EvidenceApprover`.

Public task DTOs in `control-protocol::tasks` are transport contracts for CLI, Svelte and independent
JSON consumers. Rust generates the TypeScript declarations and envelope decoder. Summary/read/result
DTOs deliberately have different payload sizes: a discovery page never embeds all captured files.
The daemon supplies `WorkflowSummaryDto::search_match` only when a permitted
task or result matched the query. The web client uses the task ID and match
kind to open the corresponding view. The title labels the link. A new task
read checks access before that view can show an answer.
Use `TaskResultDto::follow_up_output` on an authorized task or result read
to offer a shortcut. Null leaves explicit binding choices to the editor.
`validate_response_capacity`, cursor binding and error status mapping remain pure wire helpers.

`CapabilityAdapter::task_authoring`, `TaskAuthoringContract` and `TaskAuthoringPort` are workspace
adapter contracts. Process and model adapters derive connector choices from their existing private
configuration. The host adds native file support only where the model loop can provide it.
It validates and captures the choices once per registered generation, then filters
them with the same operation scope as capability discovery. They are not hashed descriptor fields,
so introducing this read projection does not change old frozen descriptor digests. Session authoring,
project-root and supplied-input DTOs are transport projections for the canvas. Their names, bounds
and availability come from those existing owners, never from a browser-owned capability catalog.

`DaemonDisplayName` is the one validated Rust name type. `DaemonMetadataStore` and its metadata,
rename and receipt types are workspace storage contracts used by the daemon's private metadata
module and implemented by redb. They bind names to an existing installation and atomically retain
actor-scoped exact receipts; they do not create a generic settings service or a synthetic workflow.
`RenameDaemon` crosses the authority boundary independently of workflow editing. Existing grant
schema-5 documents remain readable, while changed preset content requires deliberate grant revisions.

`DaemonMetadataDto`, `RenameDaemonRequest`, `RenameDaemonReceipt` and the session's name fields are
external transport contracts shared by Svelte and the Rust client/CLI. Display-name validation stays
with the persistence type, not the DTOs or frontend. `ControlClient::with_daemon_identity` preserves
an explicitly learned pin on subsequent requests and refuses replacing it on that client. It does
not make an endpoint trustworthy or impose a persistent profile on every native caller.
`DaemonIdentityMismatch` distinguishes replacement from an ordinary optimistic conflict so clients
can discard inaccessible active state without discarding a valid conflict draft.

Independent `DirectInvocationDraft`, request preparation, serving invocation records, peer limits
and artifacts remain their host/protocol owners. Managed-resource requests and durable holds remain
independent of ordinary task definitions. No public graph, proposal, controller, prompt-sequence,
published-workflow or evaluated-learning API survives solely for old product consumers.

`ModelTaskRequest::new` always constructs a fresh request. The provider and
serving host use `MODEL_TASK_SCHEMA_ID` to identify the same input document.
The model crate has no persistence dependency. Bind a prior result explicitly
using [named inputs](../guides/model-continuation.md). The managed store uses
`ManagedUse::reserve` to capture every editing claim on acceptance. Only the
original use can hold those claims. [0055](../decisions/0055-stopped-store-adoption.md)
explains the remaining byte checks.

Evidence library exports serve separate Rust fixture/measurement binaries.
The connected browser fixture passes optional edit bytes to `CliRunner::success_until`
so the receipt lookup and the edit share one deadline. The terminal and
comparison probes pass the earlier of the visit and process deadlines
to `run_command_until`. A delay before launch consumes that time. Product dependency
resolution must not enable `test-support`, `test-admin` or `operational-evidence` helper features.
The shared child/HTTP fixture lifecycle preserves failure and cleanup evidence; it is not a product
server implementation. UI caches and generated DTOs add no durable authority.

## Project boundaries

Blueprint owns execution intent and the accepted folder selection. Use the typed
project store to guard a workflow commit. Control resolves the submitted intent
through the same task owner for people and model proposals. Runtime preserves the
original request for replay and passes the accepted scopes to capability host.
Native directory capture, declared process writers and the serving claim port are
workspace contracts. The CLI and web client consume the [public routes](control-api.md#project-folders).

Persistence checks the selected worker descriptor and identifies a managed
task tool use by its exact invocation. Capability host supplies the matching
project root to the adapter. The daemon selects its own executable for the
managed Linux pin helper. This entry point exists for the isolated process
that prepares a single container start. It grants no resource administration
operation through the public task protocol.

## Estimating a delegated plan

These are workspace contracts. The daemon passes
`TaskControlService::planning_project` to `TaskRuntime::with_planning_project`
so runtime can estimate a worker using the reviewed project generation.
Control calls `ModelResponseSource::check_plan_steps` to enforce the saved
step limit and access choices before expanding named steps.

Runtime calls `TaskExecutor::model_budget` on selected capability snapshots.
The host combines `CapabilityAdapter::planning_envelope` values using its
normal tool loop calculation. Implementations must use configured bounds
without preparing work or entering a capability. Return `None` if an
estimate is unavailable. Runtime still checks every entry. The preview
flag now covers both methods and estimates, so host consumers use
`is_preview` in place of `is_method_preview`.

`ProjectSettings::tool_assistant` and its Control counterpart carry the
project owner's optional model and revision through storage, preview
and admission. Rust callers constructing either settings type supply
`None` to leave it off. Control and runtime share
`ProjectToolAssistant::requirement` and `inspection` so they forecast
and admit the same [read-only task](control-api.md#planning-a-single-goal).
Clients exchange the selection as `ProjectToolAssistantDto`.

## Command results in a model task

`TaskActionPolicy::require_project_check` carries the owner's choice
through daemon admission and retries. The protocol and blueprint omit
false so older requests retain their canonical form. Control and runtime
use `TaskDefinition::requires_final_project_check` to distinguish a
planner from a worker. They share `TaskRuntime::final_project_worker`
to check the same dependency rule before and after project resolution
and `TaskOutputDeclaration::project_check` for the worker result.
`TaskWindow` and `WorkflowReadDto` expose the requirement on each page
so clients can explain which changes are available even without a
planner row. They also flag `checked_goal_needs_restart` if planning
ends without workers. Only the worker receipt shows a pass.

The CLI, runtime and capability host share the capability package's
`PROJECT_CHECK`, `PROJECT_CHECK_MEDIA` and `PROJECT_CHECK_BYTES` for
the name, type and minimum size of a [project check](control-api.md#project-checks).
`ExecutionDispatch::project_check()` carries this selection across entry
and renewal. Earlier frozen starts omit it and retain the ordinary tools.
The image helper and benchmark case readers are private executables.

The three result acceptance constants have no supported reader or adapter
consumer. The [retired evaluator](../guides/result-acceptance.md) supplies
no operation today. Removing the Rust names changes no stored result
or ordinary configured operation.

`ExecutionDispatch::COMMAND_RESULTS` names the output shared by the scheduler,
assessment input builder and host. `ExecutionDispatch::COMMAND_RESULTS_MEDIA`
gives both planner examples and the host the same exact opt-in type.
`ExecutionDispatch::command_results()` exposes
the accepted declaration through preparation and renewed entry authority. The
host uses its media type and byte allowance to decide whether to retain text.
An older start without the optional field cannot opt into text by resuming.

`ExecutionDispatch::SUCCESSFUL_COMMAND` names the opt-in success receipt
used by control and the host. `successful_command()` carries the frozen
declaration through renewed entry. Only the host sees the actual final
process outcome. `ModelResponseSource::expects_plan()` lets control
distinguish a saved request for named steps from an earlier planner's
edit schema without reading the current workflow to infer its intent.
The declaration grants no tool access. Result readers use existing artifact
permissions and named outputs.

## Stopping an entered process

The runtime reports `ExecutorError::StopRequested` on a heartbeat or after
retaining progress. Its duration flag records whether an execution allowance
ran out. The host presents `AdapterFailureKind::StopRequested` to the adapter.
The local process monitor can then prove termination even if the separate
cancellation request is still in transit. An adapter returning without proof
leaves the execution uncertain. Neither enum is a wire or storage format.

## Review method

Trace changed exports through production callers, tests, docs and wire/durable readers. Inspect
library roots and default/all-feature inventories, keeping raw generated reports out of Git:

```sh
mkdir -p target/public-api
cargo public-api -p PACKAGE -sss --all-features --color never > target/public-api/PACKAGE.all-features.txt
cargo public-api -p PACKAGE -sss --color never > target/public-api/PACKAGE.default.txt
```

The default comparison is required for packages with test/evidence features. Check dependency
resolution independently for production daemon/CLI; a workspace all-feature build can hide a
helper-feature leak. Record which inventories and checks actually ran in verification evidence,
including toolchain or environment limits. A type count is not proof of a coherent boundary.

The prompt-01 task cutover intentionally removes the previous graph/publication/controller API
families. Review new task, storage, host and transport boundaries together with their consumers.
Later method and automation exports require their own explicit assignments and review.
