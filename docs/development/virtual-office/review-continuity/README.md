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
| Repairs | [03](03-storage.md) · Coordinator | `db160d81` and `b17b3dac` block rewrites with or without a repeated row. Independent review challenges the shape of the first freeze and the move to entered history. Check permitted substitutions and add redb transition cases before supported copies. |
| Repairs | [04](04-removal.md) · Coordinator | Retain earlier removals. Check production features and API inventories on the final revision. |
| Repairs | [05](05-return.md) · Browser and coordinator | 141 initial tests, lint and type checks passed. The browser worker reproduced a stale summary after an earlier list refresh completed across a first hint in `qualified6/browser-worker/recent-red.log`. Update App and rerun. |
| Repairs | [06](06-acceptance.md) · Peer and coordinator | `f55852ab` passed 63 evidence checks including PID and socket closure with both CLI input modes, formatting and Clippy (`qualified6/processes6.log`, `linttools6.log`). Timing review found shutdown could join a pipe reader while its writer lived. The reviewer now owns `main.rs` and `delivery.rs` for a bounded shutdown and a regression. Recheck before the browser rehearsal. |
| Acceptance | [06](06-acceptance.md) · Coordinator | At `dcde0d1b` all eight inherited files match `resume-0OaGTe`. Both pre-spawn deadline regressions passed in `qualified6/exhausted6.log`. `mixture5` put a known failing pair through the positive test. Exit 101 on Failed versus Completed confirmed the control, removal and five exits succeeded and nine new volumes were preserved across all three runs. Check child exit and review returns, then rehearse before freezing 06. |

Use private `target/sprint4/reopen/` for the clock and new evidence. The
eight files handed back on top of `9b09dcca` have a verified recovery copy
in `resume-0OaGTe/` there. Compare against the live diff before resuming.
Keep earlier results and use fresh output paths.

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
