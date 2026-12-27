# Sprint 4 · Continue a review without repeating work

Someone returning to a workflow should see whether a measurement started, what
a reviewer has spent and whether the evidence is ready for approval. A follow-up
should open on the accepted task even in a long workflow. If a producer fails,
the reviewer can still redirect a future reader to distinct evidence. Changing
labels, timing or the selected page cannot authorize another external attempt.

The [roadmap](../../../product/roadmap.md) authorizes this sprint. Use the
[orchestrator](orchestrator.md) to coordinate the repairs and final verification.
The [first review](../../verification-evidence.md#assessment-review-at-3b2f0612) used `3b2f0612` as its base.

## Reopened after independent review

The owner reopened Sprint 4 at `2c70ecf4`. Checkpoint `a6becdd2` preserves
the first three phases and their original checks. Retain the six linked
assignments. Correct the following gaps in parallel on the integrated
revision, then repeat [06](06-acceptance.md) in full. Follow the
[orchestrator](orchestrator.md), [implementation](../../practices/implementation.md)
and [documentation](../../practices/documentation.md) practices.
Use [cohesive review](../../practices/cohesive-review.md) to challenge
the candidate with fresh reviewers before closing.

## Assignments and handoffs

| Phase | Assignment and owner | Current handoff |
| --- | --- | --- |
| Repairs | [01](01-operations.md) and [02](02-checks.md) · Runtime | `ea061978` refused an impossible new reader and preserved old history. Independent review reproduced loss of the same reader after changing only owner approval. `fb23ce21` kept the observations and tested a redirect separately. All 94 admission and 197 durable checks passed. |
| Repairs | [03](03-storage.md) · Coordinator | `db160d81` refused a repeated reservation rewrite while permitting the initial freeze. Reproduced before repair, then 140 storage checks passed including rollback and reopen. `b17b3dac` made fixture fields mandatory and passed its focused case. Supported-copy qualification still due. |
| Repairs | [04](04-removal.md) · Coordinator | Retain earlier removals. Check production features and API inventories on the final revision. |
| Repairs | [05](05-return.md) · Browser and coordinator | `a123d228` returned the matching charge for limit advice. Seventeen grant cases passed. `a972e76d` corrected stale cursors, repeated reads and lost downloads. The daemon rejected a changed grant with HTTP 400. `3df05cc1` reproduced and fixed stale page errors and late successes after a new observation. All 75 component cases passed. `34e8f520` covered both CLI decisions, nine cases passed. |
| Repairs | [06](06-acceptance.md) · Peer and coordinator | Ten-millisecond maintenance prolonged the same post-replay wait to 9.53 and 10.27 seconds versus 6.62 and 6.21 at the default cadence. `40e6ea85` removed an empty commit. `fe4a9ba4` kept the 12-second bound. Mismatched proof failed after entry and confirmed shutdown and removal. `ac618b98` separated cancellation from natural completion. Real-daemon pilot passed. `0107c06a` checked both CLI input modes and a delayed signal. `180f865c` proves helper arrival. `c458f5cf` tested a child cleanup panic. |
| Acceptance | [06](06-acceptance.md) · Coordinator | `902473e8` exposed a restart race at generation 24. Pending releases fell from one to zero. `11f546e4` and `eb082ddf` wait for cleanup. `57effe06` exposed a stale pause at 105 versus 107. `3562b54c` checks the rejected request and the unchanged work before resubmission. `17cae66b` passed strict checks, 1,580 automatic cases, 349 stress cases and physical rehearsal. Fresh review reproduced an owner unable to disable assessment after an unused executor disappeared. All four direction cases passed after repair. Repeat full qualification. |

Use private `target/sprint4/reopen/` for the clock and new evidence.

## Working agreement

* Follow [AGENTS.md](../../../../AGENTS.md) in order, the [practice guide](../../practices/README.md)
  and [workflow](../../workflow.md). Use [0054](../../../decisions/0054-continuous-workflows.md)
  for reconsideration and [0055](../../../decisions/0055-stopped-store-adoption.md)
  for preserved evidence. Inspect actual callers, manifests, tests and history first.
* Reproduce through the owning public operation. Add maintained regressions with
  independently chosen expected outcomes, including a permitted alternative.
  Exercise refusal, interruption and recovery. Finish the callers, old-path
  removal, canonical explanations and evidence with each change.
* The owner can deliberately direct work through the existing authorized edit.
  A reviewer cannot infer permission to repeat from settlement, redirect, label
  changes or reauthorization. Keep check-specific grants separate from comparing
  work across checks. Never infer a new permission from missing historical facts.
* Use Rust for backend fixtures, local controlled endpoints and disposable
  installations only. Svelte work covers the specified interactions and checks.
  Exclude live data and services, deployment, paid calls, unrelated product work
  and removal of supported stores. Keep private fixture material out of Git.

## Exit

All six findings need an evidenced disposition. The obsolete surfaces must be
gone and each retained historical difference or independent protection must have
a demonstrated purpose. Verify the repaired operations together, including the
cases that should still wait or refuse. An unresolved in-scope failure keeps
acceptance open. Preserve the checked packet, close the office and stop.
