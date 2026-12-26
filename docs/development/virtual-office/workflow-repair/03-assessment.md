# 03 · Investigate different outcomes without authorizing repeats

**Owner** · Assessment maintainer in phase A. Agree on the direction and retention interfaces
with [01](01-direction.md) before touching shared callers. Follow the
[sprint rules](README.md#rules-for-every-assignment), [implementation](../../practices/implementation.md)
and [documentation](../../practices/documentation.md).

Extend [Control's assessment tests](../../../../crates/control/tests/model_admission/assessment.rs)
with the [three-way comparison](../whiteboard/issues/assessment-outcomes.md). Complete two
measurements with distinct publication digests. Propose two otherwise identical readers of
their settled outcomes in one batch. Expect both admitted. Select the same outcome twice
and require atomic refusal. Use the two named outputs as a positive control. Repeat with
meaningfully different failures where no named output is available.

## Make the evidence decision once

* Share the runtime's [selection of an effective result](../../../../crates/runtime/src/tasks/inputs.rs)
  with [operation identity](../../../../crates/runtime/src/tasks/assessment/response/operation.rs).
  Include the relevant outcome and evidence digests. Normalize the check, outstanding gap,
  operation and effective configuration under [bounded reconsideration](../../../decisions/0054-continuous-workflows.md#bounded-reconsideration).
  Keep equivalent handles, renamed tasks, reordered claims, timestamps and incidental
  provenance from creating fresh permission. Preserve the actual frozen inputs. Two
  authorized checks can inspect the same publication. A second check or renamed gap
  alone cannot justify repeating the same external measurement. Permit materially
  different work within scope.
* Cover unsettled bindings, absent optional outputs, corrections and evidence that has
  expired or is outside the reviewer's grant. A comparison cannot fetch new private context.
  If distinction is uncertain, expose what still needs review. Keep permission to examine
  different inputs separate from progress toward the protected outcome.
* Apply the rule to proposed work and [earlier operations carried across changes](../../../../crates/runtime/src/tasks/assessment/policy.rs).
  Preserve finite memory, no-progress accounting, prior refusals, cumulative rounds and
  stale-source rejection. Check pending and previously accepted operations on supported
  stores. If a historical digest lacks the facts for a safe comparison, hold that decision
  for scoped review with a reason. Do not invent a result, erase the old attempt or maintain
  parallel admission algorithms.

## Verify and stop

Run Control `model_admission`, `steering` and `steering_scope`, runtime `durable_runtime`,
redb decision and recovery tests, daemon `control_plane`, and the
[unattended assessment](../../../../tools/evidence/README.md#leave-an-assessment-unattended)
with CLI and browser return. Check duplicate proposals within and across batches, two checks
sharing evidence, lost replies, redirect after entry, restart, exhausted rounds and exact
receipt replay. Confirm explanations respect disclosure. Exit when a legitimate investigation
can proceed and the same earlier measurement under a new name still refuses.
