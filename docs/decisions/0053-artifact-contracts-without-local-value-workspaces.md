# 0053 — Artifact contracts without a local workspace-value model

**Standing:** selected for the user's November 17 cleanup assignment. This removes unused APIs and
unsupported invocation inputs while retaining supported artifact, authority and peer evidence.

## Context and decision

The daemon task owner freezes explicit inputs and executes bounded inline values or immutable
artifact references. `WorkspaceScope`, `ScopeLineage`, `WorkspaceValue`, `WorkspaceValueEntry` and
their inherited/imported/successor transitions had no production consumers. Keeping their public
constructors and tests suggested a second local context model that current storage did not provide.

Remove those types, structured branch/iteration/subworkflow identities and value-admission methods.
Invocation readers accept only inline and artifact inputs. The formerly constructible
`workspace_value` input was refused by materialization and direct/remote adapters; it now refuses
at the closed reader before it can reach execution. Remove the unreachable adapter branches and
publication conversion rather than retain a public type solely for downstream rejection.

`ScopeId` remains an opaque authority-grant selector. `ScopeReference`, `ValueKey`, `ValueVersion`
and `WorkspaceValueReference` remain durable coordinates in authenticated foreign provenance.
Peer import wraps those assertions in `PeerClaim`; it does not establish a local value or grant
access to one. Local artifact publication continues to refuse graph-only causes. Managed candidate
evaluation, artifact references, sensitivity, accounting and lifetime protections retain their
production owners.

Artifact budgets now take only count, per-artifact bytes and total artifact bytes. Their existing
serialized fields, including recorded value allowances and counters, remain exact on read/write.
New budgets initialize retired allowances to zero. Storage still checks every retained accounting
dimension when validating replay. This preserves supported store records without a value runtime,
schema cutover or migration. Existing authority-grant bytes and digests are unchanged.

## Alternatives and consequences

Deleting every workspace-named type would also delete valid foreign evidence and change grants.
Keeping the entire value model to preserve that evidence would retain unused semantics. The chosen
boundary keeps descriptive records and deletes the unowned execution model. Renaming the crate or
its stored accounting fields would add churn without reducing the number of active owners.

Current successful invocation forms and canonical bytes are unchanged. Unsupported workspace inputs
receive an earlier reader refusal; no executable compatibility path or automatic request rewrite is
introduced. Retained peer causes and accounting envelopes have round-trip and storage/replay tests.
API inventories and actual daemon/client scenarios must accompany the ordinary full gate.

Reopen this boundary only for a demonstrated local context use that needs a durable owner, or a
separately authorized format change that can preserve supported data and exact replay. Historical
graph behavior alone does not justify restoring a second model.
