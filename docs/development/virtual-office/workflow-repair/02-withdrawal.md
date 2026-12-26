# 02 · Withdraw queued work at capacity

**Owner** · Method maintainer in phase A. Use [01's](01-direction.md) agreed release contract
and give the coordinator any schema changes. Follow the [sprint rules](README.md#rules-for-every-assignment),
[implementation](../../practices/implementation.md) and [documentation](../../practices/documentation.md).

Reproduce [withdrawal at the last slot](../whiteboard/issues/method-withdrawal.md) in
[store tests](../../../../adapters/redb-store/tests/task_workflows/methods.rs) and through
[daemon commands](../../../../apps/daemon/src/host/methods/commands.rs). Queue one manual
use, fill history with another editor's saves and reopen. In the baseline, withdrawal
succeeds after 4,095 commands and fails after 4,096. Require it to succeed at both
boundaries after adoption. Separately exhaust bytes with large requests and snapshots. Preserve
a saturated pre-change fixture so earlier refusal of ordinary saves cannot mask the defect.

## Make every waiting use cancellable

* [Method storage](../../../../adapters/redb-store/src/task/method.rs) owns admission and
  [accounting](../../../../crates/persistence/src/method.rs). Reserve one withdrawal per use
  on acceptance. Bound its worst valid canonical request, key, result, closed entry and
  account growth. Prove the bound against the public reader. Charge saves, replacements
  and [activation snapshots](../../../../adapters/redb-store/src/task/method/activation.rs)
  against remaining space. Keep the reservation through failed activation and repair.
  Release it once on successful withdrawal or activation, atomically with the outcome.
* Cover **already full stores**. Provide finite protected space for the outstanding uses
  that predate reservation, capped by the existing queue bound. Ordinary work cannot use
  this space or replenish it by cycling new uses. Include it in validation, accounting
  and the supported cutover. Preserve every old receipt. Never solve a shortage by
  activating unwanted work, silently enlarging general capacity or rotating a key.
* Verify [integrity](../../../../adapters/redb-store/src/task/method/integrity.rs) from
  receipts, closed uses and origins after interruption and conversion. Retain the distinct
  workflow receipt for activation. Keep withdrawal available to the authorized actor even
  when a changed template or unavailable input prevents activation. Show actionable limits
  and recovery in [CLI](../../../../apps/cli/src/command/method.rs) and
  [browser](../../../../apps/web/src/components/MethodUses.svelte).

## Verify and stop

Run persistence, redb `task_workflows`, `integrity_regressions` and `application_state`,
Control, daemon `control_plane` method cases, CLI `automation`, browser method components
and connected cases. Test maximum queue width, a stale version, revoked or different
actor, conflicting key, lost reply, restart and stopped copies at both limits. Race manual
and automatic activation against withdrawal. Verify exactly one durable decision, no
partial expansion and no leaked reservation. Confirm the last prerequisite release wakes
collection, while another use still protects it. Exit only when old and new waiting uses
can be withdrawn and prior requests replay exactly.
