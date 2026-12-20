# 02 · Addressed storage and conversion

**In progress.** [02](02-storage.md) still gates 03. Continue using the
[orchestrator instructions](orchestrator.md). The last tested executable commit is
`3b9fed9a`. Control 3.9 checks a retained create or edit without executing a miss.
[Client evidence](../../verification-evidence.md#exact-receipt-lookup) includes the CLI,
independent JSON and 40 connected browser cases.

The [growth and conversion checks](../../verification-evidence.md#output-reservations-and-guarded-staging)
cover changed task rows, scoped point and page reads, output accounting and planner holds.
At `b6969285` the disposable conversion reopened its copy and compared 153 receipts across
three fixtures. No live store was migrated. Keep the old binary with its stopped source.

Resume with input history from cutover. Edits and active workers still reconstruct task
history. Finish separate history and decision records, guarded indexes and bounded reads.
Verify host and peer dependencies, resumable conversion, replay and exclusive activation
before advancing. The full gate remains assigned to [10](10-acceptance.md).
