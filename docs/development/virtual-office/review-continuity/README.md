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
| A | [01 · Entered and future operations](01-operations.md) · Runtime maintainer | F1, F4, model admission, runtime, peer recovery | `30838fc6`, `f37f0f6a` and `d74d1f47` checked together at `e480e921`. Control, recovery and the endpoint refused repeats on both sides of redirect. Entry, expiry and uncertain preparation survived restart. Readers ran on different verified bytes after failure or omission. No live provider was used. |
| A | [02 · Check grants and observations](02-checks.md) · Assessment maintainer | F2, F3, steering, admission and reviewer manifests | `30838fc6` and `b7624b38` checked at `e480e921`. Running entry invalidated stale work. Exchange, regrant, overflow, restart and four split histories passed. The browser confirmed the actual second round. Unprovable charges still hold automation. |
| A | [03 · Storage and supported history](03-storage.md) · Persistence maintainer | Adoption, integrity, pressure, inherited permission costs | `30838fc6` through `f37f0f6a` checked at `e480e921`. Damaged and interrupted copies, full withdrawal, the 47 and 48 matrix and five extra 48 stores passed. Compare [inherited costs](../../verification-evidence.md#review-history-and-permission-costs) with [fresh growth](../../verification-evidence.md#admission-and-restart-costs). Opaque evidence stays opaque. |
| B | [04 · Remove unused interfaces](04-removal.md) · Contract maintainer | Provider negotiation, runtime callers, API and dependency checks | `8733a81f` and `49cbfa05` checked at `e480e921`. Unsupported documents never reached HTTP, including after peer acceptance. Production callers and supported content passed. Both API inventories and the dependency review matched the intended removals. No new provider path. |
| B | [05 · Return across pages](05-return.md) · Daemon and client maintainer | F5, F6, control plane, CLI, web and connected returns | `36cae687`, `c0c1c29e` and `bef7d1e0` checked at `e480e921`. CLI and daemon rejected advice based on combined text. All 244 unit and 57 Chromium cases passed. One post opened the receipt’s exact task at 51, 52 and 152. Keep [unassisted use](../whiteboard/discussions/implementation/production-frontend.md) open. |
| C | [06 · Integrated acceptance](06-acceptance.md) · Orchestrator | Full gate, independent challenges and actual clients | `e480e921` passed [integrated verification](../../verification-evidence.md#review-continuity-on-linux) on one Linux host. The full gate, independent challenges, ten manual cases, client and peer returns, discovery, adoption and both growth modes passed. Keep the timing failures and limits with the evidence. Preserve this packet, remove it and verify closure. Stop here. |

Replace each handoff with its tested commit, checks, limits and exact next action.
Use the [office procedure](../README.md#assign-execute-and-review) for interruptions.
Keep raw output in private ignored directories. A passing handoff establishes
only the covered behavior.

### Coordination observed on December 27 (UTC)

* The clock in `target/sprint4/` starts at 06:37:47 with `b460e377`.
  Earlier B qualification, API comparison and release preparation took
  234, 131 and 207 seconds. All three overlapped for 118 seconds in a
  span of 235 seconds. The last earlier browser event was at 07:34:38.
  The resumed B clock started at 09:49:24. Keep that 2 h 14 min 46 s gap
  separate. We cannot attribute the whole interval to the interruption.
* On resumption the coordinator checked the 54 changed files and two new
  tests against the handoff and preserved backup. The owners tested
  overflow, stopped stores and browser behavior in parallel. Independent
  review challenged enrollment during uncertainty, entry after a reviewer
  reply, missing publications, different viewers and late selection.
  Coordinator builds for the web fixture and the archived writer each
  waited 76 seconds for Cargo. A later web build waited 66 seconds.
  The last assessment preview waited 107 seconds for the other journey.
  B finished at 10:16:52 after 27 min 28 s on the resumed clock.
* The final release and web checks overlapped for 32 seconds. The
  comparison waited 450 seconds for the canvas preview. Running the
  workspace suite with the canvas and both growth cases gave 346 seconds
  of shared execution. Peer recovery crossed its test deadline. Both
  growth fixtures reached 8,192 but missed their cancellation windows.
  The failed runs cannot establish the requested outcomes.
* The isolated peer test, full workspace repeat, list and name match
  occupied 10:29:30–10:36:05. A wrapper substituted a session number
  for a command after the match. Pinning resumed at 10:36:17. The peer
  browser disconnected cleanly, then the physical tests each needed a
  fresh store after timeout. The last managed case needed the preloaded
  verifier image variable. All ten manual names matched at 10:46:35.
  The critical path continued through discovery (229 seconds) and the
  fresh ordinary run (393 seconds), then the steered run (395 seconds).
  From the freeze to the last run at 11:03:32 elapsed time was
  46 min 40 s. Including resumed B gives 74 min 8 s through that run.
  There was no serial baseline for estimating speedup. See `clock`,
  `web-worker/events` and `web-resume/events` in the private evidence.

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
