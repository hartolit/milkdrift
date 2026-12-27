# 01 · Remember entered work and release replaced plans

**Owner** · Runtime maintainer, phase A. Follow the [working agreement](README.md#working-agreement),
[implementation](../../practices/implementation.md) and [documentation](../../practices/documentation.md).
Agree on the entry evidence with [02](02-checks.md) and its stored form with
[03](03-storage.md). Runtime owns comparison across the workflow.

## F1 · Change the order of settlement and redirect

Extend [Control's scope tests](../../../../crates/control/tests/model_admission/assessment/scope.rs).
Prepare a review, disable it, submit a manual measurement and let it enter.
Use the same redirect with the earlier evidence as dissent and no carry. In
one run settle just before redirect and in the other just after. Reopen redb,
authorize the reviewer again and propose the same measurement under a new
alias. The first ordering admitted a second entry at the review base.

Require atomic refusal in both orders. Check actual entries, decisions, charges,
aliases and exact replay through worker processing and restart. Include another
check, an operation outside the current task page, released detail after expiry,
a late or uncertain report and an owner-directed permitted alternative.
Verify that a genuine change of evidence allows useful work.

Trace [direction selection](../../../../crates/runtime/src/tasks/selection.rs),
[redirect memory](../../../../crates/runtime/src/tasks/assessment/policy.rs),
[response admission](../../../../crates/runtime/src/tasks/assessment/response.rs)
and [entry](../../../../crates/runtime/src/tasks/effects.rs). A redirect sees
only part of the task set. Retain the comparable identity of relevant entered
work at the durable entry boundary, including manual work while review is
disabled. Check pending proposals and intervening edits before effects.
Cover concurrent reviewers, pre-entry stop or refusal, and recovery between
the durable entry intent and external observation. Never treat missing proof
as non-entry. Preserve the existing authority for deliberate manual work.

## F4 · Revise a reader that can never start

Adapt the future-reader case in [assessment.rs](../../../../crates/control/tests/model_admission/assessment.rs).
Admit a measurement with a 1,024-byte output and a reader requiring that
publication. Return 2,048 bytes to fail the measurement. Confirm that the
reader remains queued and has never frozen. At its exact version, revise it
to use a different settled, authorized named publication already in the
review. Include both sources in the proposal. Require the replacement to
run on those bytes. Retain the control that reads the failed settlement.

Separate the temporary claim of an admitted future version from the lasting
[evidence of an attempt](../../../../crates/runtime/src/tasks/assessment/operations/identity.rs).
Release only a proven superseded, unentered reservation in the transaction
that replaces or removes it. Failed edits, a stale version, concurrent
freeze, pause, revoked authority or an unrelated change cannot erase an
attempt. Test wrong-scope, expired and genuinely unresolved inputs, pending
duplicates in one batch and across batches, rollback and lost replies.
Keep accepted decisions and counts intact. Reuse [effective selection](../../../../crates/runtime/src/tasks/inputs.rs)
for corrections, optional inputs and frozen values.

## Verify and stop

Bound memory and reserve its cost before committing work. Test full memory,
expiry and restart. Exhaustion must explain the affected automatic hold while
leaving authorized manual control, settlement and cleanup possible. Remove the
redirect scan as an authority for repeats. Avoid a new ledger or history scan.

Run Control `model_admission`, `steering`, `steering_scope` and `task_authority`,
runtime `durable_runtime`, redb `task_workflows` and the daemon's peer redirect
case. Preserve the [outcome matrix](../../../../crates/control/tests/model_admission/assessment/outcomes.rs).
Exit when duplicate entry is prevented in both orders and a distinct authorized
replacement completes without rewriting the original failure.
