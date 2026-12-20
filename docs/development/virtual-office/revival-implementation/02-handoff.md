# 02 · Addressed storage and conversion

**In progress.** [02](02-storage.md) still gates 03. Continue using the
[orchestrator instructions](orchestrator.md). Tested through `7492775e`, including
[controller and peer assertions](../../verification-evidence.md#retained-peer-and-controller-tasks)
on the production changes at `88af6202`. On Windows, 358 focused package tests and
doctests, 94 daemon cases, both ordinary two-daemon cases, 30 repository contracts,
the connected CLI and 41 connected browser cases passed.

Control 3.9 [checks retained requests](../../verification-evidence.md#exact-receipt-lookup)
without executing a miss. [Input history](../../verification-evidence.md#supplied-input-history)
preserves repeated bindings and frozen starts from cutover.
[Guarded reads](../../verification-evidence.md#guarded-task-reads-and-discovery)
cover selected producers, proposal sources, recovery and search.

Five [disposable copies](../../verification-evidence.md#reopened-task-evidence) passed
checks across 75 workflows and 313 receipts. No live store was migrated. Keep the old
binary with its stopped source. [Individual review](../../verification-evidence.md#individual-review-after-addressed-conversion)
now covers queued, frozen and saved planners in physical 25.
[Cancellation discovery](../../verification-evidence.md#cancellation-discovery) rotates
across bounded pages and checks the named task at delivery.
[Copy checks](../../verification-evidence.md#preserving-the-rest-of-a-generation) compare
unchanged records and files and reject receipts ahead of their workflow.
[Receipt pages](../../verification-evidence.md#complete-receipt-pages) now cover
both full-width storage identities during inspection and backup.

[Input replacements](../../verification-evidence.md#replacing-supplied-values)
can reuse an accepted graph when no final value grows in its slots.
[Worker checks](../../verification-evidence.md#worker-reads-and-settlement)
read one task before preparation, on return and during reconciliation.
[File ownership checks](../../verification-evidence.md#file-ownership-during-staging)
refuse a second hard link to a guarded database, artifact or staged file.

New, larger and mixed edits, scheduling, final entry, report writes and startup recovery
still reconstruct task history. Next, separate immutable definitions, starts, ordered reports,
outcomes and decisions. Commit dependency, readiness, open attempt, pending admission,
claim, pin and expiry indexes with the same guarded change. Verify bounded reads, resumable
conversion, replay, host and peer dependencies and exclusive activation before advancing.
The full gate remains assigned to [10](10-acceptance.md).
