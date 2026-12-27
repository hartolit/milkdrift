# Roadmap

The [workflow repair checks](../development/verification-evidence.md#workflow-repair-on-linux)
closed Sprint 3. [Status](status.md) records current behavior and remaining limits.

## Current sprint

None. Authorization ended with integrated verification in assignment 06.
Further work requires a new assignment within the boundaries of
[ADR 0054](../decisions/0054-continuous-workflows.md).

## Scope

Keep ordinary workflow operations on the shared daemon path and preserve independent host and
managed-resource protections. Do not deploy, migrate live stores, reset data, incur charges,
add inference or provider families, introduce remote workflow ownership or network infrastructure,
or expand into unrelated workflow primitives.

The [first-workflow handoff](../development/virtual-office/handoff.md) preserves the later
first-task path. Earlier abandoned assignments remain withdrawn. Their history is in the
[virtual office](../development/virtual-office/README.md#preserved-history).
