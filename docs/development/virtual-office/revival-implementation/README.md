# Revival implementation · Sprint 2

**Local verification complete through 10 on December 26, 2026.** The
[01 handoff](01-handoff.md) records the completed return check. The
[02 handoff](02-handoff.md) records the verified storage upgrade. The
[03 handoff](03-handoff.md) records the verified continuation and collection
checks. The [04 handoff](04-handoff.md) records the manual return and
comparison. The [05 handoff](05-handoff.md) records late proof after restart.
The [06 handoff](06-handoff.md) records unattended review and the Linux pickup.
The [07 handoff](07-handoff.md) records the verified native project boundary.
The [08 handoff](08-handoff.md) records method activation and recovery.
The [09 handoff](09-handoff.md) records physical project worker qualification.
The [10 handoff](10-handoff.md) records the integrated run. The owner deferred the broader
architecture review until after this sprint. The
[accepted design](../../../decisions/0054-continuous-workflows.md) permits novel approaches
within authorized capabilities, environment, resources and budget. Keep the paired trace and
attestation requirements specific to the example investigation.

The outcome is a useful answer followed by an optional, bounded investigation that a person can
redirect from another device. Accepted work, its reasons, its limits and its unresolved effects
must survive restart. The demanding case is an investigation of delayed updates between two clients.
A review challenges daemon blame, the person changes direction to browser refresh, a measurement
remains outstanding and the daemon restarts. The integrated scenario is in [10](10-acceptance.md).

For a fresh chat with delegated work, use the [orchestrator instructions](orchestrator.md).

## Dependency order

Use the numbered prompts in order. Each depends on the preceding checkpoint and includes its
callers. Each row names the responsibility and minimum focused evidence.

| Prompt | Responsibility | Usable result and focused checks |
| --- | --- | --- |
| [01](01-pause.md) | Runtime and host maintainer | Pause and resume reliably, including worker races, control-plane, Windows fixture and fresh-client return. |
| [02](02-storage.md) | Persistence and runtime maintainer | Read and change addressed records, convert supported stores offline and verify fault recovery. |
| [03](03-continuation.md) | Scheduler and accounting maintainer | Sleep, wake, renew and collect safely beyond 4,096 admissions. Measure limits and fairness. |
| [04](04-steering.md) | Control and authority maintainer | Steer and verify manually from both clients. Prove criteria and step entry survive races. |
| [05](05-effects.md) | Capability host and peer maintainer | Resolve late proof without re-entry. Exercise two daemons, conflicting proof and holds. |
| [06](06-assessment.md) | Task control maintainer | Advance permitted reviews while absent. Test stale intent, stalled rounds, restart and operator intervention. |
| [07](07-project.md) | Daemon and native process maintainer | Attach an existing folder and verify effective access, recovery, aliases and concurrency. |
| [08](08-method.md) | Blueprint and control maintainer | Reuse a procedure locally. Verify activation, restart, nested edits, exports and grants. |
| [09](09-podman.md) | Managed Linux maintainer | Use an explicitly attached folder in a qualified worker. Exercise actual mounts and interrupted cleanup. |
| [10](10-acceptance.md) | Integration and evidence maintainer | Own the full gate, direct client checks, scale evidence and combined operator journey. |

## Acceptance criteria

The owner can retrieve the first result and redirect a running investigation from a fresh device
without rebuilding its history. An allowed review can advance during absence. A later proposal
cannot remove a protected check. Interrupted work recovers with its original charges, evidence
and access limits. Reuse and project choices remain explicit. The same workflow crosses 4,096
admissions with bounded active work, correct expiry and exact replay. Run the final prompt's gate and evidence
on the integrated revision. Codex exercises the user journeys directly under the
[client verification procedure](../../workflow.md#verify-the-client-experience).

## Rules for each prompt

Read [AGENTS.md](../../../../AGENTS.md) in order, then
[workflow](../../workflow.md) and the practices linked from that prompt. Source paths are
repository-relative starting points. Inspect all current producers, consumers, tests and Git
state. Use Rust for backend work, diagnostics and fixture orchestration. Svelte stays a thin
public daemon client. No local inference, new provider family, remote workflow owner, network
overlay, paid calls, deployment, live migration or destruction of stores or project files.
Keep existing independent host, managed, peer, authority and recovery protections.

Finish the named behavior in production with its positive, refusal, replay, interruption and
recovery cases. Include conflicting requests and revoked access. Write and run the regression
with the fix. For each changed contract update the Rust readers and writers, protocol version
and exact refusals, CLI and JSON consumers, independent client, generated Svelte types and UI,
fixtures, affected examples and evidence tools in the same checkpoint. Preserve supported data
and original receipt equality. Supply a checked upgrade from the preceding checkpoint for each
new durable field. Missing facts stay absent. Avoid default grant expansion. Keep superseded
readers only for explicit offline adoption or lookup of old receipts. Update the owning ADR,
reference, operator guide, status and package docs as behavior changes. Delete bypasses.

Run the [focused suites](../../workflow.md#focused-suites) named by each prompt with all features
and required prerequisite builds. Compile changed packages and callers. Check actual test discovery,
affected examples and public APIs under the [API policy](../../../reference/public-api-policy.md).
For client changes run protocol and Rust client tests, CLI automation, daemon control_plane and
the [web checks](../../../../apps/web/README.md) including affected connected cases. For every
prompt run relevant documentation contracts, review the final diff and run `git diff --check`.
Keep raw logs in ignored `target/`. Commit reviewed changes locally by responsibility. Maintain
one short handoff per assigned prompt with tested commit, evidence, remaining limits and next
dependency. Do not waive a failure or start an unassigned successor.

Under the assigned [multi-phase schedule](../../workflow.md#explicit-multi-phase-sprint-schedule),
01–09 finish their focused checks. **10 owns the full local gate and integrated operator journey
on the final executable state.** An isolated assignment without that schedule follows the ordinary
full-gate rule. Earlier checks never establish integrated acceptance. Stop dependent work for a
failed product premise, unpreservable data or missing required access. Keep independent authorized
work moving.
