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
| Repairs | [01](01-operations.md) and [02](02-checks.md) · Runtime | `db569b14` passed workspace7 including model admission, durable operation, regrant and observation cases. Independent review changed the regrant order. Recheck both settlement orders, entry and spending via assessment7. |
| Repairs | [03](03-storage.md) · Coordinator | `db569b14` passed eight archived reader cases (`copies7.log`) with source hashes intact. `withdraw7.log` confirms withdrawal, reopen, exact replay and conflict on physical 47 accounts at 4,095 and 4,096 commands and the byte limit at 1,056. Run stress7 and check final growth costs. |
| Repairs | [04](04-removal.md) · Coordinator | `db569b14` passed api7 and production feature checks. Both inventories for 21 libraries retain the four reviewed package changes. New evidence exports bind child input to the original deadline. Runtime supplies a typed charge to the daemon. Reconcile this in the final evidence. |
| Repairs | [05](05-return.md) · Browser and coordinator | `db569b14` passed 280 units, checks, lint and production build. Both receipt cases passed in Chromium on the pinned debug set (`paging7.log`). Run canvas7, visits7 and assessment7 on the release set, then peer return. |
| Repairs | [06](06-acceptance.md) · Peer and coordinator | `db569b14` passed automatic peer redirect and the CLI check (eight tasks from one initial task and three model batches). Both external scenarios succeeded in fixture mode only (`external/report.json`). Next verify turnover7 and three physical peer outcomes after visits. |
| Acceptance | [06](06-acceptance.md) · Coordinator | `db569b14` passed all probes, 33 strict checks and workspace7. Of 1,597 listed, 1,587 passed automatically including 16 doctests plus a repeated child. Pinned all ten manual cases. Mount and refusal passed (`mount7.log`), lifecycle next. Growth and Chromium continue. |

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
