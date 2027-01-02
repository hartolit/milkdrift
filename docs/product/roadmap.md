# Roadmap

The [Linux review and recovery checks](../development/verification-evidence.md#review-authority-and-recovery-on-linux)
record the eight corrections and repeated Sprint 4 qualification.
[Status](status.md) records current behavior and remaining limits.

## Current sprint

The owner asked to continue after the [blocked build](../development/verification-evidence.md#nightwatch-with-stable-task-inputs).
Give project workers a way to build in a temporary copy and help the
verifier act on the checker's evidence. Run the [bounded review](../development/virtual-office/builds/README.md)
and one unattended Nightwatch workflow, then stop.

## Open reliability target

The [five direct Nightwatch trials](../development/verification-evidence.md#nightwatch-with-a-reserved-check)
produced one independent pass against a target of four. Keep that result
separate from the two delegated trials with a required final check.
The [first passed](../development/verification-evidence.md#nightwatch-with-a-delegated-check).
The [second blocked](../development/verification-evidence.md#nightwatch-with-stable-task-inputs)
on a leftover executable. The [open question](../development/virtual-office/whiteboard/discussions/product-model/authoring-and-control.md)
is how to keep temporary builds out of the submitted project.

## Scope

Keep ordinary workflow operations on the shared daemon path and preserve independent host and
managed-resource protections. Do not deploy, migrate live stores, reset data, incur charges,
add inference or provider families, introduce remote workflow ownership or network infrastructure,
or expand into unrelated workflow primitives.

The [first-workflow handoff](../development/virtual-office/handoff.md) preserves the later
first-task path. Earlier abandoned assignments remain withdrawn. Their history is in the
[virtual office](../development/virtual-office/README.md#preserved-history).
