# Roadmap

The authorized implementation of [continuous workflows](../decisions/0054-continuous-workflows.md)
ends with the [integrated Linux checks](../development/verification-evidence.md#integrated-linux-verification).
No successor sprint is assigned. The broader architecture review remains
deferred. [Status](status.md) records current behavior and remaining limits.

## Scope

Keep ordinary workflow operations on the shared daemon path and preserve independent host and
managed-resource protections. Do not deploy, migrate live stores, reset data, incur charges,
add inference or provider families, introduce remote workflow ownership or network infrastructure,
or expand into unrelated workflow primitives.

The [first-workflow handoff](../development/virtual-office/handoff.md) preserves the later
first-task path. Earlier abandoned assignments remain withdrawn. Their history is in the
[virtual office](../development/virtual-office/README.md#preserved-history).
