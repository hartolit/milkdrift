# 08 · Reuse the comparison with the latest authorized instructions

**Proposed owner** · Blueprint and task control maintainer after [07](07-project.md).

Use the [packet rules](README.md#rules-for-each-prompt), [implementation](../../practices/implementation.md),
[documentation](../../practices/documentation.md) and [cohesive review](../../practices/cohesive-review.md).

Start from `crates/blueprint/src/task.rs`, `crates/control/src/tasks/`,
`crates/runtime/src/tasks/{admission,inputs,scheduling}.rs`, workflow and project persistence,
redb reference accounting, daemon commands and reads, protocol, CLI and canvas. Use the
[method semantics](../../../product/vision.md#methods-capture-reusable-preferences).
Saved unfinished canvases from `6c34677b` are outside the assignment.

Implement owner-editable templates within one daemon. Let a person save, inspect, revise and
queue **Compare delivery** with a nested calibration procedure, a clock-error instruction,
two measurement tasks and a review consuming named results. Allow later-bound child inputs.
Keep use and library editing permissions separate. Consumers see origin and can revise
unstarted local tasks without editing shared content. Show current preview, possible change
before activation, blocked parameters and local differences.

Queue by stable ID with bindings, expected interface, activation prerequisites, purpose and
effect envelope. Protect saved and queued references from deletion. Resolve current nested
content in one snapshot at activation. Validate cycles on save and use. Enforce depth 8,
256 visited references, 1 MiB combined and 32 resulting tasks per activation incrementally,
plus live, byte and grant bounds. Recheck direction, project choices, authority, input contracts
and protected checks. Reject partial expansion or widened access. Expose parameter repair,
replacement and withdrawal. Commit origin snapshots, generations, local alias mapping, export
rewrites, charges, child tasks and receipt atomically under one use identity. Replay looks up that
identity before reading today's template. Reuse normal admission and scheduling. No independent
child budget, group scheduler, instruction-as-verifier, remote library or ongoing live link.

Existing tasks retain absent origin. Remove any client-side task-copy shortcut introduced during
the change. Keep snapshot pins through required history and release when safe. Run blueprint,
control, durable_runtime, redb-store, client and browser tests. Edit a nested method before
activation, again after expansion and during concurrent activation. Crash before and after commit.
Prove the accepted expansion appears once and a later use sees newer content. Check nested
cycles, many empty references, oversized exports, revoked use, failed child, missing future
input, local correction, started edit, delete protection and hidden grant escalation. Stop
unless a fresh client can recover the copy and pass its real named evidence downstream.
