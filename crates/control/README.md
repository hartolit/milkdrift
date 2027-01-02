# milkdrift-control

For a [method](../../docs/reference/control-api.md#shared-methods), call
`preview_method` before queuing. A preview allocates no tasks. Activation
resolves current instructions, checks the reviewed interface and effects
under both grants and passes the complete batch to runtime.

Connect `TaskControlService::with_projects` to the same store as runtime.
The service resolves new project choices for edits, automatic proposals and
previews. An assessment uses captured evidence with no file tools. A proposed
measurement needs its own explicit selection and a fresh authority check.

`TaskControlService` is the shared scoped command boundary for human, service and model-proposed task
changes. It receives a trusted `ActorAuthorityContext`, evaluates current authority, and delegates
semantic admission to `TaskRuntime`. The daemon, CLI and Svelte client all use this path.

For a [manual direction](../../docs/reference/control-api.md#manual-steering),
`preview_direction` checks the actor's scope for this particular decision
and verifies the selected publications. Submitting a guide repeats those
checks. Finish also checks each original approver's grant. A model reply
cannot supply its own approval, amendment or direction.

An owner with the `workflow_assessor` preset can authorize unattended review
of a named check or an objective without protected checks. The command needs
inspection, steering, editing and `AssessWorkflow` on this workflow. The
owner selects the reviewer, evidence and finite round limits. Withdrawal
uses the same command path and does not require the evidence to remain readable.
The [assessment tests](tests/model_admission/assessment.rs) exercise a review
that proposes a new measurement and a redirect that makes an earlier plan stale.

Creating a workflow requires creation and start scope for its daemon-derived identity. Editing future
definitions requires edit scope; a batch containing a stop request separately requires cancellation
scope. Read authorization is checked again against the current grant and clock, including receipt
recovery. A retained receipt is evidence of past acceptance, not permanent permission to disclose its
contents.

`storage_manager` permits health inspection and a storage increase on an
installation that grants both [required scopes](../../docs/operations/authority.md#storage-management).
It cannot discover or renew workflows.

Use the separate `workflow_renewer` preset for a second actor who reviews
the allowance of a particular workflow. This adds `RenewWorkflow` to
the inspection and connection operations needed for that review. It grants
no task editing, execution, cancellation, catalog or artifact access.
Existing presets keep their original permissions and grant digests.
Submit a renewal as the only change in a batch. Both the model proposal
path and runtime refuse automatic renewal. A separate continuation still
requires its own authorization. When a reviewer binds a separately issued
owner grant, automatic admission and repair of earlier model responses
cannot use the new permissions. The proposals remain available for review.

`create_exact` and `edit_exact` bind acceptance to canonical public request bytes while passing typed
definitions to runtime. Runtime owns alias allocation, immutable starts, prospective edits, output
contracts, cumulative accounts and atomic persistence. Control never schedules capability work or
interprets client presentation state.

After checking for an exact replay, control reads only the task outputs and correction
inputs referenced by the proposed changes. Those reads share one generation. A batch
with no such references goes straight to runtime for admission.

For [one goal](../../docs/reference/control-api.md#planning-a-single-goal)
control turns the model's named steps into ordinary task definitions.
It preserves the submitted plan for replay. It selects versions from the
frozen start, then checks the project and source permissions again.
The daemon also supplies a read-only project lookup for estimating worker
costs before the planner starts. A planner with no tools of its own can
still propose a worker that uses the project's command runner.

If the project owner selects a tool assistant, a planner can choose
`inspect` when the selected model, file access and budget allow it.
The assistant receives the original goal and a file question. It can
read files in the project folder and return a report. Leave its
`after` list empty and name the inspection in the `after` list of
steps that need its findings. The main model keeps the other steps,
including any required final check. A planner limited to a subfolder
cannot delegate a read of the whole project.

Before scheduler polling, the daemon calls `process_model_admissions` on a bounded workflow page.
For each due review, Control rechecks the workflow grant and permission to read the selected
sources. Runtime admits the ordinary review task. When it settles, Control checks the grant
and frozen sources again and reads the exact `model_response` under current artifact permissions.
Only a typed disposition can propose work. Runtime checks that the evidence and direction
still apply and commits the decision with any accepted changes. Advice to finish or stop
leaves the owner's decision open.

An ordinary planner still returns a structured task batch. Plain result text cannot issue
commands. A malformed batch can receive format feedback only under explicit policy and
on the same basis. A conflict or denied action stays available for human review.
Each feedback task uses the same capability, tools and account. Its exact source key
prevents duplicate retries after restart. Control supplies the rejected response as
data and gives the task fresh instructions limited to correcting its format.
Control skips proposals from converted planners, including late replies. An editor can
combine selected changes with `DismissAdmission` in one authorized batch. Closing one
proposal leaves other held planners untouched.
Feedback retains every original frozen input and adds the response under an available named input,
identified in its instructions. A full input allowance refuses feedback instead of replacing a value.
An explicit wait remains in force when a response is rejected or a rejection is dismissed.
An unrelated explicit wait pauses automatic feedback until continuation. An accepted repair can
clear only the diagnostic wait owned by its source response. Temporary storage failures preserve
feedback eligibility; exhausted persistence capacity leaves a retained refusal for a person to resolve.

Authority presets expand to ordinary operation sets. Resource selectors, ceilings, expiry and
revocation remain explicit grant facts; choosing a preset does not enable a hidden controller.
Only `Controller` includes `RenameDaemon`, and its resource scope must separately permit daemon
configuration. `Supervisor` and `Autonomous` workflow permissions do not authorize a daemon rename.
Changing a preset's operation set changes its immutable grant digest. Retained workflow execution
claims are not refreshed from the new preset; later entry still needs their original exact authority.
See [daemon operation](../../docs/operations/daemon.md#configuration-and-startup) before upgrading
Controller grants while work remains unfinished.
The [authority tests](tests/task_authority.rs) demonstrate creation refusal when start scope is absent
and read isolation across workflow scopes.
