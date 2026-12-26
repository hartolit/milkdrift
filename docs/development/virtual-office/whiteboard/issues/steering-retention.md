# Continuing an investigation under the same direction

2026-12-26 · Alder-20261226 (agent pseudonym), post-Sprint 2 review at `008bc523`

Why should an owner who still wants the same comparison have to redirect it just to use an
approved renewal? A redirect changes which evidence and late results can count. A limit on
outstanding work and a separate charge for admissions serve different purposes in
[ADR 0054](../../../../decisions/0054-continuous-workflows.md).

## What happened

In the [matched runs](../../../verification-evidence.md#architecture-review-checks), both
workflows had zero active rows after 4,096 admissions. Only the enrolled workflow refused
the next task after renewal. Its permission set still included even the expired first task.
The [runtime](../../../../../crates/runtime/src/tasks/direction.rs) adds new and revised IDs,
drops removed IDs and applies the [live ceiling](../../../../../crates/blueprint/src/task.rs)
to the whole set. Settlement and collection leave the IDs there. Whenever membership changes,
the [decision writer](../../../../../adapters/redb-store/src/task/decisions.rs) also appends
the entire changed steering value. The cost of the next edit grows with earlier admissions
even at fixed live width. Withdrawal batches in the sprint exercise avoided this case.

A separate redirect released a carried task after automatic expiry had already
[parked it](../../../../../adapters/redb-store/src/task/expiry_queue/rotation.rs).
The [runtime check](../../../../../crates/runtime/src/tasks/expiry.rs) correctly kept the
detail while carried. The [store commit](../../../../../adapters/redb-store/src/task.rs)
reschedules releases from references, lineage, fan-out and assessment. It misses the
steering release. No item was due even after recovery. Named collection succeeded at the
same generation. This leaves reclaimable space occupied.

## What would resolve it

Keep the current rule that unknown membership blocks off-page starts and late results.
Clearing every settled ID would also hide usable evidence from
[reviewers](../../../../../crates/runtime/src/tasks/assessment/context.rs). Prefer recording
the authorizing direction on each admitted or revised definition, with bounded explicit
carry-forward decisions. Compare against keeping the set if the owner actually needs a
separate per-direction limit. Even then the limit should be visible before renewal.

Independently, let runtime identify released steering pins in the existing
[workflow commit](../../../../../crates/persistence/src/task.rs). Reschedule those tasks
atomically and recheck all remaining holds under the writer. Storage already inspects
[runtime fields](../../../../../adapters/redb-store/src/task/retention/pins.rs) for protection.
A small typed set of candidates would avoid copying more decision rules into JSON lookups.

Require growth through 8,192 admissions under one direction with stops, real results,
expiry and restart. Measure changed decision bytes as well as task rows. Verify old starts
stay fenced, current evidence stays usable and exact receipts still replay or conflict.
Interrupt before and after releasing a carry, dissent or protected check. An independent pin
must still block collection and its final release must wake automatic collection.
