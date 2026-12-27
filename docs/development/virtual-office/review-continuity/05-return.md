# 05 · Return to the accepted answer and the right decision

**Owner** · Daemon and client maintainer, phase B. Follow the [working agreement](README.md#working-agreement),
[implementation](../../practices/implementation.md), [documentation](../../practices/documentation.md)
and [client experience check](../../workflow.md#verify-the-client-experience).
Coordinate the two client writers through the orchestrator. See the
[frontend question](../whiteboard/discussions/implementation/production-frontend.md).

## F5 · Explain what the viewer can do

At the review base an open check with no active starts can cause the
[global hint](../../../../apps/daemon/src/host/tasks/direction.rs) to recommend
attestation. Compare it with the [command](../../../../crates/runtime/src/tasks/direction/review.rs),
[evidence test](../../../../crates/runtime/src/tasks/direction/checks.rs),
[CLI](../../../../apps/cli/src/command/workflow/direction/display.rs) and
[browser](../../../../apps/web/src/components/WorkflowReview.svelte).

Exercise missing, queued, frozen, failed, uncertain and off-page verifiers,
a completed negative verdict, a positive verdict on mismatched sources, a
valid pair, an already approved check and reopening. Include a mixture of
ready and blocked checks. Compare the owner, an authorized delegate, an
actor lacking approval rights and a revoked grant. Check the actual command
as well as the advice.

Use neutral guidance to inspect open checks when the bounded view cannot
establish eligibility. Suggest approval only for the right actor with current
qualified evidence. Explain how to inspect a result or recover from a refusal.
Keep preview and commit authoritative. Never infer approval from completion,
duplicate the verdict rules in clients or read private evidence to enrich a hint.

## F6 · Follow the receipt across a page boundary

First test the suspected failure with a real daemon and Chromium. At the
[page limit](../../../../apps/daemon/src/host/tasks/reads.rs) and beyond it,
submit a follow-up from the currently loaded page. Prove from the receipt
and actual refreshed page whether the new ID is outside that page. Arrange
both orderings deliberately. Test a noninitial cursor. Observe which task is
selected, whether its answer opens and where keyboard focus lands. A passing
small-page case says little about this one.

Trace [receipt mapping and refresh](../../../../apps/web/src/App.svelte),
[detail loading](../../../../apps/web/src/components/CanvasWorkspace.svelte)
and [draft state](../../../../apps/web/src/lib/canvas.ts). Bring the accepted
task into view through an authorized point read or explicit bounded navigation.
Keep the simpler path if the counterexample is disproved through the supported
operation. Retain the regression and explain the guarantee in either case.

Exercise lost reply and exact lookup, a later selection while waiting, slow
and reordered responses, changed generation, eviction, expiry, lost access,
switching workflows or daemons and navigating away. A stale response must
never overwrite a later choice or expose a cached answer outside its scope.
Preserve the unsent draft, query, viewport, keyboard and non-drag access.
Show an actionable outcome for genuinely unavailable detail.

Distinguish workflow discovery from task pagination. In discovery, cross
several empty [search continuations](../../../../apps/daemon/src/host/tasks/reads/search.rs)
before a match. Exercise the wrong result and return. If repeated empty-page
choices obstruct the return, give the caller a bounded cancellable way to
continue with the existing checked cursor. Test cancel, grant or generation
change, end and restart. Keep the daemon's turn limits and search authority.

## Verify and stop

Start with a short real paging and focus test. Then run daemon queue tests and
`control_plane`, CLI `automation`, client and protocol checks, [web checks](../../../../apps/web/README.md#maintain-and-verify),
[connected returns](../../../../apps/web/tests/browser/return-visits.ts),
assessment and comparison. Exchange CLI and browser roles after losing a
reply. Check one submission, exact selected ID, readable result, recovery,
focus and the consequence of approval from a fresh session. Record actions
and confusion before and after. Separate automated, agent and volunteer
observations. Exit with consistent advice and demonstrated cross-page return
without increasing deadlines or loading the entire workflow.
