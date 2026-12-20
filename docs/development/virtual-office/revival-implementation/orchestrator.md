# Run Sprint 2 with parallel agents

Use this in a fresh chat from the repository root. The owner can start with this instruction.

> Act as orchestrator. Follow `docs/development/virtual-office/revival-implementation/orchestrator.md`.
> Delegate the first unfinished part of 02 to parallel agents on the current branch, integrate
> their work and verify it. Continue the authorized sprint in dependency order. Report how
> well the collaboration worked.

## Resume in place

1. Follow [AGENTS.md](../../../../AGENTS.md) in its reading order. Use the
   [practice guide](../../practices/README.md), [workflow](../../workflow.md) and
   [sprint rules](README.md#rules-for-each-prompt). Read [02](02-storage.md) and its
   [current handoff](02-handoff.md) before assigning work. The accepted architecture and
   [authorization](../../../product/roadmap.md) stand. Proceed directly to implementation.
2. Run `git status --short --branch`, `git log -5 --oneline` and inspect staged and unstaged
   changes. Expect `codex/revival-implementation`. Reconcile any newer work with the handoff.
   Preserve existing edits. Keep everyone on the same branch and in the same working tree.
3. Trace the next change through its producers, consumers, tests and manifests. Keep one
   orchestrator and use the available worker slots for independent responsibilities. Begin
   with two or three workers. Keep tightly coupled edits together when splitting them would
   leave agents waiting on each other.

## First experiment in 02

Try preserving supplied input history from cutover. In `crates/runtime/src/tasks/admission.rs`,
`TaskChange::BindInput` currently replaces the value by name. Trace creation and the write to
`WorkflowCommit` as well. Confirm this gap still exists. If it has closed, take the next unmet
02 requirement from the handoff and partition it the same way.

The orchestrator owns the contract in `crates/persistence/src/task.rs`. Agree on the meaning
of an accepted binding, its order within a generation, bounds, failure behavior and the
upgrade path before workers depend on it. Publish the exact Rust types and invariants to all
affected workers. Assign concrete files once inspected, using this initial split.

| Owner | Exclusive edits | Result to demonstrate |
| --- | --- | --- |
| Runtime | Relevant files under `crates/runtime/src/tasks`, `tasks.rs` and runtime tests | Preserve accepted changes in order, including repeated binds to one name. Keep started tasks frozen. |
| Storage | Task rows, conversion, schema and tests in `adapters/redb-store` | Commit history, current state, accounting and receipt atomically. Reopen safely. Preserve only evidence available at cutover. |
| Control tests | `crates/control/tests/task_authority.rs` and agreed test helpers | Exercise an authorized change, stale or denied changes, exact replay and restart through the existing control path. |
| Orchestrator | Persistence port and its tests, shared versions, manifests, lockfile, generated files, other consumers and docs | Keep each fact under one owner. Check upgrades, storage limits and all callers together. |

Use disposable stores. Prove a queued consumer can use the replacement while an earlier
start retains its captured input. A refused batch leaves no new history. Replaying a receipt
adds no version or charge. Reopening after interruption must expose a consistent decision.
Keep unavailable earlier values absent. Do not migrate a live store.

## Coordinate in messages

- Give each worker a fresh context when available. Require the repository reading order.
  Send the objective, relevant links, base revision, allowed paths, shared contract,
  test target and acceptance cases. Let the worker choose its approach and investigate across the tree.
  Only the orchestrator delegates. Keep the current path assignments in the chat.
- A shared checkout exposes every unfinished edit. Give each path one writer. To change
  another owner's contract, send the orchestrator the file and symbol, required behavior,
  affected callers and smallest proposed change. Pause only the dependent edit. The
  orchestrator decides, relays the decision to all affected workers and gets acknowledgement
  before they rely on it. Hand over a path only after the previous writer stops.
- Workers report changed paths and behavior, exact commands, test counts, failures,
  assumptions and remaining dependencies. Link raw output under ignored `target/` and quote
  only the useful failure. Never include credentials. No separate worker diaries.
- The orchestrator resolves ordinary engineering choices and exercises the UI directly under
  [client verification](../../workflow.md#verify-the-client-experience). Involve the owner only
  for a consequential product decision, demonstrated architectural contradiction, risk to
  existing data or genuine blocker. Keep independent work moving.

A useful message from storage might be “Two bindings of the same name can occur in one
batch. A key of generation and name would lose the first. Can the persistence owner carry
the change position through `WorkflowCommit`?” Resolve that once, then tell runtime how to
supply it, storage how to consume it and the test owner which observation must hold.

## Verify and commit

1. Workers format only owned files and run only assigned package checks once shared types
   are ready. Examples for the split above are
   `cargo test -p milkdrift-runtime --all-features --test durable_runtime`,
   `cargo test -p milkdrift-redb-store --all-features --test task_workflows` and
   `cargo test -p milkdrift-control --all-features --test task_authority`.
   Confirm test discovery. Cargo still builds dependencies. Coordinate access to a shared
   target directory to avoid blocking on build locks or linking a running Windows binary.
   Keep editing in parallel while one job builds.
2. Workers stop writing and report back. The orchestrator reviews the combined diff against
   the agreed behavior and checks every affected caller. Reassign failures to one owner at
   a time per file. After repairs rerun affected checks on the combined tree.
3. Only the orchestrator runs workspace jobs. After all workers finish, run `cargo fmt --all --check`,
   `cargo check --workspace --all-targets --all-features`, the affected integrated
   [focused suites](../../workflow.md#focused-suites) with prerequisite builds, API review,
   documentation contracts and `git diff --check`. Check the actual results before accepting
   a change. Stage reviewed paths explicitly. Only the orchestrator commits. Keep coherent
   changes in regular local commits. Avoid global staging, resets, stashes and cleanup.
4. Update the [current handoff](02-handoff.md) in place with the tested revision, evidence,
   limitations and next dependency. Finish all [02 exit checks](02-storage.md) before 03.
   Keep the [full gate and integrated journey in 10](10-acceptance.md) on the final revision.

For the first experiment, report elapsed time from delegation to verified commit, time spent
waiting on shared builds or contracts, overlapping edits and failures caught only at integration.
Use that evidence to adjust the next split. Claim a speedup only with a comparable serial run.
