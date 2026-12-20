# 06 · Let a review advance the investigation while the person is away

**Owner** · Task control maintainer after [05](05-effects.md).

Use the [packet rules](README.md#rules-for-each-prompt), [implementation](../../practices/implementation.md),
[documentation](../../practices/documentation.md) and [cohesive review](../../practices/cohesive-review.md).

Follow `crates/control/src/tasks/model_actions.rs`, `crates/runtime/src/tasks/{model_actions,admission,inputs,scheduling,policy}.rs`,
`crates/capability-host/src/model_loop.rs`, `adapters/model-provider/src/adapter/report.rs`,
daemon maintenance, protocol and clients, `crates/control/tests/model_admission.rs` and
`tools/evidence/src/bin/connected-tasks/`.

Enable bounded automatic assessment only under explicit ongoing authority. On a relevant review,
result, failure, redirect or authorized resume, persist a coalesced trigger per direction and
check with evidence version. Allow at most one outstanding assessment per check and remember
a newer wake. Admit ordinary review tasks through control with deterministic request identity.
Freeze a scoped manifest containing available capabilities, current constraints, relevant claims, dissent,
inputs and omissions. Remove first-32-history context selection. Refuse missing required context.
Use external capabilities only. No agent or client is responsible for launching each round.

Accept typed dispositions to keep the plan, investigate, repair, ask, stop or propose finish.
A disagreement alone cannot force execution. Revalidate the daemon-derived read and write sets,
requested action and effects, evidence gap, sources, current grant, step bounds, location and protected
checks. Commit decision, explanation, source link, trigger consumption, charges, aliases, batch
and receipt together. A stale direction requires fresh assessment. Remove feedback that resurrects
old instructions. Bound format repair to the same current basis. Preserve old pending and later
legacy responses as reviewable suggestions. A new enrollment cannot retroactively approve them.
Keep manual corrections and authorized future additions usable.

Permit new strategies and unanticipated tasks within the current grants and budget. Test a new
approach proposed by a model without prior enumeration, including revision and correction.
Refuse its counterpart that crosses a permission or explicit approval boundary. Exercise an
unrelated objective that needs neither a paired measurement nor a human verdict.

Use normalized evidence and operation identities independent of aliases. Only validated new
evidence for a missing requirement or an authorized substantive decision can advance progress.
Count every round and repair. Wait on a finite no-progress streak, cumulative exhaustion,
unresolved effect or missing authority. Apply waits to the affected work. Keep independent work
moving unless a global hold or ceiling prevents it. Recheck all current approvals and unresolved
effects before completion. Expose why each assessment acted or declined in both clients.

Run model_admission, task_authority, durable_runtime including model_faults, model contracts,
mock_endpoints, host, client and connected browser suites. Make a controlled reviewer challenge
daemon blame with no client connected. In a no-redirect run verify an allowed discriminating
trace starts once. In a separate race, hold that proposal until after a redirect. Require
conflict and exactly one new client trace C under the new direction, as in 10.
Try an equivalent renamed plan, a newly worded repeat of M after redirect, stale proposal,
unrelated progress, malformed output, lost receipts, malicious Remove plus Finish and no-progress
after restart. Test failed C, a successful linked correction and explicit future adoption.
Return in a fresh client and identify the redirect, missing evidence and next step from
the UI alone. Stop on repeated manual relaunch of permitted rounds, unintended effects
or missing information needed to decide. Fix confusing interactions before expanding scope.
