# 0055 — Adopt supported work on a stopped copy

The [continuation decision](0054-continuous-workflows.md) depends on being able
to return to the same evidence, commitments and authority. The [architecture
review](../development/verification-evidence.md#architecture-review-checks)
found that a full history could prevent withdrawal and that a change of
direction could strand a settled task. A fresh workflow would lose the
original decisions. Reinterpreting an earlier digest could authorize another
external action that the owner had already paid for.

## Decision

Move supported task stores directly to physical and internal format 48 on
a private stopped copy. The [version table](../reference/versions.md) owns
the precise input combinations. Physical 47 joins the earlier supported sources.
Keep manual document 7 and document 8, including old task versions and
worker selections. Keep the original receipts and grant claims byte for byte.
An earlier request may be compared with its accepted receipt. A miss cannot
dispatch the obsolete request.

Use the proof the source actually recorded. Its last permission list can
justify only the corresponding accepted work. Later definitions carry their
own direction. A bounded sweep revisits parked settlements, then restores
normal rotation. An opaque assessment key keeps its place in the history and
requires manual review when it cannot rule out a repeat.

Reserve withdrawals when accepting new work. Old stores can already have
spent their last ordinary slot or byte. Give only the uses waiting at cutover
one withdrawal each. Retire that space on activation or bind it to the
withdrawal receipt. A general increase would let another save take the last
slot again.

## Consequences

Checking a stopped copy costs time and private disk space. Operators retain
the unmodified source and must verify the installed owner before activation.
Keeping one final reader avoids a chain of intermediate formats and repeated
authority decisions. Development checkpoints are disposable. Retain a reader
only for identified supported data or a specific recovery obligation.
Revisit this choice if a supported installation cannot be stopped and copied
within its operating limits. Dropping an existing supported source needs a
separate owner decision.
