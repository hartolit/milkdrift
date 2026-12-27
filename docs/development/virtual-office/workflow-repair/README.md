# Sprint 3 · Keep a workflow usable as it grows

**Phase D verified.** The [roadmap](../../../product/roadmap.md) owns scope. The
[orchestrator](orchestrator.md) owns integration and acceptance. The scan starts at
`008bc523`. The review and preparation checkpoint is `d6d1bd12`.

## Adoption and handoffs

Use one physical and internal format 48. Only the stopped-copy reader admits physical
19 and 20 with internal 22 or matching 25 through 47. Preserve manual document 7 and
document 8, including exact decisions, approvals, receipts and claims. Refuse unknown
formats unchanged. Follow [04](04-removal.md#support-boundary) for the adoption decision.

| Work | Last checked state and next check |
| --- | --- |
| 01 | `9d6738e1` removed the growing permission list. Both active runs reached 8,192 after two renewals. Automatic release, restart and overlapping holds passed. The real live fixture exhausted bytes before the separate 4,096-slot index check. Repeat on the integrated build in 06. |
| 02 | `9d6738e1` removed competition for withdrawal space. Converted old copies at 4,095 and 4,096 receipts and at the byte ceiling. Verified replay, conflict, activation races and CLI and browser recovery. Recheck old copies after 04 and in 06. |
| 03 | `9d6738e1` replaced state-only outcome identity. All 57 model admission cases and both browser returns passed. Earlier opaque evidence requires manual review. Keep this refusal through 04 and the interrupted run in 06. |
| 04 | `82ec03f9` removed managed transfers and graph conversations. Old grants, entered writers, peer proof, scoped receipt checks, direct refusal, follow-up, tool calls and all supported layouts passed. Peer artifacts arrive after acceptance and must pass preparation. Repeat on the integrated candidate in 06. |
| 05 | `c71455d0` removed the long single-turn search, misleading approval hints and lost selection. The worst competing stop wait fell from 6,309 to 416 ms. All 52 browser cases passed after the paging repair. See [measurements](../../verification-evidence.md#workflow-delivery-under-load). Recheck the tradeoff in 06. |
| 06 | `0a8ac1d8` passed the [integrated checks](../../verification-evidence.md#workflow-repair-on-linux). All 1,513 automatic and ten manual cases passed. The paired investigation required fresh approval after reopening. The unpaired case stayed blocked. No volunteer or second physical device was available. Preserve this handoff, then close the office. |

Phase A took about 37 minutes from launch. The shared run passed 979 cases,
including all 30 repository contracts. The manual Podman case belongs to 06.
The first union exposed four old fixture assumptions and a source size violation.
Two builds caught edits in progress. The two-minute archived conversion occupied
the shared build queue even though only its private executable was needed.
In B, wait for the writers' handoffs before the union and isolate long probes
from the build queue. Keep raw results in `target/sprint3/logs/` and private
API comparisons in `target/public-api/s3-a/`.

Phase B took about 19 minutes. All 1,324 discovered cases were accounted
for. The 1,315 automatic cases passed and nine manual cases remain for 06.
All 42 API comparisons and the dependency checks completed. A review
across owners caught a second direct admission path before the shared tests.
The isolated archive probe ran for 133 seconds alongside the API and
static checks. A lint on a required stored null cost one static rerun.
The longest shared test run took about four minutes after the queue wait.
Keep timing runs exclusive in C. Separate the measurement and repair
checkpoints so a change in instrumentation cannot explain the result.

Phase C took 48 minutes, starting with instrumentation only. Two setup errors and a missing
browser header delayed the matched runs. Freezing the measurement build
kept the repairs separate but held three writers for about 11 minutes.
The 376 automatic Rust checks shared one run. The manual project case
remains for 06. The first browser run passed 40 of 49 and exposed a focus
loss and two fixture assumptions about pages. Repeating the browser runs
and unit checks cost another seven and a half minutes. Rust inputs stayed fixed.
Check continuation consumers before the next long run. In D, rehearse
both the valid and deliberately unpaired paths before the full gate.
Keep release helpers together and browser and managed runs exclusive.

Phase D took about 60 minutes including verification. The final fixture
was the dependency for the rehearsal. Three workers split reply loss,
outcome readers and comparison approval. The review found two missing
checks before the first physical run. Compare the selected reports with
the actual stored publications, and wait for executor release after
the peer settles. The rehearsal caught a rebuilt daemon before launch.
Pin the release tools after compiling the test and measure on a clean
tree. Rebuilding the daemon twice after the first compile cost about a
minute. No physical result from the rehearsal counted toward acceptance.

The full gate took 7 minutes 53 seconds. Strict checks used 117 seconds
and the automatic run used 330 seconds. Sharing that run covered the
earlier Rust suites with one build. The private 144-second conversion
ran alongside API checks, audits and preparation of the release tests.
The browser peer fixture waited about a minute for its explicit close
after Chromium finished. Send the stop signal as soon as the browser
disconnects. The longest chain after the gate was fresh client observation,
two exclusive physical runs, contention, the client and managed suites
and disk-backed growth. There was no serial comparison.

A person should be able to leave an investigation running, return to the same objective,
renew it, cancel unwanted work and compare different results. A history of earlier decisions
must neither block those actions prematurely nor make a stale decision valid. Remove the
retired operations that make that path harder to understand and maintain.

The [review checks](../../verification-evidence.md#architecture-review-checks) establish the
starting failures at `008bc523`. Each prompt gives the cases needed to reproduce them without
the reviewer's local files. The [integrated Linux run](../../verification-evidence.md#integrated-linux-verification)
is the comparison point for the client and growth exercises.

## Execution order and owners

Each row is a complete assignment. Within a phase, work can overlap under the
[ownership rules](orchestrator.md#assign-work). Finish the phase before advancing.
The last column names focused suites in addition to the checks in the linked prompt.

| Phase | Assignment and outcome | Accountable owner | Focused checks |
| --- | --- | --- | --- |
| A | [01 Continue under one direction and collect released detail](01-direction.md) | Runtime and retention maintainer | `durable_runtime`, `steering`, `task_workflows`, release growth |
| A | [02 Keep withdrawal available at capacity](02-withdrawal.md) | Method maintainer | `task_workflows`, `control_plane`, CLI and browser methods |
| A | [03 Distinguish outcomes and prevent repeated work](03-assessment.md) | Assessment maintainer | `model_admission`, `steering_scope`, unattended assessment |
| B | [04 Delete retired product paths and constrain compatibility](04-removal.md) | Contract maintainer | Model and managed contracts, direct execution, stopped copies, dependency checks |
| C | [05 Keep control responsive and make a return understandable](05-return.md) | Daemon and client maintainer | Queue, search, streams, CLI, web and paired timing |
| D | [06 Prove the combined result and close](06-acceptance.md) | Orchestrator | Full local gate, client journeys, release growth, storage, managed and peer evidence |

## Rules for every assignment

Follow [AGENTS.md](../../../../AGENTS.md), the [workflow](../../workflow.md) and
[ADR 0054](../../../decisions/0054-continuous-workflows.md). Inspect the current callers,
tests, manifests and working diff. The listed paths are starting points. Fix each cause
through all consumers and remove the superseded path in the same change. Put regressions in
the maintained Rust suites and exercise the real public entry where one exists. Client work
covers these interactions and their verification only. Keep Svelte a thin daemon client.

**One adoption decision for the sprint.** At the start of A, the coordinator records the
[existing support boundary](../../../reference/versions.md) and applies
[04's compatibility rules](04-removal.md#support-boundary) to every change. Coordinate
durable changes in A so intermediate builds never become new supported store generations.
Use unambiguous markers for incompatible bytes. A checked phase must open or explicitly
convert each supported source and reject unknown input untouched. Preserve exact prior
records, identity, claims, spending and receipt conflicts. Coordinate protocol, Rust client,
CLI and JSON, generated web types, examples, operator guidance and version checks together.

For each phase, build prerequisites, compile affected callers, verify discovery and run the
[focused suites](../../workflow.md#focused-suites) with all features. Cover faults, recovery,
refusals, examples, [API review](../../../reference/public-api-policy.md#review-method),
documentation contracts and diff checks. Apply [web verification](../../../../apps/web/README.md#maintain-and-verify)
and [direct use](../../workflow.md#verify-the-client-experience) for client changes.
Keep one short current handoff per assignment once execution begins. Name the tested revision,
removed paths, results, limitations and next dependency. No known failure moves to acceptance
as unfinished implementation.

**Prompt 06 owns the full gate and integrated journey** under the
[multi-phase schedule](../../workflow.md#explicit-multi-phase-sprint-schedule).
Earlier passes establish focused behavior only. Completion requires every row, including
the two deletions, evidence on contention, a direct return and the combined interrupted
journey. Record any unavailable human or device evidence separately. A failed requirement
stays open until corrected or explicitly rescoped by the owner.

## Limits

Use disposable data, controlled endpoints and approved local fixtures. No live migration,
deployment, data reset, external publication, paid calls, new inference or provider work.
Preserve separate workflow, execution-host and managed-resource authority. Keep the existing
daemon path. Exclude unrelated features, wholesale package rearrangement, and new compatibility
layers for disposable builds. Do not start a successor sprint.
