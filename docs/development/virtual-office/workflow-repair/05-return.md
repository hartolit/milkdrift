# 05 · Keep control responsive and explain the next action

**Owner** · Daemon and client maintainer in phase C. Preserve the baseline before changing
request handling. Follow the [sprint rules](README.md#rules-for-every-assignment),
[implementation](../../practices/implementation.md), [documentation](../../practices/documentation.md)
and [cohesive review](../../practices/cohesive-review.md).

## Locate the delay and fix demonstrated causes

Use [paired observations](../../verification-evidence.md#return-visits-and-paired-observations)
and [the reported search timeout](../../verification-evidence.md#what-the-runs-caught).
The original 40.7 seconds included setup. Browser queue timing cannot isolate the daemon.
Before changing behavior, define the workloads, timing boundaries, timeout and failure rules.
Use the same release profile, configuration, selected edit, fixture sizes and repetitions
before and after. Keep the existing browser deadlines and retain failed attempts.

1. Extend [the Rust harness](../../../../tools/evidence/README.md#return-from-another-client)
   and [browser measurements](../../../../apps/web/tests/browser/browser-delivery.ts).
   Observe bounded, redacted request correlation, daemon enqueue, dequeue, service and
   response, task and artifact bytes, direct read, hint, refresh, selection and visible
   result. Separate setup, wait and work. Include scheduling delay and stop delivery.
   Use monotonic intervals with alignment error. Keep measurements out of workflow history.
2. Run quiet and contended comparisons on fresh and populated stores. Cross idle and active
   observers with no search, early matches and a full page of large nonmatches. Include
   competing reads, a ready task and an authorized stop while search is in progress.
   Capture distributions, maxima, timeouts, overloads and resyncs. Reject mismatched pairs.
   Compare the [owner queue](../../../../apps/daemon/src/host/queue.rs),
   [search](../../../../apps/daemon/src/host/tasks/reads.rs),
   [text reads](../../../../apps/daemon/src/host/tasks/reads/content.rs),
   [stream](../../../../apps/daemon/src/http/tasks.rs) and [refresh](../../../../apps/web/src/App.svelte).
3. Fix reproduced blocking or wasted work in its owner. If large searches hold up controls,
   bound aggregate work per turn and yield through checked continuation. Verify forward
   progress even for a large result, no skipped matches, clean cancellation and fresh access
   checks after cursor, generation or grant changes. If another stage dominates, fix it and
   show the effect. Do not mask failures with longer timeouts, an extra scheduler or a second
   search authority. Retain the simple path where the comparison rules out a suspected cause.
   Distinguish current evidence from a claim about the original incident.

## Return without reconstructing the workflow

Exercise the [client experience](../../workflow.md#verify-the-client-experience) directly.
Exchange CLI and browser roles after losing a submission reply. In a fresh session find the
answer, follow up once, recover from a wrong choice and return to the interrupted comparison.
Can the reviewer identify the objective, changed evidence, running or uncertain work,
remaining allowance and consequence of the next action? Compare with reading an issue and
two traces. Record decisions, repeated choices, time and first confusion. Fix the observed
friction in discovery, [review](../../../../apps/web/src/components/WorkflowReview.svelte),
the canvas and the corresponding CLI path. Preserve selection, unsent work, keyboard and
non-drag access. Never infer approval from a successful verifier.

Run daemon queue tests and `control_plane`, CLI `automation`, Rust client and protocol suites,
[web checks](../../../../apps/web/README.md#maintain-and-verify), comparison, assessment and
connected browser cases. Repeat the difficult return on the repaired build. Use a volunteer
or a physical second device when actually available and authorized. Keep separate results for
agent use, simulated sessions, human feedback and device coverage. Exit with regression tests
for every observed defect and the before/after comparison. A timing table alone cannot close
a reproduced control delay or an unusable interaction.
