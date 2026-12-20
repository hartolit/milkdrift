# 02 · Addressed storage and conversion

**In progress.** [The storage checkpoint](02-storage.md) still gates 03.
At `7100a8aa`, scoped point and page reads, changed task writes and output accounting passed
the [focused growth and recovery checks](../../verification-evidence.md#output-reservations-and-guarded-staging).
The control 3.8 revision at `c854036b` passed the 40 connected cases. The disposable
conversion now writes and reopens its private copy, checks projection digests and verifies
artifact content. Keep the old binary with its stopped source.

Edits and active workers still reconstruct task history. Finish separate history and decision
records, input versions and guarded indexes. Verify exclusive conversion, replay-only recovery,
host and peer dependencies, resumable interruption handling and activation before advancing.
The full gate remains assigned to [10](10-acceptance.md).
