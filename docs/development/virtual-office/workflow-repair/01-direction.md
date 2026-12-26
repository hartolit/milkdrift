# 01 · Continue an investigation without changing its objective

**Owner** · Runtime and retention maintainer in phase A. Coordinate membership reads with
[03](03-assessment.md) and the expiry queue with [02](02-withdrawal.md). Follow the
[sprint rules](README.md#rules-for-every-assignment), [implementation](../../practices/implementation.md)
and [documentation](../../practices/documentation.md) practices.

## Reproduce both failures first

Add maintained regressions from the [review](../whiteboard/issues/steering-retention.md)
using [direction entry](../../../../crates/runtime/tests/durable_runtime/direction_entry.rs),
[expiry](../../../../crates/runtime/tests/durable_runtime/expiry.rs) and real redb. Through Control,
compare otherwise identical workflows with and without enrollment. Stop an optional task before
entry, advance 31 days and collect it. Add and stop batches of up to 32 through admission 4,096.
With zero active rows renew to 8,192 under a separate actor and try 4,097. Expect both to accept.

Separately, enroll, explicitly carry an optional task through a redirect, stop it before
entry and let automatic expiry visit it after 31 days. Verify it stays protected. Redirect
without carrying it. Require automatic collection without another edit or a named collection
call, including after restart. An earlier build leaves this task parked.

## Repair the ownership boundary

* [Runtime](../../../../crates/runtime/src/tasks/direction.rs) owns permission. Separate
  admission under a direction from active slot accounting. Prefer a direction bound to
  the accepted definition version and bounded explicit survivors. Preserve the difference
  between [initial enrollment and later carry](../../../../crates/runtime/src/tasks/direction/review.rs).
  Preserve visibility of eligible settled evidence. Missing proof must block use, including
  off-page tasks, model proposals, worker preparation, final entry and later tool steps.
  Update previews, checks, assessment, Control and both clients' views through one rule.
* Replace the growing permission list and its [repeated history copies](../../../../adapters/redb-store/src/task/decisions.rs).
  Append only the changed facts needed to verify each decision. Keep immutable definitions,
  approvals, exact receipts, late effects and old expenditure. Reconstruct only proven
  membership on supported copies. Raising the ceiling, dropping all settled IDs or forcing a
  redirect cannot satisfy this assignment.
* Give [the persistence port](../../../../crates/persistence/src/task.rs) bounded typed facts
  for runtime-owned retention changes. Cover carry, dissent, check protection, assessment
  and overlapping releases. Remove duplicated semantic tests from
  [store pin discovery](../../../../adapters/redb-store/src/task/retention/pins.rs) in this
  scope. Preserve independent validation, reference indexes, physical holds and final
  zero-reference and generation checks under the writer. Use the same eligibility rule for
  preview, named and automatic collection. [Commit](../../../../adapters/redb-store/src/task.rs)
  the wake with the change. Revisit already stranded entries by bounded, restartable backfill.
  No repeated history scan, spin on protected tasks or second scheduling owner.

## Verify and stop

Run blueprint tasks, persistence, runtime `durable_runtime`, Control `steering`,
`steering_scope`, `renewal_scope` and `task_authority`, redb `task_workflows`,
`application_state` and integrity tests. Exercise daemon retention and renewal, CLI and browser.
Interrupt either side of release, keep a second pin, release the last one and recover.
Test stale edits, carried inputs, current outputs, a late result and a real full live window.

Extend the [release growth exercise](../../../../tools/evidence/src/bin/connected-tasks/growth.rs)
and its [cost checks](../../../../tools/evidence/src/bin/connected-tasks/growth/cost.rs).
Compare both modes at 1, 257, 481, 4,096, 4,097 and 8,192 with fixed live width, real starts
and results, pre-entry stops, repeated expiry and restart. Keep the withdrawal control.
Account for document, decision and index bytes per edit as well as rows, receipts and
actual file traffic. Fail if ordinary work scans or rewrites accumulated identities.
Exit only with useful continuation, truthful exhaustion, automatic release and bounded work.
