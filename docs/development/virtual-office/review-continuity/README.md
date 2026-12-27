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
| Repairs | [01](01-operations.md) and [02](02-checks.md) · Runtime | `db569b14` passed model admission, workflow, assessment7 and stopped-copy checks. The settled and unsettled orders refused repeat entry. Regrant preserved the unchanged reader. New impossible readers and replies on stale observations stayed blocked. Swapped names kept the charge. F1 through F4 recorded in `f6d1fd5c`. |
| Repairs | [03](03-storage.md) · Coordinator | `db569b14` passed 350 release cases, eight reader cases, full withdrawal on three accounts and three growth runs through 8,192. `costs_both.log` confirms 34 reads and zero rewrites at the last replacement in both active modes. Both stopped an entered process, preserved the survivor and refused changed reuse. `inputcheck7.log` verified hashes. |
| Repairs | [04](04-removal.md) · Coordinator | `db569b14` passed api7 and production feature checks. Both inventories for 21 libraries retain the earlier removals. The deadline and cumulative charge exports have consumers. `f6d1fd5c` records the review and limits. |
| Repairs | [05](05-return.md) · Browser and coordinator | `db569b14` passed 280 units and 57 Chromium cases with confirmed shutdown. All three follow-ups matched the receipts with one submission. F5 and F6 and the scripted-use limit are recorded in the evidence. All 12 heavy control trials placed the three arrivals inside the first turn (`overlap7.log`). |
| Repairs | [06](06-acceptance.md) · Peer and coordinator | `db569b14` unpaired7 stayed blocked at 250. Pair 0 required two approvals and finished at 259. Independent evidence review confirmed the three lookups, repair before the fourth lookup, release and ten listed passes. `mixture7` deliberately exited 101 as in `mixture5`. All three removal records, five exits per run and the failure shutdown matched. All 108 prior and 15 new volumes preserved (`ownership7.log`). |
| Acceptance | [06](06-acceptance.md) · Coordinator | `db569b14` passed all 33 strict checks with `3b2f0612` as the change scan base. All 1,597 Rust cases reconciled, including ten manual cases. A final independent read matched the claims to the evidence. `inputcheck7.log` confirms hashes and inventory after pressure7. Eight documentation and two CLI documentation checks passed. Preserve this checkpoint, remove the packet and rerun repository contracts. No successor sprint. |

Private `target/sprint4/reopen/` holds the clock and prior results.
The eight files returned on top of `9b09dcca` matched the recovery
copy in `resume-0OaGTe/` before integration. The logs above are in
`qualified7/`. The [final evidence](../../verification-evidence.md#reopened-review-on-linux)
distinguishes the observed cases from the remaining limits.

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
