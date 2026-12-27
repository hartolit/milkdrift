# Sprint orchestration

Use this practice to plan, run, resume and improve a Milkdrift sprint. The
orchestrator is the coordinator responsible for the combined result. Plan around
what a caller must be able to do and what evidence would show a mistake. Divide
the work where people or agents can make progress independently.

Start with [AGENTS.md](../../../AGENTS.md) in order. Check the owner's request,
the [roadmap](../../product/roadmap.md) and the [virtual office](../virtual-office/README.md).
The [workflow](../workflow.md) governs scope, commits and verification. Use
one coordinator even when the same agent does all the work. Delegate only
when explicitly assigned. Planning alone grants no permission to implement.

## Give an agent a starting point

Link this practice from the sprint README. Keep the outcome, exclusions,
assignments, dependencies, checks and current handoffs in the office.
These prompts work with a sprint name or a link to its README.

* **Plan** — “Use `docs/development/practices/orchestration.md` to prepare
  the sprint for [outcome]. Identify work that can overlap, the decisions
  that must come first and how to verify the result. Stop after planning.”
* **Execute or resume** — “Use `docs/development/practices/orchestration.md`
  to run or resume [sprint] through its authorized stopping point. Delegate independent
  work and review in parallel. Preserve existing work, integrate and commit
  checked changes locally, and keep the office ready for another agent to resume.”

Include the delegation sentence in a planning request when parallel investigation
is wanted. Omit it for solo work. For a narrower assignment, name its stopping
point and retain the other owners' work.

## Plan the work and the checks together

1. **Start from the user journey.** Follow an ordinary case and a demanding
   variation through the actual owners and consumers. Inspect tests, manifests,
   supported history and earlier failures. For a planning sprint, use
   [cohesive review](cohesive-review.md) to test uncertain premises. Assign
   independent questions while a disputed choice is open. Ask what observation
   would change each recommendation. Compare the answers against the same case
   before committing dependent work to an implementation.
2. **Work back from acceptance.** Identify the result, refusal and recovery
   that each assignment must demonstrate. Name the final integration owner.
   Identify fixtures, tools, permissions and measurements that need preparation
   before a change. Save relevant baseline inputs while the old writer or
   client is still available.
3. **Expose the dependencies.** For each assignment give an owner, prerequisites,
   likely writable paths, shared decisions, focused checks and a stop condition.
   Group changes that need the same invariant or must land with their callers.
   Split where another owner can deliver a testable result without waiting
   for each edit. Include evidence work in the schedule.
4. **Choose the order.** Mark what can begin immediately, what releases
   blocked work, who owns shared files and which checks need exclusive resources.
   Trace the longest dependent sequence through final verification. Start its
   prerequisites early. Compare the likely time saved by another worker with
   the extra coordination, builds and integration it would require. Use phases
   for real integration boundaries. If deferring
   the full gate, name the final prompt and meet the
   [multi-phase policy](../workflow.md#explicit-multi-phase-sprint-schedule)
   before implementation begins.

For example, a store change can require one writer to change a persisted
contract and its consumers together. Meanwhile another worker can capture
old stores, and a reviewer can predict what happens if a reply arrives
before or after restart. Compile the shared change with its callers before
others build on it. Run the adoption check as soon as the new reader is ready.

Read the plan as a newcomer. Can the next agent identify the first useful
action, the work that must wait, the evidence needed to proceed and the point
where authorization ends? Put missing answers in the assignment.

## Start or resume

* Inspect the branch, recent commits, staged and unstaged diffs, untracked
  files and active workers or runs. Compare them with the latest office
  entries. Preserve unfinished work, including files returned after an
  interruption. Verify the source and ownership of changes before integrating.
* Record the original change base and the current checkpoint separately.
  Keep the original base for checks spanning the sprint. On reopening, retain
  the earlier qualification and identify which findings invalidate it.
  Check tool versions, available storage, fixture access and local prerequisites
  for long runs early. Surface missing access while independent work continues.
* Match claimed passes to the tested inputs, command, discovered cases and
  output. A started job without a confirmed outcome remains unverified.
  Check existing processes and fixture ownership before retrying work that
  might still be running. Use fresh output locations and preserve earlier
  failures. Resume at the first unmet dependency.

## Coordinate parallel work

Only the orchestrator delegates. The orchestrator integrates changes and owns shared workspace
Cargo jobs, staging and commits. Give each worker the assignment, base, current
contract, exclusive paths, required cases, available checks and handback point.
Include parent modules, tests, generated files, lockfiles and shared prose
when assigning ownership. Confirm a writer has stopped before transferring a
path. Send shared-file requests to the owner with the proposed change, its
callers and a failing case. Communicate the agreed contract to every consumer.

Use available workers where they shorten the critical path or test a consequential
assumption. Keep an owner through the fix and its review. When work stalls,
settle the shared decision, combine coupled edits under one writer or move an
independent check forward. A reviewer's first task can be to predict behavior
from the product rules before seeing the proposed fix. Later, challenge the
integrated result across owners. Vary timing, identity, scope and recovery
order. Record what was actually observed and who already knew the proposal.

Workers return changed paths, behavior removed, checks and their outcomes,
missing coverage, evidence locations and remaining risks. Ask for exact targets,
features, prerequisites and expected case names early. If the coordinator is
interrupted, leave the handback where the next coordinator can recover it.
Use a private per-assignment file under ignored `target/` for a pending return
when the shared office writer is unavailable. Reconcile it into the office
on resume.

## Keep handoffs current

The coordinator maintains **one current handoff per assignment** in the
[virtual office](../virtual-office/README.md#assign-execute-and-review).
Replace it when a worker returns, before a long run, after each suite and
whenever a failure, changed input or ownership transfer changes the next
action. Apply this cadence during planning too, as evidence settles a decision
or changes which work can proceed. Record an interruption as soon as known.
Keep raw logs, timings and private fixture details out of the office.

Include the owner, tested revision or uncommitted paths, verified outcome,
evidence location, remaining work or blocker and the exact next check.
Distinguish a worker's report from a result the coordinator has verified.
For example, a handoff during a client repair might read like this.

> **Client return · Web owner.** The worker returned changes to `App.svelte`
> and `App.test.ts` unstaged. The coordinator confirmed the focused tests in
> `target/review/app.log`. The real browser case is pending. Next, lose the
> follow-up reply on page two and compare the selected task with the receipt.

Save a durable office checkpoint at integration boundaries. When commits are
assigned, follow the [commit procedure](../workflow.md#commit-working-changes-regularly).
Keep updates possible during qualification. For example, test a clean fixed
revision in a separate checkout while the coordinator updates the office.
Record which checkout holds the candidate and where the evidence lives.

## Schedule verification and adjust the plan

| Observation | Coordinator action |
| --- | --- |
| Several owners need the same build | Collect handbacks, compile callers, group compatible suites on stable inputs and share the result. Check discovery. Treat runs during edits as diagnostic. |
| A long fixture only needs built executables | Build tests and helpers first. Pin the matching binaries together, preserve relative paths and use private copies so the build queue can advance. |
| Tests compete for a port, directory, device or timing window | Isolate resources or serialize those runs. Keep other work moving. Record overlap and retry under controlled conditions without relaxing assertions or deadlines. |
| An expensive journey keeps failing late | Rehearse a small success and refusal across the risky boundary. Confirm the fixture reaches it and releases its resources on failure as well as success. |
| A reviewer finds a counterexample | Return it to the owner, reproduce it, fix the cause and check the permitted alternative. Mark affected evidence stale and follow the workflow's rerun requirements. |

Record starts, finishes, measured waits, repeated builds, invalidated results
and their causes in private evidence. Reassess the longest remaining sequence
at each handoff. For example, [earlier timing evidence](../verification-evidence.md#verification-schedule)
shows how growth checks overlapped while the browser and physical investigations
determined elapsed time. Compare elapsed intervals and coverage. Avoid adding
overlapping durations or claiming speedup without a comparable serial run.

## Accept and close

Check the combined result against the assignments, [definition of done](../workflow.md#definition-of-done)
and [verification policy](../workflow.md#choose-verification-for-the-change).
Verify source and fixture identity, outstanding effects, cleanup, negative
controls and coverage limits. A focused pass cannot stand in for required
integrated evidence. Resolve gaps or record the specific blocker and next
action. Preserve the checked handoffs before [office closure](../virtual-office/README.md#close-and-remove-a-sprint).
Report what passed, what remains uncertain, where time went and which scheduling
change the evidence supports. Stop at the authorized boundary.
