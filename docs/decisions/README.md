# Architecture decision records

An ADR explains a durable choice, its context, rejected alternatives, consequences and reason to
reconsider it. Local refactors and progress updates do not need an ADR. Current behavior belongs
in [status](../product/status.md), ownership in [architecture](../architecture.md), and assigned
future work in [roadmap](../product/roadmap.md).

Read a record as a decision at its adoption boundary. Its version numbers, command names and
imperative wording can be historical. The index below distinguishes retained principles and
independent host/resource boundaries from retired workflow owners. Mixed records contain both;
follow current source, readers and architecture before applying their details. These relevance
labels are not new test results or compatibility promises.

[0051](0051-daemon-task-workflows.md) records the task replacement and the standing of its
unimplemented designs after sprint abandonment. [0053](0053-artifact-contracts-without-local-value-workspaces.md)
owns the subsequent value-model removal and preserved data boundary.
The second record formerly numbered 0050 is now [0052](0052-live-capability-snapshots.md);
Git preserves its original identity.

| Record | Present relevance |
| --- | --- |
| [0001 — Rebirth as a durable workflow system](0001-rebirth-as-durable-workflow-system.md) | Mixed; see current owner |
| [0002 — Append-only run events and deterministic projections](0002-append-only-run-events-and-deterministic-projections.md) | Historical workflow owner |
| [0003 — Redb transactions and content-addressed artifact ownership](0003-redb-transactions-and-content-addressed-artifacts.md) | Retained principle or independent boundary |
| [0004 — Truthful side effects, retries, and uncertain outcomes](0004-side-effects-retries-and-uncertain-outcomes.md) | Retained principle or independent boundary |
| [0005 — Prospective immutable revision reconciliation](0005-prospective-revision-reconciliation.md) | Historical workflow owner |
| [0006 — Shared contract mechanics without shared domain meaning](0006-shared-contract-mechanics.md) | Retained principle or independent boundary |
| [0007 — Scoped authority and one human/AI command path](0007-scoped-authority-and-shared-command-path.md) | Retained principle or independent boundary |
| [0008 — Generation-safe live capability hosting](0008-generation-safe-capability-hosting.md) | Retained principle or independent boundary |
| [0009 — Direct argv and owned process groups](0009-direct-argv-and-owned-process-groups.md) | Retained principle or independent boundary |
| [0010 — Host-owned materialization and artifact publication](0010-host-owned-materialization.md) | Retained principle or independent boundary |
| [0011 — Exact causal context manifests](0011-causal-context-manifests.md) | Mixed; see current owner |
| [0012 — Provider-neutral model contracts with explicit endpoint mappings](0012-provider-neutral-model-endpoints.md) | Retained principle or independent boundary |
| [0013 — Proposals create immutable prospective revisions](0013-immutable-proposal-revisions.md) | Historical workflow owner |
| [0014 — Human and AI workflow control share one application path](0014-shared-human-ai-control-path.md) | Retained principle or independent boundary |
| [0015 — One daemon and one bounded runtime owner](0015-single-daemon-runtime-owner.md) | Retained principle or independent boundary |
| [0016 — External clients consume projected read models](0016-external-control-read-models.md) | Mixed; see current owner |
| [0017 — Layout is outside semantic revision identity](0017-layout-outside-semantic-identity.md) | Retained principle or independent boundary |
| [0018 — Peer execution uses durable idempotency and truthful uncertainty](0018-peer-idempotency-and-uncertainty.md) | Retained principle or independent boundary |
| [0019 — Runs freeze authority and record exact per-entry decisions](0019-frozen-execution-authority.md) | Mixed; see current owner |
| [0020 — One authorized command and read plane](0020-one-authorized-control-and-read-plane.md) | Mixed; see current owner |
| [0021 — Byte-pinned identity for trusted host processes](0021-byte-pinned-trusted-host-processes.md) | Retained principle or independent boundary |
| [0022 — Redb owns durable daemon application state](0022-redb-owned-daemon-application-state.md) | Mixed; see current owner |
| [0023 — Exact application replay with bounded hot receipts](0023-exact-application-replay-with-bounded-hot-receipts.md) | Mixed; see current owner |
| [0024 — Bounded hot peer history and permanent compact tombstones](0024-peer-execution-hot-retention-and-tombstones.md) | Retained principle or independent boundary |
| [0025 — Explicit capability authority selectors](0025-explicit-capability-authority-selectors.md) | Retained principle or independent boundary |
| [0026 — Controllers use one durable bounded lifecycle](0026-durable-bounded-controller-lifecycle.md) | Historical workflow owner |
| [0027 — Production continuous controllers require final-entry resource reservations](0027-controller-final-entry-reservations.md) | Historical workflow owner |
| [0028 — TOML daemon configuration compiles into narrow plans](0028-toml-compiled-daemon-configuration.md) | Retained principle or independent boundary |
| [0029 — One daemon clock with durable rollback evidence](0029-durable-daemon-clock-boundary.md) | Retained principle or independent boundary |
| [0030 — Bounded headless operator contract](0030-bounded-headless-operator-contract.md) | Mixed; see current owner |
| [0031 — Enforce context decisions before future execution](0031-context-enforcement-and-retained-evidence.md) | Mixed; see current owner |
| [0032 — Accept stage results through ordinary workflow composition](0032-purpose-specific-result-acceptance.md) | Historical workflow owner |
| [0033 — Explicit controller qualification and account inspection](0033-explicit-controller-qualification.md) | Historical workflow owner |
| [0034 — Offline generation inspection and preservation](0034-offline-generation-inspection-and-preservation.md) | Mixed; see current owner |
| [0035 — Authorized recovery controls before execution readiness](0035-authorized-recovery-controls.md) | Mixed; see current owner |
| [0036 — Freeze explicit model continuation in context artifacts](0036-explicit-model-continuation.md) | Mixed; see current owner |
| [0037 — Constrain tasks to exact execution hosts](0037-constrained-peer-placement.md) | Mixed; see current owner |
| [0038 — Independent hosts share execution without sharing workflow history](0038-independent-host-execution.md) | Mixed; see current owner |
| [0039 — Managed resources retain lifetime protection and transferable editing ownership](0039-managed-resource-ownership.md) | Mixed; see current owner |
| [0040 — Adapt the method within a protected agreement](0040-protected-adaptive-methods.md) | Mixed; see current owner |
| [0041 — Published methods bind a starting revision and recoverable service invocation](0041-published-method-invocation.md) | Historical workflow owner |
| [0042 — Compare reusable methods against independently declared evidence](0042-selected-evidence-and-method-evaluation.md) | Historical workflow owner |
| [0043 — Completed history releases active host capacity](0043-active-capacity-and-retained-history.md) | Mixed; see current owner |
| [0044 — Public workflow authoring over existing mutations](0044-public-workflow-authoring.md) | Historical workflow owner |
| [0045 — Supplied run inputs and exact client recovery](0045-supplied-run-inputs-and-recovery.md) | Mixed; see current owner |
| [0046 — Workflow result and repair views](0046-workflow-result-and-repair-views.md) | Mixed; see current owner |
| [0047 — Reuse and public request preparation](0047-reuse-and-public-request-preparation.md) | Mixed; see current owner |
| [0048 — Serving-owned client preparation](0048-serving-owned-client-preparation.md) | Mixed; see current owner |
| [0049 — Discover revisions within the authorized workflow collection](0049-authorized-workflow-discovery.md) | Historical workflow owner |
| [0050 — Framed editor edge identities and retained connections](0050-editor-edge-identities.md) | Historical workflow owner |
| [0051 — Daemon-owned tasks and locally expanded methods](0051-daemon-task-workflows.md) | Mixed; see current owner |
| [0052 — Complete authorized capability snapshots](0052-live-capability-snapshots.md) | Mixed; see current owner |
| [0053 — Artifact contracts without a local workspace-value model](0053-artifact-contracts-without-local-value-workspaces.md) | Cleanup decision |
| [0054 — Continuous work within one daemon-owned workflow](0054-continuous-workflows.md) | Accepted direction and transition |
| [0055 — Adopt supported work on a stopped copy](0055-stopped-store-adoption.md) | Supported data and recovery boundary |
