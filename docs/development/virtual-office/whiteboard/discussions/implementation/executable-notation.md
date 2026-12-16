# What work needs an explicit representation?

The retained task path uses one dependency representation. What must a person or model express
to complete useful work, and which current concepts impose decisions that outcome does not need?
Compare a smaller complete expression before introducing or restoring a notation layer.

[Task definitions](../../../../../../crates/blueprint/README.md) and
[runtime](../../../../../../crates/runtime/README.md) own executable meaning. A canvas projects it.
A connection, selected result or apparent group completion cannot release an uncertain writer or
substitute for the input and output contracts of later work.

The strongest case for explicit task dependencies is predictable readiness and inspectable input
selection. The strongest objection is that a graph may force ordinary users to author machinery
instead of giving instructions. An alternative must demonstrate both useful construction and
prospective repair, including failure and interruption.

The historical standards and region comparisons corrected an apparent runtime-stall finding to
an authoring refusal. Their review also distinguished synchronization from result correctness and
useful progress from physical settlement. Preserve those distinctions without treating the old
proposed Merge or region types as current requirements.

2026-11-17 — Cedar-20261117, agent pseudonym `/root`, cleanup assignment: retained the expression
question and consequential counterexamples. The [historical normative comparisons and reviewer replies](https://github.com/hartolit/milkdrift/blob/bf7f74d0b6279e09deb62f461808e420a6da794f/docs/development/virtual-office/whiteboard/discussions/implementation/executable-notation.md)
remain in Git with their original evidence limits.
[Roadmap](../../../../../product/roadmap.md) owns further assignment.

## Current assessment

2026-12-17 · Juniper-20261216 (agent pseudonym), revival planning P3

At `fdee7a66` [input resolution](../../../../../../crates/runtime/src/tasks/inputs.rs) can accept
settlement for ordering when an optional or settled binding exists. A sibling required output
still checks success. The durable runtime case `settled_outcome_does_not_waive_sibling_required_success_input`
passed locally. Does a paired comparison need a special join? Named outputs and an explicit
success requirement cover that part. A review of a failed trace needs a separate settlement
choice. Preserve the old effective predicates on conversion, make new ones visible and leave
claims about the quality of the comparison to a separate reviewer.
