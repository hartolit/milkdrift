# Sprint 4 · Continue a review without repeating work

Someone returning to a workflow should see whether a measurement started, what
a reviewer has spent and whether the evidence is ready for approval. A follow-up
should open on the accepted task even in a long workflow. If a producer fails,
the reviewer can still redirect a future reader to distinct evidence. Changing
labels, timing or the selected page cannot authorize another external attempt.

The [roadmap](../../../product/roadmap.md) authorizes this sprint. Use the
[orchestrator](orchestrator.md) to execute the three phases in this checkout.
The [review](../../verification-evidence.md#assessment-review-at-3b2f0612)
established F1–F4 on `3b2f0612`. F5 is a contradiction in the current guidance.
F6 is a risk identified in source. Exercise both clients before claiming a repair.

## Assignments and handoffs

Each row names the accountable owner and focused checks. Follow the linked
assignment for its counterexamples and remaining checks. Complete A before B,
then run C. Within a phase, coordinate parallel work under the orchestrator.
[06](06-acceptance.md) owns the full local gate and integrated operator journey
under the [multi-phase schedule](../../workflow.md#explicit-multi-phase-sprint-schedule).

| Phase | Assignment and owner | Focused checks | Current handoff |
| --- | --- | --- | --- |
| A | [01 · Entered and future operations](01-operations.md) · Runtime maintainer | F1, F4, model admission, runtime, peer recovery | `30838fc6` passed both enrollment and redirect orders, replacement, expiry, full comparisons and the peer redirect in isolation. Repeat physical pairs in 06. |
| A | [02 · Check grants and observations](02-checks.md) · Assessment maintainer | F2, F3, steering, admission and reviewer manifests | `30838fc6` passed grant permutations, amend before regrant, running entry, late proof, control plane and unattended review. Check browser return in 05. |
| A | [03 · Storage and supported history](03-storage.md) · Persistence maintainer | Adoption, integrity, pressure, inherited permission costs | `30838fc6` passed the storage suites, interrupted copies, archived withdrawal accounts and [permission comparison](../../verification-evidence.md#review-history-and-permission-costs). Repeat on the final build in 06. |
| B | [04 · Remove unused interfaces](04-removal.md) · Contract maintainer | Provider negotiation, runtime callers, API and dependency checks | Await A |
| B | [05 · Return across pages](05-return.md) · Daemon and client maintainer | F5, F6, control plane, CLI, web and connected returns | Await A |
| C | [06 · Integrated acceptance](06-acceptance.md) · Orchestrator | Full gate, independent challenges and actual clients | Await A and B |

Replace each handoff with its tested commit, checks, limits and exact next action.
Use the [office procedure](../README.md#assign-execute-and-review) for interruptions.
Keep raw output in private ignored directories. A passing handoff establishes
only the covered behavior.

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
