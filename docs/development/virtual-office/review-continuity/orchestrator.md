# Orchestrate Sprint 4

> Execute Sprint 4 as the sole orchestrator. Delegate parallel implementation
> and independent review to agents in this checkout. Follow the [assignments](README.md)
> through [06](06-acceptance.md). Integrate, test and commit reviewed changes
> locally by responsibility. Report acceptance gaps and the observed cost of
> parallel work. Stop at office closure. Do not publish or start another sprint.

## Start or resume

Follow [AGENTS.md](../../../../AGENTS.md), the [working agreement](README.md#working-agreement)
and [implementation](../../practices/implementation.md), [documentation](../../practices/documentation.md)
and [cohesive review](../../practices/cohesive-review.md) practices. Inspect status,
branch, recent history, both diffs and untracked paths. Reconcile changes since
review base `3b2f0612` on `codex/revival-implementation`. Record the packet
commit and keep the original review base for the final change scan. Resume
from checked handoffs only after checking the actual files and evidence.

Check tool versions, disk headroom, private archived fixtures, browser and
local worker prerequisites early. Preserve physical 48 examples and baseline
API inventories before changing writers. The four review probes may still be in
`target/review-s3-YfX7ze/probes/`. Their assertions include known bad behavior.
The assignments contain enough information to rebuild the cases without them.

## Divide work by owner

Use up to three concurrent workers with fresh contexts. Only the coordinator
delegates, runs shared workspace Cargo jobs, stages and commits. Give each
worker the base, assignment, primary sources, precise writable paths, shared
contract, counterexamples and requested handback. Workers return their diff
scope, removed paths, test names, expected failures, prerequisites and risks.
Keep one writer per file through fixes, including parent modules, tests and
generated output. Hand a path over explicitly after its writer stops.

| Phase | Parallel responsibilities | Coordinator |
| --- | --- | --- |
| A | 01 owns operation comparison, response and entry. 02 owns assessment policy, observations and grants. 03 owns redb and conversion. | Own the shared runtime record, persistence port, schema decision, cross-owner tests and growth harness unless explicitly delegated. |
| B | 04 removes unused surfaces. Split 05 between daemon with CLI and Svelte with browser tests. | Own shared protocol changes and generated output. Integrate and challenge A during independent builds. |
| C | Split the integrated Rust fixture, client journey and independent review where useful. | Own the final candidate, gates, evidence, reconciliation and closure. |

In A assign distinct test modules for operation cases and grant cases.
Coordinate `policy.rs` through 02 even when 01 removes redirect bookkeeping.
Before dependent edits, agree on the operation lifetimes, requirement identity,
observation changes, capacity, persisted bounds and treatment of old bytes.
Compile the smallest shared change with its real consumers first. Workers can
reproduce failures and prepare cases meanwhile. If the interface cannot change
independently, give one writer both sides and integrate them in one checkpoint.
Avoid intermediate compatibility shims.

## Challenge assumptions early

The [Sprint 3 handoff](../../verification-evidence.md#workflow-repair-on-linux)
covered a redirect while a measurement was running. Moving settlement just
ahead of that redirect exposed F1. At kickoff give a reviewer the product
rules and existing public operations.
Have them predict outcomes for unseen event orders before reading the proposed
fix. Reuse an available worker or start with a short independent review while
others capture baseline fixtures. Then return the slot to implementation.
Have a different author challenge the combined A result before B ends. Vary
entry versus settlement, simultaneous renames, revision versus launch and
recovery at each boundary. In B cross the task page boundary with a real
receipt. Preserve a surprising counterexample as a maintained test. Record
review exposure and distinguish fresh evidence from a repeated reading.

## Schedule builds and evidence

1. Build the [daemon, CLI and process helper](../../workflow.md#full-local-gate)
   before isolated tests. Reproduce each failure on the old behavior. Wait for
   explicit writer handbacks, compile callers, then group compatible focused
   suites on stable inputs. Confirm filters actually ran the intended tests.
   Treat builds against edits in progress as diagnostics. Return failures to
   the responsible writer immediately.
2. Keep the Cargo queue free during long standalone probes. Copy and verify
   the complete matching binary set with its helpers into a private directory.
   Protect profile-relative dependencies until their tests exit. Give each run
   separate stores, ports and output. Run independent API review and inspection
   alongside conversions where resources permit. Serialize [browser builds and preview ports](../../../../apps/web/playwright.config.ts),
   managed fixtures and quiet timing comparisons as needed.
3. Pin measured inputs, configuration and binaries. Leave unrelated writers
   free to work on disjoint files while an isolated baseline runs. Use an
   isolated checkout if source is read during measurement. Run a small paging
   and focus case before the expensive browser suite. After a successful
   [peer browser return](../../../../apps/web/tests/browser/peer-return.spec.ts),
   signal the [fixture](../../../../apps/daemon/tests/two_daemon_peer/recovery.rs)
   promptly on disconnect. Keep failure inspection bounded and check cleanup.
4. Compile release tests before pinning final executables. Rehearse a positive
   and a negative journey. Freeze and verify the clean candidate for 06.
   Recheck byte identity before launch. Any change to measured inputs
   invalidates the affected evidence. Follow the final prompt for reruns.

## Integrate and report

Review combined behavior and the staged diff. Follow the [local checkpoint procedure](../../workflow.md#commit-working-changes-regularly).
Keep coupled contract changes with callers. Replace the relevant [handoff](README.md#assignments-and-handoffs)
as each worker returns, before a long verification run, after each suite and
whenever a failure changes the next action. Identify the tested commit or
uncommitted paths, result, evidence location, remaining work and exact next
check. Save a local office checkpoint at integration boundaries. Keep the
tested candidate fixed during qualification, isolating it from office edits
when necessary. Keep one current entry per assignment.

Record actual start and finish times, waiting for
files, Cargo and exclusive fixtures, repeated builds, invalidated runs, reasons
for failures and the longest dependency chain under ignored `target/sprint4/`.
Use the measurements to adjust the next phase. Report overlap separately from
elapsed time. Without a comparable serial run, make no speedup estimate.
