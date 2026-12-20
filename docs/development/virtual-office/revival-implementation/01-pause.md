# 01 · Make a pause survive until the person resumes

**Owner** · Runtime and capability-host maintainer. Use the reviewed baseline and
the preserved first-workflow and branch evidence.

Use the [packet rules](README.md#rules-for-each-prompt), [implementation](../../practices/implementation.md),
[documentation](../../practices/documentation.md) and [cohesive review](../../practices/cohesive-review.md).

Start at `crates/runtime/src/tasks/{admission,effects,policy,scheduling}.rs`,
`crates/capability-host/src/{worker,model_loop,native_paths}.rs`, registry execution,
`adapters/redb-store/src/native_paths.rs`, `apps/daemon/src/host/tasks/`, CLI workflow commands,
`apps/web/src/components/CanvasWorkspace.svelte` and `tools/evidence/src/bin/connected-tasks/setup.rs`.
Read the lifecycle and deferral tests at `1225fa0e`. Port the responsibility onto current main
with its later first-task path. Do not merge the branch, projects or saved canvases.

Separate human pause identity, missing input and policy waits. Only an authorized resume naming
that pause releases it. Preserve other holds. Bind input, unrelated edits and feedback must
leave it in place. Serialize pause with final entry and every locally mediated model, file and
process step. Persist step identity and charge against the parent's reservation. An entered
step may still run. End a blocked partial loop honestly and never redispatch it as unentered.

Keep exact unentered starts through pause, contention, cleanup and restart. Drop preparation
before releasing claims. Requeue only with exclusive non-entry proof, preserving input, grant,
selection and start. Release occupied worker slots fairly. Retain ownership on failed handoff.
Recheck authority at redispatch and entry. Stop and cancellation stay distinct from physical
proof. Show queued, frozen, entered, paused, stopping and uncertain consequences in both clients.
Replace implicit resume, pause-as-failure and the bypassing startup dispatch queue. Preserve
existing wait questions as conservative holds and map prior unentered and uncertain starts
without synthesizing entry. Keep restart and exact replay for prior commands.

Run durable_runtime, effect_worker, native_path_claims, model_admission and the client checks.
Reproduce Wait plus unrelated input, freeze then pause then execute, paused reopen then resume
and ordinary reopen. Require zero unauthorized entries and exactly one safe start after resume.
Race an old resume against a new pause, pause after a model reply before its tool call, stop
during preparation, busy peers, grant revocation and lost commit replies on both sides of entry.

Restore the finite connected check on Windows using the authority owner's canonical native path
conversion at the fixture boundary. Verify with a positive drive-root case and invalid roots.
Never weaken scope validation. Run the existing connected CLI check on disposable roots.
Before storage replacement, retain the tested 01 revision and a release baseline for
[the growth exercise](10-acceptance.md#growth-and-interruption). Start with 4,096 allowed
admissions and default storage. Measure fixed live work at reachable checkpoints and record
the first refusal with its cause. Do not raise a limit
to manufacture a baseline past exhaustion.
Exercise the redacted delay report in the UI. Leave and return from a fresh client, then
ask which timestamps would distinguish causes. Check for confusing choices, identify the
executor and verify the actual named answer used. Record what a shared issue would require
the person to supply manually. Stop for a failed premise or incomplete recovery. Hand off
a reliable one-off with no claim about autonomy.
