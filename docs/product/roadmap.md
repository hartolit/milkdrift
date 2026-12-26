# Roadmap

The [integrated Linux checks](../development/verification-evidence.md#integrated-linux-verification)
closed Sprint 2. [Status](status.md) records current behavior and the limits found in review.

## Current sprint

[Sprint 3](../development/virtual-office/workflow-repair/README.md) covers the architecture
review findings. Restore continuation, collection, withdrawal and assessment first. Then
remove obsolete operations, constrain compatibility, address search and return delays and
verify the combined journey under [ADR 0054](../decisions/0054-continuous-workflows.md).
Authorization ends with integrated verification in assignment 06.

## Scope

Keep ordinary workflow operations on the shared daemon path and preserve independent host and
managed-resource protections. Do not deploy, migrate live stores, reset data, incur charges,
add inference or provider families, introduce remote workflow ownership or network infrastructure,
or expand into unrelated workflow primitives.

The [first-workflow handoff](../development/virtual-office/handoff.md) preserves the later
first-task path. Earlier abandoned assignments remain withdrawn. Their history is in the
[virtual office](../development/virtual-office/README.md#preserved-history).
