# 02 · Addressed storage and conversion

**In progress.** [02](02-storage.md) still gates 03. Continue using the
[orchestrator instructions](orchestrator.md). Tested through `e248dde6` on Windows.
[Open attempts and readiness](../../verification-evidence.md#open-attempts-and-readiness)
passed 379 package tests and doctests, the connected CLI and all 41 connected
browser cases. Chrome [reconnected during a restart](../../verification-evidence.md#restart-with-a-connected-observer)
and a follow-up used the saved answer. At 513 admissions one waiting task
kept a single 2 MiB output reservation.

Physical 32 [keeps individual invocation proofs](../../verification-evidence.md#retained-invocation-proofs).
The workflow lists open entries and unsettled managed selections. A closed
proof retains provenance without output credit. The combined run passed 465
tests and doctests, the daemon passed 97 plus two ordinary peer cases, the
CLI and 17 Chromium cases passed, and 22 stopped fixtures stayed unchanged.
The earlier binary refused the activated copy.

Physical 31 [indexes consumers, artifacts and task times](../../verification-evidence.md#consumer-and-artifact-indexes).
Input-only edits now check new or growing values against affected definitions.
A 224-consumer fixture crossed a page boundary. An entered task published at
capacity without using another's reservation. The packages passed 455 cases,
the daemon passed 97 plus two ordinary peer cases, the CLI and 17 Chromium
cases passed and 20 stopped fixtures stayed unchanged. Earlier decision rows
and executor acknowledgments survive offline conversion.

Physical 30 [separates workflow decisions](../../verification-evidence.md#workflow-decisions-and-proposal-history).
Active proposals stay in metadata. Closed decisions link to their source and
allocated tasks. The combined package run passed 434 cases, the daemon passed
97 plus both ordinary peer cases, and ten Chromium cases and the CLI passed.
Eighteen stopped fixtures stayed unchanged. A test caught and fixed a missing
rejection check before repair. The previous binary refused an activated copy.

Physical 29 [records unconfirmed executor releases](../../verification-evidence.md#pending-executor-releases)
at settlement. Restart selects open attempts and pending terminal releases.
A 24-task fixture requested three rows on the first restart and one on the
second. The integrated package run passed 413 cases before a final physical 28
conversion refusal test, which passed separately. The daemon passed 97 cases,
two ordinary peer cases, the CLI and six connected browser tests. Fourteen
stopped fixtures retained their hashes and timestamps. The previous binary
refused an activated disposable 29 copy. [Individual controls](../../verification-evidence.md#guarded-workflow-controls)
read open clocks and at most one other subject.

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
envelope. [Appending tasks](../../verification-evidence.md#adding-work-to-an-accepted-graph)
reads the direct producers, model source, inputs and open starts. It passed
189 package cases, 47 control-plane cases, 11 Chromium cases and the CLI.
Changing prior definitions, extending earlier corrective lineages and mixed
batches still use a complete read. Finish bounded edits and corrective
accounts, verify host and peer dependencies and repeat growth, recovery
and replay checks before advancing. Expiry itself belongs to 03.
The full gate remains assigned to [10](10-acceptance.md).
