# Roadmap

The [workflow repair checks](../development/verification-evidence.md#workflow-repair-on-linux)
closed Sprint 3. [Status](status.md) records current behavior and remaining limits.

## Current sprint

[Sprint 4](../development/virtual-office/review-continuity/README.md) covers the six
findings from the review of Sprint 3. First keep assessment spending, evidence and
authority accurate through entry, revision, redirect and recovery. Simplify the
shared storage rules and supported adoption path. Then remove unused interfaces
and repair approval guidance and selection across pages in the CLI and Svelte
client. Verify the combined journey under [ADR 0054](../decisions/0054-continuous-workflows.md)
and [ADR 0055](../decisions/0055-stopped-store-adoption.md).
Authorization ends with integrated acceptance and office closure in
[assignment 06](../development/virtual-office/review-continuity/06-acceptance.md).

## Scope

Keep ordinary workflow operations on the shared daemon path and preserve independent host and
managed-resource protections. Do not deploy, migrate live stores, reset data, incur charges,
add inference or provider families, introduce remote workflow ownership or network infrastructure,
or expand into unrelated workflow primitives.

The [first-workflow handoff](../development/virtual-office/handoff.md) preserves the later
first-task path. Earlier abandoned assignments remain withdrawn. Their history is in the
[virtual office](../development/virtual-office/README.md#preserved-history).
