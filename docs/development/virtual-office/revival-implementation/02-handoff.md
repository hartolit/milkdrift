# 02 · Addressed storage and conversion

**In progress.** [The storage checkpoint](02-storage.md) still gates 03.
At `7100a8aa`, scoped point and page reads, changed task writes and output accounting passed
the [focused growth and recovery checks](../../verification-evidence.md#output-reservations-and-guarded-staging).
Continue using disposable generations. Keep the old binary with its stopped source.

Edits and active workers still reconstruct task history. Finish separate history and decision
records, input versions and guarded indexes. Verify exclusive conversion, replay-only recovery,
host and peer dependencies, hold behavior, interruption and activation before advancing.
The full gate remains assigned to [10](10-acceptance.md).
