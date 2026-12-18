# 04 · Redirect future work and protect the required comparison

**Owner** · Control and authority maintainer after [03](03-continuation.md).

Use the [packet rules](README.md#rules-for-each-prompt), [implementation](../../practices/implementation.md),
[documentation](../../practices/documentation.md) and [cohesive review](../../practices/cohesive-review.md).

Start from `crates/blueprint/src/task.rs`, `crates/authority/src/{evaluator,model}`,
`crates/control/src/tasks.rs` and source authorization, `crates/runtime/src/tasks.rs` and
admission, inputs and effects, `crates/capability-host/src/model_loop.rs`,
`crates/control-protocol/src/tasks.rs`, `crates/control-client/src/tasks.rs`,
`apps/daemon/src/{http/tasks,host/tasks}`, `apps/cli/src/command/workflow/` and
`apps/web/src/{App.svelte,components/CanvasWorkspace.svelte,lib/canvas.ts}`.

Keep first task and ordinary follow-up simple. Move eligibility for named answer reuse into the
daemon's scoped result projection. Replace duplicate client selectors. Add a versioned direction,
protected checks, capability and effect boundaries, verifier and finish policy to the same workflow.
Expose guarded enrollment, preview, steer, carry-forward, amend, attest, pause, stop and finish.
Use separate explicit authority for steering, criterion change and approval. Keep prior grants
unchanged. Let a solo owner attest with a nondelegated approval scope. Require explicit closure
of checks with evidence. Later changes retain prior dispositions. Keep old workflows manual
without inferred direction, check or consent. On steering enrollment fence any older planner
responses for individual review. No automated enactment of these new decisions yet.

Hold old work by default on a redirect. Carry forward only reviewed independent tasks with
unchanged evidence and disjoint resources. Revalidate the complete affected closure at commit,
then guard final entry and every mediated step. Settle superseded unentered work only with
proof. A committed effect can finish and stays charged. Keep earlier evidence attributable.
Protect criteria transitively against remove, revision, input substitution, weaker predicates,
alternative verifiers, incompatible correction, hidden changes via tools or a finish request.
Make new dependency predicates explicit. Existing effective predicates survive.

Project a bounded return page with current direction, reasons, dissent, evidence links, outstanding
effects, spending and the next decision. Show old versus current authorization and consequences.
Support accessible list, canvas, CLI, independent JSON and recent actor-scoped acceptances.
Coalesce snapshot refresh with one pending rerun, resync after gaps and discard stale/revoked
responses. Warn on unsent draft loss. Layout must never affect these decisions.

Run blueprint, authority, control, durable_runtime, effect_worker, protocol, client and browser
checks. Start a local daemon-read measurement M with ordinary terminal evidence in this checkpoint.
Leave lost remote proof to 05. Accept a challenge R, redirect to client trace C
and carry forward calibration K. Prove a hidden writer cannot follow K. Race redirect against
freeze, step entry, approval and conflicting edits. Test Remove plus Finish with a fresh version,
unreadable evidence, a stale preview, an input rebind and an authorized prospective amendment.
For this investigation only, require two clients observing one receipt and generation with clock bounds, on
fresh and populated stores. Use a configured Rust comparison tool to reject mismatched
installation, fixture, workflow, edit, generation, missing observations or invalid clock basis.
The daemon verifies the selected verifier generation, exact frozen trace references, positive
verdict and current owner attestation on those same facts. Keep causal judgment with the person.
Refuse mixed pairs even with identical generation numbers. Stop unless a returning person
can guide and complete this case manually without weakening a check.
