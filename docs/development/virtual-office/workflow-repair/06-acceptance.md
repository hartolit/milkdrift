# 06 · Integrated acceptance and full gate

**Owner** · Orchestrator after 01–05. This is the named final prompt under the
[multi-phase schedule](../../workflow.md#explicit-multi-phase-sprint-schedule).
Follow the [sprint rules](README.md#rules-for-every-assignment), [implementation](../../practices/implementation.md),
[documentation](../../practices/documentation.md) and [cohesive review](../../practices/cohesive-review.md).

## Prepare the integrated build

Use the real daemon, public clients, controlled endpoint, disposable project, qualified
local worker and peer. Extend the [interrupted measurement](../../../../tools/evidence/README.md#check-an-interrupted-measurement)
and [return visits](../../../../tools/evidence/README.md#return-from-another-client).
Keep the investigation on daemon A. Use separate fresh and populated stores B and C for
the measurements. Both clients must observe the same accepted edit within each condition.
The [comparison reader](../../../../tools/evidence/src/bin/compare-delivery.rs) requires
distinct edits across conditions. Bind the exact publications back to A.

Build the combined fixtures and exercise one short run before full verification. Check
that a reply really goes missing after acceptance, both observers correlate, invalid pairs
fail and valid evidence reaches the intended verifier. The existing
[plain task](../../../../apps/daemon/tests/two_daemon_peer/recovery/investigation.rs)
receives the create reply before looking it up. Discarding a received value cannot test
transport loss. Resolve integration failures, commit the reviewed executable changes
and confirm the candidate includes every required fixture. Never seed the result by
editing stored state. The short run does not count as final qualification.

## Demonstrate one complete investigation

1. Lose a submission reply, disconnect, recover the original receipt elsewhere and ask
   one named follow-up. Enroll the workflow. Queue a reusable comparison, change shared
   instructions, activate it, replay the lost reply and inspect the frozen origin.
   Leave a separately authorized reviewer working while the clients are closed.
2. Start a peer measurement and use the attached worker. Redirect with independent work
   carried forward. Challenge a stale proposal, a renamed repeat and a disguised writer.
   Pause before entry, restart with entered work unresolved, then resume the exact pause.
   Allow distinct outcome readers, preserve a failed task and direct a correction to future
   consumers. Return late proof, check the receipt and prove release separately. A cancel
   acknowledgement alone cannot suffice.
3. Preserve the [deliberately unpaired case](../../../../apps/daemon/tests/two_daemon_peer/recovery/redirect/pair.rs)
   and refusal of approval. Also complete a positive run through **that interrupted workflow
   path**. Use a valid protected pair from the outset or explicitly amend the criterion
   prospectively with new valid sources. Preserve prior dissent and failed evidence. No
   substitution of a correction for a protected source, fabricated verdict or transfer of
   approval from the standalone browser fixture. Retrieve and compare both traces and the
   verdict. Resolve outstanding obligations, require the authorized test owner's approval,
   deliberately finish and verify reopening needs a new decision. Assert the workflow
   outcome separately from [worker cleanup](../../../../apps/daemon/tests/two_daemon_peer/recovery/investigation.rs).

## Repeat stress, adoption and client checks

Repeat [01](01-direction.md) through 8,192 admissions and restart, [02](02-withdrawal.md)
at both ceilings, [03](03-assessment.md) across the cutover, [04](04-removal.md) for stale
entry and historical verification, and [05](05-return.md) under quiet and contested loads.
Keep separate fixtures for incompatible conditions. Verify no stranded holds, lost wakes,
duplicate entry, lost receipts or unbounded historical rewrite. Repeat
[stopped-copy conversion](../../verification-evidence.md#resumable-conversion-and-activation)
including interruption, damage, existing saturated queues, active work and host identity.
Use private copies and check the original source and rollback boundary.

## Accept the tested revision

* Follow [the build and full gate](../../workflow.md#full-local-gate) and
  [strict probes](../../workflow.md#strict-static-gate) with fresh output directories.
  Give `cargo strict-checks` the saved sprint base via `--secret-base`. Run
  `cargo test --workspace --all-features --no-fail-fast` and
  `cargo test --workspace --all-features -- --list`. Reconcile discovery, child counts
  and manual cases. Run the dependency audits and default/all-feature API comparisons.
* Run [storage stress and peer turnover](../../workflow.md#storage-boundary-stress),
  [actual binaries](../../verification-evidence.md#actual-binary-scenarios) with controlled
  fixtures, [managed Linux and project checks](../../verification-evidence.md#podman-project-attachment),
  [the web suite](../../../../apps/web/README.md#maintain-and-verify) on fresh daemons,
  CLI, assessment, comparison, and browser peer recovery. Recheck cleanup and active holds.
  Report tested platforms and distinguish device simulation and volunteer evidence.
* Correct failures at their owner. Recheck focused cases, then repeat the full gate and
  integrated journey on the final executable revision. Missing required access, a failed
  regression or unexplained disagreement keeps acceptance open. Never count the absence of
  a volunteer as human approval.
* Review the sprint diff against the findings, removals and original public workflows.
  Update canonical behavior, decisions, evidence and outstanding limits. Report orchestration
  results. Preserve the checked handoffs before following [office closure](../README.md#close-and-remove-a-sprint).
  Remove resolved whiteboard topics with supporting references, repair links and rerun
  documentation checks. Stop with the evidenced result.
