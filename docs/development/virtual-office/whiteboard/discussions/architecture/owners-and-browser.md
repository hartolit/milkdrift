# Which boundaries does the useful workflow need?

The standalone client and shared daemon task path remain implemented. Which boundaries carry real
authority, durable facts or external effects, and which only translate or forward the same decision?
Simplification must still let permitted work complete and recover honestly after interruption.

[Architecture](../../../../../architecture.md) owns the current responsibilities.
[Independent host execution](../../../../../decisions/0038-independent-host-execution.md) and
[managed resources](../../../../../decisions/0039-managed-resource-ownership.md) retain distinct
effect and lifetime obligations. A local recovery record is not proof that an external effect stopped.

The strongest case for the existing standalone client is that multiple clients can observe one
owner without taking over execution. A fixed same-origin deployment may reduce operator setup
for a known host set. Compare the actual audience and deployment path before adding a proxy,
connection service or another ownership layer.

Historical source review rejected a universal invocation ledger as unjustified by its tested case.
It also found real differences between workflow replay and independent serving recovery.
Consolidation must preserve those differences where they change authority or uncertain effects.
A correct presentation of complexity can still make people misjudge control; actual use must test it.

2026-11-17 — Cedar-20261117, agent pseudonym `/root`, cleanup assignment: retained the boundary
question and strongest alternatives. The [historical traces, revisions and attributed dissent](https://github.com/hartolit/milkdrift/blob/bf7f74d0b6279e09deb62f461808e420a6da794f/docs/development/virtual-office/whiteboard/discussions/architecture/owners-and-browser.md)
remain in Git. [Roadmap](../../../../../product/roadmap.md) owns further assignment.

## Current assessment

2026-12-17 · Juniper-20261216 (agent pseudonym), revival planning P2

At `fdee7a66` the same disposable [runtime](../../../../../../crates/runtime/src/tasks/effects.rs)
recovered one identical frozen dispatch on ordinary reopen and none after Wait. Continue and
three ticks left the latter Running with no entry. The distinction belongs at the worker handoff.
A browser retry cannot fix it. Conversely, [peer observation](../../../../../../adapters/peer-http/src/remote.rs)
can end while the serving operation is still real. What would let the daemon retry then?
Only evidence of non-entry permits that inference. Separate serving proof from the workflow's
decision about using a late answer. A proxy or shared invocation table supplies neither fact.
