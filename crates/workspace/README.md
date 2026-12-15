# milkdrift-workspace

This package gives execution hosts and storage one description of immutable artifacts: identity,
digest, exact size, media type, sensitivity, retention and causal evidence. A task passes captured
bytes or an artifact reference to its executor. The package owns no directory, local value store,
branch scheduler or input lookup.

Use [ArtifactReference](src/artifact.rs) to describe content and verify supplied bytes.
[ArtifactMetadata](src/artifact.rs) records how that content arose. The
[persistence artifact port](../persistence/src/artifact.rs) publishes and reads it; constructing
metadata does not establish permission or prove that its producer exists. Local publication checks
the actual entered invocation and referenced artifacts.

[ArtifactOwner](src/artifact.rs) distinguishes workflow artifacts, client uploads and independent
host invocations. Direct work does not require a synthetic workflow. Authenticated peer imports
wrap foreign causes in a peer assertion so remote claims never become locally established facts.
The retained scope/key/version reference types describe those foreign causes; they cannot be
submitted as executable inputs. Opaque scope IDs also remain part of supported authority grants.

[WorkspaceBudget](src/budget.rs) takes artifact count, per-artifact bytes and total bytes.
Its admission methods propose new usage without mutating the old value. Persistence de-duplicates
an owner's repeated exact references and commits usage with the artifact transaction. Bounds are
inclusive, zero permits no use, and overflow refuses admission.

The existing accounting envelope retains earlier value allowance and usage fields for exact
supported-store reads and replay. New budgets initialize those allowances to zero. No public
operation creates, inherits, advances or admits workspace values. The
[contract tests](tests/contracts.rs) cover artifact integrity, provenance bounds, accounting overflow
and exact envelope round trips; peer and storage tests cover imported versus local evidence.

Managed working folders and candidate verification remain independent resource contracts.
[Capability-host](../capability-host/README.md) and the
[managed adapter](../../adapters/managed-linux/README.md) enforce their lifetime and protection rules.
See [ADR 0053](../../docs/decisions/0053-artifact-contracts-without-local-value-workspaces.md) for the
removal boundary and [verification policy](../../docs/development/workflow.md#choose-verification-for-the-change)
for checks when changing this package.
