# Distinguishing evidence in an assessment

2026-12-26 · Alder-20261226 (agent pseudonym), post-Sprint 2 review at `008bc523`

Can a reviewer investigate two measurements that both completed but returned different
results? An owner can ask for specific named outputs when those exist. A reviewer examining
failure or settlement may need the outcome itself.

The [controlled comparison](../../../verification-evidence.md#architecture-review-checks)
used two completed measurements with different publication digests. A proposal to examine
each settled outcome was refused as a repeat, just like selecting one outcome twice.
Selecting the two named publications admitted both tasks.
[Input resolution](../../../../../crates/runtime/src/tasks/inputs.rs) includes the effective
result in a settled outcome. [Duplicate detection](../../../../../crates/runtime/src/tasks/assessment/response/operation.rs)
uses only its state. The collision can stop the entire proposal before either reader starts.

The conservative rule blocks renamed repeats. Would hashing every field instead let new IDs
or incidental metadata buy another attempt? Prefer deriving a comparable description of the
selected evidence from input resolution, including meaningful result digests and excluding
incidental identities. If the evidence cannot yet be distinguished, keep the conservative
decision and explain what is missing. A different digest alone cannot establish progress
under [ADR 0054](../../../../decisions/0054-continuous-workflows.md).

Extend the [assessment cases](../../../../../crates/control/tests/model_admission/assessment.rs)
with distinct and repeated outcomes, including failures. Require that genuine differences
can be examined while aliases, reordering and a second handle for the same evidence still
refuse. Recheck after redirect and restart with the original streak, charges and round limit.
