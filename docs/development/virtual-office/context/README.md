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

- Planning owner is implementing the project handoff rule. Next run
  the plan and checked admission tests.
- Host owner is updating tool guidance. Next check actual command
  responses and exhaustion on the mock endpoint.
- Fixture owner is adding the multi-turn regression. Next confirm that
  the previous behavior changes the shared prompt.
- Coordinator is capturing baseline APIs. Check stable task provenance
  against the original and changed requests before the integrated gate.
