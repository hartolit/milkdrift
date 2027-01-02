# Roadmap

The [Linux review and recovery checks](../development/verification-evidence.md#review-authority-and-recovery-on-linux)
record the eight corrections and repeated Sprint 4 qualification.
[Status](status.md) records current behavior and remaining limits.

## Current sprint

None. The [project tool assistant checks](../development/verification-evidence.md#project-tool-assistant-on-linux)
are complete.

## Open reliability target

The [five direct Nightwatch trials](../development/verification-evidence.md#nightwatch-with-a-reserved-check)
produced one independent pass against a target of four. Keep that result
separate from the three delegated trials with a required final check.
The [first passed](../development/verification-evidence.md#nightwatch-with-a-delegated-check).
The [second blocked](../development/verification-evidence.md#nightwatch-with-stable-task-inputs)
on a leftover executable. The [third](../development/verification-evidence.md#nightwatch-after-temporary-builds)
left a project that passed independently but exceeded the input budget
before verification. Controlled requests now cover the same shortfall.
It remains open whether real models will choose the build action and
finish reliably.

The [controlled comparison](../development/verification-evidence.md#one-goal-with-the-assistant-off-and-on)
moved file requests to the selected assistant. It remains open whether
a smaller model on another computer improves completion time or reduces
total resource use. Compare [the same work with and without the assistant](../development/virtual-office/whiteboard/discussions/product-model/authoring-and-control.md)
and record whether the planner actually used it.

## Scope

Keep ordinary workflow operations on the shared daemon path and preserve independent host and
managed-resource protections. Do not deploy, migrate live stores, reset data, incur charges,
add inference or provider families, introduce remote workflow ownership or network infrastructure,
or expand into unrelated workflow primitives.

The [first-workflow handoff](../development/virtual-office/handoff.md) preserves the later
first-task path. Earlier abandoned assignments remain withdrawn. Their history is in the
[virtual office](../development/virtual-office/README.md#preserved-history).
