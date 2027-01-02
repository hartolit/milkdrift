# Reducing repeated context

Start at `6ae49a6c`. The [previous trial](../../verification-evidence.md#nightwatch-with-a-delegated-check)
shows why the owner asked to continue. A local model should spend fewer
tokens repeating a handoff and have the opportunity to reuse unchanged
input across tool calls. No extra inference, new settings, implicit file
access, stale reads, or changes to authority, limits or request accounting.
Use [orchestration](../../practices/orchestration.md),
[implementation](../../practices/implementation.md) and
[documentation](../../practices/documentation.md).

## Assignments

1. The planning owner checks short handoffs between project workers
   in control and runtime. Exercise terminal and mixed outputs, rich
   requested results, input limits and preservation of the original goal.
   The host owner keeps process tool definitions stable across turns.
   Check reminders, multiple calls, exhaustion and unchanged observations.
2. The coordinator handles prompt provenance, budget fitting, documents
   and compilation. Verify the actual request each turn. The fixture
   owner checks prefix reuse on the mock endpoint with changing results.
   Exercise direct requests, pressure on the tool history and failures.
3. **Final acceptance prompt · coordinator.** Compare public surfaces,
   run the [full gate](../../workflow.md#full-local-gate) and repeat one
   Nightwatch goal with the same model, one 65,536 token slot, eight calls
   per worker and the installed check. Keep builds separate from inference.
   Check the resulting files independently. Distinguish total, cached and
   uncached input and report any limits on comparison. Clean up and stop.

## Current handoffs

Shared checkout, coordinator owns Cargo and commits. Evidence lives
under `target/context-igCJM2Jn`.

- Planning owner finished brief handoffs. Five plan tests, five authoring
  tests and 146 admission tests passed. A long report kept its digest.
- Host owner finished process guidance. Independent review caught the
  full string limit. Focused checks now include that and a full document.
- Fixture owner reproduced a changed system header on request two. With
  the dispatch header, all 45 mock endpoint tests passed.
- Coordinator compared default and all-feature public surfaces. Only the
  host exposes a new read. Independent review found no remaining blocker.
  At `138dc203`, all 33 static checks passed, then 1,716 of 1,726 listed
  cases passed with ten manual cases ignored. The installed checker
  rejected the starter and passed the earlier solution. The current
  project preview succeeded and the stale one was refused.
- The [unattended run](../../verification-evidence.md#nightwatch-with-stable-task-inputs)
  processed 44,553 fresh tokens. The final check rejected an extra
  executable twice. The original project failed independent verification
  and a separate source-only copy passed. The lab was removed. Keep the
  blocked result and the cleanup question on the whiteboard. No successor
  is assigned.
