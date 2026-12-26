# milkdrift-control-protocol

The [method routes](../../docs/reference/control-api.md#shared-methods)
distinguish a source, a preview, a waiting use and a committed copy.
Recover the copy by its use ID. The task read names the original versions
and indicates subsequent local edits.

Use `projects` and `task_execution` for [folder registration and preview](../../docs/reference/control-api.md#project-folders).
A restricted execution projection omits private folder facts and cannot be submitted
as an edit. Send the original selection, keeping the reviewed generation.

Use these transport contracts when implementing a client of the daemon's authenticated control
API. Rust DTOs describe task requests, receipts, compact discovery, selected task/result reads,
independent invocations, managed resources and peer administration. They do not schedule work or
validate a second copy of workflow semantics. [Control API](../../docs/reference/control-api.md)
explains the exact routes and recovery behavior.

A [peer reconciliation](../../docs/reference/control-api.md#peer-reconciliation)
is a single change. `TaskReadDto::peer_recovery` reports the status,
available action and whether terminal evidence lacks usable content.

A workflow with [ongoing assessment](../../docs/reference/control-api.md#ongoing-assessment)
returns a bounded decision history, current wait and remaining evidence gap.
Read the optional permission before offering delegation. An older response
without this field grants no authority.

A [direction preview](../../docs/reference/control-api.md#manual-steering)
is a read. Submit a single `TaskChangeDto::Guide` only after review.
The workflow page returns current criteria and permissions. When adding
or revising a task, specify the outcome for every dependency.

`decode_json` checks byte/depth/count bounds and duplicate keys before strict deserialization.
`encode_json` produces bounded canonical JSON. Exact protocol negotiation refuses mismatched
versions; clients and daemon upgrade together. Public error codes own status mapping, while
bounded response validation and authenticated cursors protect framing and continuation scope.

Use `WorkflowReadDto::capacity` for a workflow's waits and commitments.
The optional `TaskSessionDto::host_capacity` covers other workflows too.
Only a caller with detailed health access receives this separate sample.
[Capacity and waits](../../docs/reference/control-api.md#capacity-and-waits)
explains how to interpret the counts.

Use `can_inspect_workflows` to decide whether to offer discovery. A
storage manager can instead submit an `IncreaseStorageRequest` against
the observed daemon and storage generation. A `StorageIncreaseReceipt`
records the resulting totals at the time of approval. See
[request and recovery](../../docs/reference/control-api.md#increase-storage).

The [retention requests](src/tasks/retention.rs) require an explicit
period or a JSON null to disable collection. Clients must check
`can_manage_retention` before displaying a null setting as disabled.
Follow the [preview and approval rules](../../docs/reference/control-api.md#workflow-retention)
and keep the preview proof out of logs.

Session authoring metadata distinguishes manual follow-up from automatic proposals, process
calls and native file tools. Unsupported or missing flags leave the corresponding controls
unavailable. On a completed result, use `TaskResultDto::follow_up_output` to
connect the answer without copying a preview or provider evidence into the
next prompt. Current authority still applies when the task runs.

Ordinary task create requests contain client-local aliases. Acceptance returns daemon IDs in one
receipt. Generation/version-guarded edits affect only future work; replay binds exact canonical
requests before defaults or upload resolution. `WorkflowReceiptQuery` identifies the original
format and edit destination for comparison with a retained request. Its version fields apply
only to lookup. Summary DTOs keep captured input/result bodies out
of discovery pages. Result text and frozen input previews declare truncation explicitly.

The session and `DaemonMetadataDto` expose the daemon-owned name independently from its stable
identity. `RenameDaemonRequest` carries an exact actor-scoped request identity and observed name
generation; `RenameDaemonReceipt` records the accepted normalized name and generation. The protocol
preserves the submitted name unchanged so that exact replay can distinguish requests. Its Rust
persistence owner validates names and bounds receipts. `daemon_identity_mismatch` means that a
saved endpoint now serves a different daemon; clients must clear active state and require a
deliberate new connection instead of replacing their pin.

The task and metadata DTOs also own Rust-generated browser declarations. Regenerate with:

```sh
cargo run -p milkdrift-control-protocol --example export_web --features web-codegen
cargo test -p milkdrift-control-protocol --all-features
```

The generated file contains transport types/codecs, not a browser workflow engine. Golden fixtures
and reader tests detect wire drift. Historical graph/run/proposal/layout/controller/publication
commands have no compatibility endpoint. Independent artifact, capability and managed-resource
contracts remain explicit scoped operations.
