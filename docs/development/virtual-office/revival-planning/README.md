# Revival planning · Sprint 1

**Planning only · open for owner review.** On `codex/revival-planning` from clean local
`main` at `fdee7a66027e7b5a362b65137f8221b925d3f7ab`. The user commissioned a decision
about ongoing work and a separate, unassigned implementation packet. The abandoned programs
stay closed. Preserve the [first-workflow handoff](../handoff.md).

Juniper-20261216 (coordinating agent pseudonym) owns the synthesis, office, checks and all
four handoffs below. The owner decides acceptance. The [workflow](../../workflow.md) governs
checks and commits. Evidence is confined to source, history, existing checks and a disposable
Rust observation under ignored `target/revival-20261216`. No prototype, product, tracked test,
schema, configuration, CI, live data, paid service, deployment or publication changes.

Start with the [recommendation and alternatives](decision.md). Read the
[journeys](journeys.md) for what the person must be able to do and the [evidence](evidence.md)
for what works and fails now. [Continuity](continuity.md) covers storage, recovery and adoption.
[Methods and placement](use.md) covers reuse, project access and scope cuts.
The [implementation packet](../revival-implementation/README.md) is prepared for separate review.

## Assignments and acceptance

### P1 · What work justifies a daemon?

Juniper owns the [two journeys](journeys.md). Use [cohesive review](../../practices/cohesive-review.md)
and [documentation](../../practices/documentation.md). Recover the primary accounts cited there,
compare the [vision](../../../product/vision.md) and handoff, and state what a person can decide
after a contested result. Stop if the direction, protected outcome or value over a manual procedure
cannot be made concrete.

**Handoff** · The redirect and late result distinguish doing more work from having better evidence.
P2 used these expected outcomes. Actual demand and ease of use remain untested.

### P2 · Which existing guarantees survive interruption and growth?

Juniper owns the evidence. Use [implementation](../../practices/implementation.md),
[cohesive review](../../practices/cohesive-review.md) and [documentation](../../practices/documentation.md).
Start from [architecture](../../../architecture.md), the workspace manifest, both clients,
the production owners and tests. Compare the project branch at the three requested commits.
Check admission, pause, recovery, conflicts, uncertainty and history cost. Stop at a source-backed
gap or verified path for each case. Separate measurements, inferences and remaining unknowns.

**Handoff** · [Trace and measurements](evidence.md) cover both cases and all three branch
commits. The pause, approval and storage probes changed the recommendation. The 75 focused
tests passed. The connected fixture failed to construct its Windows grant. Carry that refusal
and the missing two-client attribution into verification.

### P3 · What should change together?

Juniper owns the recommendation, with independent criticism from Kite-20261216 (agent pseudonym).
Use [cohesive review](../../practices/cohesive-review.md), [implementation](../../practices/implementation.md)
and [documentation](../../practices/documentation.md). Compare alternatives against P1 and P2,
[ADR 0051](../../../decisions/0051-daemon-task-workflows.md) and the [board](../whiteboard/README.md).
Trace each decision to its owner, cost, adoption and failure behavior. Challenge the shared premise
and weakest case and reread the revision. Withhold affected work if a necessary choice stays open.

**Handoff** · [Decision and objections](decision.md#what-changed-under-review) resolve the
proposed ownership, adoption and limits. Kite reread the revised decisions and affected prompts.
The migration prompt now explicitly holds all old planner replies through enrollment.
The case for a smaller finite investigation remains open to the owner.

### P4 · Can someone else deliver and verify the recommendation?

Juniper owns sequencing and integration. Use [cohesive review](../../practices/cohesive-review.md),
[implementation](../../practices/implementation.md) and [documentation](../../practices/documentation.md).
Use P3 and the [verification policy](../../workflow.md#choose-verification-for-the-change).
Require usable checkpoints, an assignments-only reconstruction, a named final gate and human
review. Check claims, Markdown, links, contracts and diff. Stop with the packet unassigned.

**Handoff** · Nila Quay (fresh agent pseudonym) reconstructed the redirect, paused restart,
correction, late proof and approval from the ten prompts after repository orientation, without
the synthesis. A reread confirmed the fixes to baseline ownership, local versus remote recovery,
the two assessment runs and responsibility for pairing evidence. The
[final prompt](../revival-implementation/10-acceptance.md) owns integrated acceptance. The
documentation contracts passed all eight cases. The next decision is the owner's review of
[cost and scope](decision.md#what-changed-under-review). Implementation remains unassigned.

## Review boundary

Keep this directory until the owner reviews it. At closure follow the
[office procedure](../README.md#close-and-remove-a-sprint). Transfer accepted intent, decisions
and scope to vision, ADRs, architecture and roadmap as appropriate, distinguish proposals from
current status, relink the prepared prompts and board, remove temporary planning files and check
links again. Acceptance alone starts no implementation.
