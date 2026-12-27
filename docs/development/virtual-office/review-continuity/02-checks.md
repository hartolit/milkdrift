# 02 · Keep spending and review authority with the requirement

**Owner** · Assessment maintainer, phase A. Follow the [working agreement](README.md#working-agreement),
[implementation](../../practices/implementation.md) and [documentation](../../practices/documentation.md).
Own [policy](../../../../crates/runtime/src/tasks/assessment/policy.rs) and
coordinate operation changes with [01](01-operations.md) and adoption with [03](03-storage.md).

## F2 · Exchange names without transferring a grant

Use the two [protected checks](../../../../crates/control/tests/model_admission/assessment/scope.rs)
with the same verifier and output but different positive values. Authorize one,
spend a round on an empty `ask` and exchange only the names in one amendment.
Both names remain present. Before reauthorization, process the workflow and
confirm the old grant cannot launch on the other requirement. Reauthorize
the original requirement under its new name with a one-round ceiling. Require
refusal for spent rounds. Raise the ceiling under the owner's grant and prove
the next permitted launch charges the original account and preserves its streak.

Reconcile requirements across the entire edit before reusing a name. Test a
three-way permutation, a new label, remove and reintroduce, repeated swaps,
changes in approval restrictions, a genuinely changed criterion, and the
objective when there are no checks. Treat ambiguous matches conservatively.
Preserve separate grants even when checks share sources. Changing the link
between reviewer and requirement needs fresh authorization. Check pending and
entered reviews, superseded replies, refusal replay, grant change, exhaustion,
restart and bounded account capacity. Demonstrate that progress can clear a
streak without replenishing cumulative spending. Preserve the behavior of
[direct amendments and approvals](../../../../crates/runtime/src/tasks/direction/review.rs).

## F3 · Tell a frozen selection from external entry

Prepare a verifier, let the runtime tick and hold its dispatch before entry.
Protect that verifier, enable the check and inspect the actual bounded
[review manifest](../../../../crates/runtime/src/tasks/assessment/context.rs).
Compare its entry field with the durable task. It must be false here and
true after entry even when both snapshots say running. Test a pause, failed
preparation, stop before entry, uncertainty, late proof and recovery.

Use the same entry fact for reviewer context, change detection and source
revalidation. An entry transition must invalidate a materially stale proposal.
It alone cannot establish progress, success, a physical release or another
automatic spending allowance. Keep earlier frozen manifests and receipts
exact. Coalesce relevant changes and leave unrelated branches asleep.

## Verify and stop

Follow [bounded reconsideration](../../../decisions/0054-continuous-workflows.md#bounded-reconsideration)
through [launch](../../../../crates/runtime/src/tasks/assessment/admission.rs),
response and the [public review](../../../reference/control-api.md#ongoing-assessment).
Run Control `model_admission`, `steering`, `steering_scope`, `renewal_scope`,
runtime `durable_runtime`, redb decision and integrity cases, daemon
`control_plane` and the [unattended return](../../../../tools/evidence/README.md#leave-an-assessment-unattended).
Check displayed spending, wait reasons and scope. Stop when no permutation
resets spending or moves a grant, and observed entry tracks the actual transition.
