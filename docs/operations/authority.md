# Daemon control and execution authority

A credential selects an actor and immutable grant revision; it grants no permission by itself.
Configuration schema 14 compiles operation presets, resource selectors, numeric ceilings,
validity and revocation into the authority owner's grant. Current wire versions are recorded in
[the version reference](../reference/versions.md). Changing grant content requires a new revision.

Use the [operator configuration](../../examples/operator/daemon.toml) as a complete starting shape.
Preset names choose typed operations; they do not imply resource access. Workflow creation, edits,
reads, stop, capability entry and artifact reads each check their own operation/resource facts.
The owner rechecks current authority at final external entry, so an accepted queued task cannot
use a grant revoked before it starts. Frozen authority is provenance, not a perpetual permission.

## Manual workflow decisions

Choose a preset on the actor binding for the decisions the person should make.
Ordinary task editing, including the `controller` preset, gives none of these
permissions. Issuing another preset requires a new grant revision.

| Preset | Permitted work within the selected workflows |
| --- | --- |
| `workflow_owner` | Create and execute tasks, edit and cancel work, set the direction, change protected checks and approve evidence. |
| `workflow_assessor` | Adds permission to delegate [ongoing assessment](daemon.md#leave-a-review-running) to the workflow owner's operations. Only the original owner using the current execution grant can authorize it. |
| `workflow_reconciler` | Check an uncertain task's original request on a permitted peer. This cannot submit work, change the direction or grant a manual success. |
| `workflow_steward` | Inspect, edit and cancel tasks and redirect work. Protected checks and approval remain separate. |
| `criteria_editor` | Inspect work and change the protected checks. |
| `evidence_approver` | Inspect work and approve evidence where the workflow permits that actor to attest. |

Use `workflow_owner` when one person creates a workflow and needs to make all
three decisions. The preset does not transfer ownership of existing work.
For an owner-only attestation the original owner needs current approval
permission and access to the evidence. A task running under that person's
grant cannot make the decision. Submit it directly under the person's credential.

For a lost remote reply, select the workflow and allow the original peer
under `workflow_reconciler`. Check for `reconcile_workflow_peer` and
`inspect_peer`. Existing owners and controllers do not inherit this permission.
See [peer recovery](peers.md#check-an-interrupted-workflow-task).

Use `milkdrift daemon authority` to check for `steer_workflow`,
`amend_workflow_criteria` and `approve_workflow_evidence`. Each command still
needs the [workflow scope](#workflow-and-capability-scope) for its target.
These presets grant no renewal, daemon administration or additional access
to files, tools or artifacts.

## Project folders

Use `project_user` for autonomous work with permission to inspect projects.
Use `project_owner` for a workflow assessor who also needs to register, group,
rename and unregister projects or change their defaults. Issue an explicit grant
revision. Existing presets gain no operations. Limit filesystem access to the
intended daemon directories and authorize the selected capabilities separately.
Both the requested and resolved paths must be permitted. Grouping existing work
also requires workflow edit permission.

Selecting a Podman worker requires the whole project directory and the
specific installed capability. A read grant cannot authorize a writable
mount. Limit each grant to folders whose entire contents may be read by
the chosen command or model. Resource administration remains separate.

## Method access

Use `method_user` to give a project user access to the shared library.
`method_owner` adds library editing and use to the project owner preset.
Only the actor who saved a source can change it. Share only instructions
and data intended for everyone with library access. Bind private parameters
on the workflow. A source owner with workflow inspection can also see uses
affected by a change. Only the consumer can replace or withdraw one.

Keep the consumer's capability, file and workflow scopes narrow. Activation
checks the current consumer grant and the workflow execution grant. A changed
grant leaves an automatic use waiting for review. After restoring appropriate
access, review the [current expansion](../reference/control-api.md#shared-methods)
and replace the waiting use or withdraw it.

## Storage management

Issue a separate actor `preset = "storage_manager"` with `configuration = true`
and `detailed_health = true` under `[actors.authority.resources.daemon]`.
Keep the required workflow selector narrow. This preset permits detailed
health inspection and [increasing shared storage](daemon.md#increase-retained-storage).
It grants no workflow discovery, editing, renewal or daemon rename. Existing
presets cannot raise storage limits. The daemon checks both permissions
and both scopes again when returning an approval to its original actor.

## Workflow retention

On a workflow-enabled daemon, give a separate actor the
`preset = "retention_manager"` setting. Set both `configuration = true`
and `detailed_health = true` under
`[actors.authority.resources.daemon]`. Keep the required workflow selector
narrow. The [retention policy](daemon.md#review-workflow-retention) affects
**all workflows on the installation**, even with a single workflow selected.
The manager sees aggregate counts and charges without access to individual
workflows, results or files.

Only this preset includes `ManageWorkflowRetention`. The retention manager
cannot raise storage limits, renew workflow allowances or rename the daemon.
For each [retention request](../reference/control-api.md#workflow-retention)
the daemon checks both `InspectDaemonHealth` and `ManageWorkflowRetention`
with their current resource scopes. Removing either scope also prevents
the original actor from recovering a saved approval.

## Workflow and capability scope

Workflow scope can select an exact workflow, a finite set or explicit `any`. A legacy mechanical
run selector refers to the task workflow identity at this boundary; there is no independent graph
run owner. Discovery filters every candidate through the current workflow scope and returns no
hidden count. A cursor is bound to the actor, grant and daemon. Receipt lookup belongs to the
request's actor and rechecks current workflow authority.

Creation assigns unpredictable workflow identities. An operator allowed to create new workflows
currently needs explicitly acknowledged broad workflow scope. Narrow an actor to existing IDs for
later reads/edits when appropriate. `owner_actor` is provenance and does not act as an implicit
private-workflow filter: an actor whose grant covers another workflow may inspect it. Independent
daemons, credentials and roots are separate installations; a browser connection is not an authority
boundary implemented by local storage.

Capability allow scopes are conjunctive across identity, operation, category, provider, trust,
locality, peer and maximum side-effect class. A selector is `any` or a nonempty bounded `only` set;
an empty set never means wildcard. The chosen capability generation and actual execution resources
must fit the grant. Choosing a configured capability in the UI cannot widen it. Missing or refused
selection leaves the task queued with a reason, without an invented start.

## Files, artifacts and external effects

Filesystem roots use canonical absolute paths. Canonical Unix paths and uppercase drive-rooted
Windows paths retain platform-specific meaning; one platform's tests do not establish another's
containment. The host additionally owns durable native path claims for declared task read/write
roots, handles aliases and retains uncertain writers across restart. A path claim coordinates
admitted tasks; it is not a security sandbox for an untrusted executable.

Network profiles/destinations and exact secret references are independent permissions. A capability
allowlist does not grant network or filesystem access. Secret values never belong in task JSON,
URLs, logs or browser storage. Trusted process profiles pin executable identity, argument mapping,
materialized inputs, output bounds and supported lifetime behavior.

Artifact scope limits identities and sensitivities. Task-state inspection does not imply result
content permission: selected task reads expose `result_restricted`, and explicit result/download
routes refuse unauthorized bytes. Uploaded text is actor-owned and immutable; knowing an upload ID
does not permit another actor to bind it. Selected producer output is authorized and frozen before
use. Managed-resource generation, claims and verification remain independent protections.

## Revocation and diagnosis

Disable/rotate credentials for authentication revocation; change grants/revocation generation and
restart with a validated configuration for durable policy changes. Current requests, final entry,
streams and output reads enforce their relevant boundaries. Revoking a credential or requesting
stop does not prove a running external process stopped. Uncertain effects and writer claims remain
uncertain until evidence or an authorized reconciliation resolves them.

Use `milkdrift daemon authority` and capability inspection to diagnose permitted scope. Redacted
errors distinguish failed authentication, refused authorization, missing retained content and
conflicting generations. Do not repair an authority error by editing the store or copying a
credential into another connection. [Daemon operation](daemon.md) covers lifecycle and browser
hosting; [control API](../reference/control-api.md) defines requests and recovery.
