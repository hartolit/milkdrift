# Orchestrate Sprint 3

Use this launch prompt when the owner assigns execution.

> Execute Milkdrift Sprint 3 as the sole orchestrator. Follow
> `docs/development/virtual-office/workflow-repair/orchestrator.md`.
> Delegate independent implementation to parallel agents, integrate in the current
> checkout, verify and commit reviewed changes locally by responsibility. Continue through
> the [sprint](README.md) to [06](06-acceptance.md). Report unfinished acceptance and how
> the orchestration worked. Do not start another sprint or publish changes.

## Start or resume

Follow [AGENTS.md](../../../../AGENTS.md) in order, the [practice selector](../../practices/README.md),
[workflow](../../workflow.md) and [sprint rules](README.md#rules-for-every-assignment).
Confirm the [scope](../../../product/roadmap.md) against the owner's instruction. On launch,
move the prepared packet to current in the [office](../README.md), reflect the assignment in
the roadmap and link accepted work on the [board](../whiteboard/README.md).

1. Check `git status --short --branch`, `git log -5 --oneline`, both diffs and untracked
   paths. The review used `008bc523` on `codex/revival-implementation`. Reconcile later work.
   Preserve existing edits and distinguish the review and planning changes from implementation.
   Save the actual starting commit for the change scan. Resume from the latest checked
   handoffs with their original base. Verify the files and tests before trusting prior coverage.
2. Check toolchain, storage, private fixture space, browser dependencies and local worker
   prerequisites early. Preserve existing source fixtures before changing readers. Capture
   the pre-fix comparisons using the reviewed source and disposable stores. Report specific
   access gaps early and continue independent work. Never start, stop or reset a live service.
3. Identify the shared contracts that block other work. Publish their exact meaning, paths,
   versions, failure behavior and examples first. In A agree on direction membership,
   released task IDs, accounting and evidence identity before dependent edits. Workers can
   immediately reproduce failures, trace callers and write independent tests.

## Assign work

Use up to three concurrent workers with fresh contexts. Only the orchestrator delegates.
Give each worker the assignment link, base, current contract, exclusive paths, required
consumer and counterexample, checks and handback conditions. Keep the live ownership list
in messages. Start with this split and adjust it after inspecting the checkout.

| Phase | Worker one | Worker two | Worker three | Orchestrator |
| --- | --- | --- | --- | --- |
| A | 01 direction, runtime expiry, redb retention and tests | 02 method accounting, activation and consumers | 03 assessment inputs, identity, migration cases and tests | Shared persistence port, schema and conversion, integration, growth harness |
| B | Managed transfer removal end to end | Conversation removal end to end | Independent stopped-store, replay and dependency checks | Shared exports, versions, manifests, policy and adoption review |
| C | Server queue, search, bounds and tests | Web refresh, return interactions and browser tests | Rust comparison tools, CLI return and trace validation | Measurement design, matched runs and direct client use |
| D | Growth and restart evidence | Worker, peer and protected comparison evidence | Browser and CLI return evidence | Full gate, integrated journey, cross-checks and final decisions |

One writer per path, including tests and parent modules. The coordinator keeps shared files
such as `crates/persistence/src/task.rs`, `adapters/redb-store/src/task.rs`, lockfile,
generated output and shared docs unless explicitly handed off. In A give the assessment
subtree to 03, method storage including its integrity checks to 02, and expiry queue
changes to 01. Send shared-file requests as a symbol, proposed change, callers and failing
case. The coordinator makes the decision once and informs affected workers before use.

Keep the same worker on a responsibility through fixes. As one finishes, transfer a
disjoint consumer or regression from the longest remaining assignment, or ask for a
read-only challenge of the combined behavior. Confirm the old writer has stopped before
transferring a file. Avoid opening a worker merely to occupy a slot.

At the start of D, integrate the extended evidence fixtures first. Agree on the
investigation ID, trace format and pause points. Give the peer test, browser scenarios
and Rust harness separate writers. Run the [short combined check](06-acceptance.md#prepare-the-integrated-build)
before scheduling the expensive gate. Freeze the reviewed product and fixtures together.
While the coordinator runs the gate, workers can check trace completeness, reconcile
case discovery and review each other's refusal cases without editing the candidate.

## Keep builds useful

* Workers format owned files and send exact test targets, required features, prerequisites
  and expected case names as soon as the smallest useful test is ready. One orchestrator
  runs shared Cargo jobs serially. Group compatible requests. Run the reproducer first,
  then the union of affected suites on a stable integrated tree. Verify actual discovery.
  Give failures to the responsible writer immediately. Workers can review callers, tests
  and documentation during builds.
* A diagnostic run during edits is provisional. For a counted run, freeze relevant inputs,
  including untracked files, generated clients, configuration and fixtures. Agree on a
  handback from each writer. If inputs changed, rerun affected checks. Share an unchanged
  result across assignments with its revision and command. Never omit a required gate.
* [Sprint 2](../../verification-evidence.md#what-the-runs-caught) saw a pinned helper change
  during a rebuild. Build matching binaries together. Give standalone runs private,
  byte-verified copies and fresh roots. Protect [profile-relative helpers](../../../../apps/daemon/tests/support/process.rs)
  until their tests exit. Run independent checks concurrently only when their binaries,
  data, ports, reports and host resources cannot collide. Serialize the shared
  [browser build and two preview ports](../../../../apps/web/playwright.config.ts).
  Reserve quiet windows for timing and exclusive use of managed fixtures.
* Keep progress moving if coordination itself causes a wait. Resolve the common contract,
  combine heavily coupled work under one writer, or move an independent check forward.
  Do not trade shorter elapsed time for a smaller test matrix.

## Integrate and measure

Each worker returns changed paths, behavior removed, passing and failing cases, evidence
locations, uncertainties and any shared dependency. Review the combined diff and exercise
the product path. Only the coordinator stages explicit reviewed paths, checks the staged
diff and makes local checkpoints under [workflow](../../workflow.md#commit-working-changes-regularly).
Keep a contract and its callers together. Maintain the [office handoffs](../README.md#assign-execute-and-review).
An interruption must leave a specific next action and outstanding checks.

Record phase elapsed time, time waiting for shared files or builds, repeated builds and
their causes, invalidated results, integration failures and the longest dependency chain.
Use existing command times and strict `checks.json` under ignored `target/`. Report one
concrete adjustment at each phase boundary when the evidence warrants it. Compare work
saved through shared results with rework from overlap. Without a comparable serial run,
report observed waits and elapsed time only.
