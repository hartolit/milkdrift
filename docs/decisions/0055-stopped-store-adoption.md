# 0055 — Adopt supported work on a stopped copy

The [continuation decision](0054-continuous-workflows.md) depends on being able
to return to the same evidence, commitments and authority. The [architecture
review](../development/verification-evidence.md#architecture-review-checks)
found that a full history could prevent withdrawal and that a change of
direction could strand a settled task. A fresh workflow would lose the
original decisions. Reinterpreting an earlier digest could authorize another
external action that the owner had already paid for.

## Decision

Move supported task stores directly to physical and internal format 49 on
a private stopped copy. The [version table](../reference/versions.md) owns
the precise input combinations. This extends the decision that introduced
format 48. A format 48 writer could mistake an admitted plan for a completed
attempt or lose an actual attempt at redirect. It also keyed grants by
changeable names. It cannot safely resume the new records.
Keep manual document 7 and document 8, including old task versions and
worker selections. Keep the original receipts and grant claims byte for byte.
An earlier request may be compared with its accepted receipt. A miss cannot
dispatch the obsolete request.

Use the proof the source actually recorded. Its last permission list can
justify the exact task versions on the stopped copy. Attach that permission
to each matching row and keep a digest in the workflow. Subsequent edits
need no copy of the old list. Later definitions carry their own direction.
A bounded sweep revisits parked settlements, then restores normal rotation.

Reconstruct outstanding review proposals from accepted commands. Compare
entered work across checks using frozen inputs. An unstarted revision can
release a claim only for the superseded version. Retain the old decisions,
including opaque operation keys. Missing comparisons or an ambiguous grant
can affect every check in a workflow. Hold automatic review there and leave
the owner free to direct individual tasks. Neither missing evidence nor a
change of name grants another attempt.

Reserve withdrawals when accepting new work. Old stores can already have
spent their last ordinary slot or byte. Give only the uses waiting at cutover
one withdrawal each. Retire that space on activation or bind it to the
withdrawal receipt. A general increase would let another save take the last
slot again.

## What survives a removed operation

Retain the bytes that explain an accepted result, including old grant
selectors and opaque serving requests. Read authority on the saved
workflow still applies when the supplied destination differs. Check it
before reporting a conflict. An exact historical comparison requires
neither an executable old command nor a new grant for it.

The earliest supported installation already refused editing transfers.
No accepted use from these stores could inherit a writer or suspend one.
Keep the literal null parent field because the store checks the exact
encoding. Require every editing claim in its original binding order and
reject two simultaneous editors. Physical stop and generation checks remain
independent. This retires the transfer part of
[0039](0039-managed-resource-ownership.md).

Keep the explicit fresh marker in model requests. Omitting it would change
accepted digests and leave ambiguous input. The direct host can reject
old inline and locally readable requests before admission. A peer may
stage an artifact after acceptance. In that case the host keeps the
receipt and checks the document before provider entry. A new task can
still select a named output and one invocation can still exchange tool
messages. Neither requires the graph reconstruction in
[0036](0036-explicit-model-continuation.md).

Version 1 model requests now reject generic `file` and `artifact` message
parts at decoding. No valid profile could send them. Text and selected image
parts keep their encoding, as do whole requests supplied as artifacts.
Retain earlier serving requests as opaque inputs for receipt comparison.
Comparing a retry must never require decoding those inputs as a new call.

## Consequences

Checking a stopped copy costs time and private disk space. Operators retain
the unmodified source and must verify the installed owner before activation.
Keeping one final reader avoids a chain of intermediate formats and repeated
authority decisions. Development checkpoints are disposable. Retain a reader
only for identified supported data or a specific recovery obligation.
Revisit this choice if a supported installation cannot be stopped and copied
within its operating limits. Dropping an existing supported source needs a
separate owner decision.
