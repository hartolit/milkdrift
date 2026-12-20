# 02 · Addressed storage and conversion

**In progress.** [02](02-storage.md) still gates 03. Continue using the
[orchestrator instructions](orchestrator.md). Tested through `d5281ae2` on Windows.
[Open attempts and readiness](../../verification-evidence.md#open-attempts-and-readiness)
passed 379 package tests and doctests, the connected CLI and all 41 connected
browser cases. Chrome [reconnected during a restart](../../verification-evidence.md#restart-with-a-connected-observer)
and a follow-up used the saved answer. At 513 admissions one waiting task
kept a single 2 MiB output reservation.

Physical 28 adds the work index to the [immutable task records](../../verification-evidence.md#immutable-task-records)
from physical 27. [Resumable conversion and activation](../../verification-evidence.md#resumable-conversion-and-activation)
passed 152 storage cases, 97 daemon cases, both ordinary two-daemon cases and
30 repository contracts. The CLI activated a disposable 27 copy and fenced
the original. No live owner was converted.

Control 3.9 [checks retained requests](../../verification-evidence.md#exact-receipt-lookup)
without executing a miss. [Input history](../../verification-evidence.md#supplied-input-history)
preserves repeated bindings and frozen starts from cutover.
[Guarded reads](../../verification-evidence.md#guarded-task-reads-and-discovery)
cover selected producers, proposal sources, recovery and search.

[Individual review](../../verification-evidence.md#individual-review-after-addressed-conversion)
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

A selected task still brings its history. Scheduling and worker transitions
now read open attempts and selected tasks, including direct producers and
a bounded planner page when needed. The index is still part of the workflow
envelope. New, larger and mixed edits and startup recovery still read the
complete task set. Next narrow singleton controls and retain outstanding
cleanup across restart. A settled dispatch can still own a native claim
after a failed release. Separate workflow decisions, claims, pins and expiry.
Check dependency and admission indexes, bounded reads, replay, host and peer
dependencies and growth before advancing.
The full gate remains assigned to [10](10-acceptance.md).
