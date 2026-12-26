# milkdrift-authority

`UseMethod` opens the daemon's shared library. Editing a shared source also
requires `EditMethod` and ownership. Workflow inspection, editing and execution
remain independent checks on the consumer and the selected workflow.

`InspectProject` permits scoped folder discovery and selection. `ManageProject`
permits registration changes. Neither grants capability invocation. Check the
[project presets](../../docs/operations/authority.md#project-folders) before issuing a new grant.

This crate evaluates explicit grants for workflow commands and independent capability execution.
An immutable grant binds an actor, allowed operations, resource selectors, numeric ceilings, a
validity interval and a revocation generation. Humans, services and model-proposed work face the
same evaluator. A grant's title or preset never creates extra permission.

`AuthorityGrantBuilder` constructs the current schema-5 grant. `AuthorityGrant::from_json` accepts
only that bounded contract and rejects duplicate fields, unsupported versions and unknown selectors.
`GrantSetEvaluator` checks an exact request against the current grant set and revocation information.
Schema-3 `AuthorityDecisionSnapshot` retains the request and its decision with a verified digest.
Old grant and decision schemas are refused; changing a document's schema number is not a migration.

Workflow scope applies to admission, edits, cancellation, discovery and reads. Capability scope also
checks the exact operation, selected generation's category, side effects, locality, peer, trust zones
and execution trust class. Adapter requirements contribute filesystem, network and secret facts.
Artifact metadata and content require their own identity and sensitivity scope. Daemon diagnostics,
peer administration and independent workspace access retain separate scopes.
`RenameDaemon` additionally requires the daemon configuration resource fact and scope. It is
independent of workflow editing and does not require a workflow identity. The added operation does
not change existing schema-5 grant bytes or their digests; granting it requires a new grant revision.

`SteerWorkflow`, `AmendWorkflowCriteria`, `ApproveWorkflowEvidence` and `AssessWorkflow` each require
an explicit grant and both workflow and run coordinates for the same task workflow.
They belong to the authenticated actor. `ExecutionAuthorityBasis::request` refuses
to derive these commands from a frozen start, even for an owner who could issue
them directly. The evaluator also rejects requests carrying execution or peer
provenance. Control and runtime must check the actual submitter and the
workflow's protected requirements. See the [operator presets](../../docs/operations/authority.md#manual-workflow-decisions).

For ongoing work, `AssessWorkflow` lets the owner authorize bounded reviews.
Only the new `workflow_assessor` preset adds this operation to the existing
owner grant. Control checks the exact grant again when commissioning a review
and when acting on its response. A model cannot delegate another review,
and changing the current grant does not transfer an earlier permission.

`IncreaseWorkflowStorage` requires both daemon configuration and detailed
health facts and matching scopes. The host checks `InspectDaemonHealth`
separately before disclosing balances or the original approval.

At external entry, runtime re-evaluates the accepted actor/grant lineage against current authority.
Revocation or expiry can stop entry even after local preparation. An accepted command receipt retains
a past result; reads and replay responses still require current permission to disclose it.

Numeric grant ceilings authorize one request. The task runtime separately owns cumulative workflow
consumption and reserves enforceable resource maxima before entry. A grant with an absent allowance
does not imply unlimited external work. Capability-host and managed-resource owners retain their
own operational admission, physical identity and stop-evidence protections.

The [contract tests](tests/contracts.rs) cover canonical documents, hostile bounds, revocation,
expiry, type separation and each retained refusal family. [Selector tests](tests/selectors.rs) cover
explicit allowlists and wildcards, and workflow scope tests preserve filtered discovery/read behavior.
