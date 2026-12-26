# milkdrift-control

`TaskControlService` is the shared scoped command boundary for human, service and model-proposed task
changes. It receives a trusted `ActorAuthorityContext`, evaluates current authority, and delegates
semantic admission to `TaskRuntime`. The daemon, CLI and Svelte client all use this path.

For a [manual direction](../../docs/reference/control-api.md#manual-steering),
`preview_direction` checks the actor's scope for this particular decision
and verifies the selected publications. Submitting a guide repeats those
checks. Finish also checks each original approver's grant. A model reply
cannot supply its own approval, amendment or direction.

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

Before scheduler polling, the daemon calls `process_model_admissions` on a bounded workflow page.
Control reads the exact retained model response with the workflow's scoped authority and parses only
its structured batch. It never promotes result text to commands. Invalid/conflicted proposals retain
a diagnostic; an explicitly permitted feedback task receives the response and a fresh snapshot.
Out-of-grant proposals wait for a person. Every feedback task uses the same capability, tools and
cumulative account, and its exact source key prevents duplicate retries after restart.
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
