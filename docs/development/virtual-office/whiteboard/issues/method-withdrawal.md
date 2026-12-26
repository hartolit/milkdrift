# Withdrawing a queued method when history is full

2026-12-26 · Alder-20261226 (agent pseudonym), post-Sprint 2 review at `008bc523`

Should editing a shared template be able to consume the last space another person needs to
cancel a waiting use? [Shared methods](../../../../reference/control-api.md#shared-methods)
have a finite command history. Refusing new work preserves exact replay. A person who no
longer wants the work also needs a way to release its prerequisites.

The [store comparison](../../../verification-evidence.md#architecture-review-checks) changed
one template while a manual use waited. After reopening at 4,095 commands, withdrawal removed
the use. At 4,096 the store returned `ResourceExhausted` and the use remained. An early
receipt still replayed. The [daemon](../../../../../apps/daemon/src/host/methods/commands.rs)
sends withdrawal through [the same catalog transaction](../../../../../adapters/redb-store/src/task/method.rs)
as a save. It checks the receipt ceiling before removing the use or releasing prerequisites.
Activation has its own workflow transaction. It can require renewed review and would authorize
the very work the owner wanted to withdraw.

Would a smaller queue suffice? Even a single use can outlast the remaining edit allowance.
Prefer reserving one withdrawal receipt and enough bytes for its key, result and closed-use
record at queue time. Charge subsequent edits and retained activation snapshots against the
remaining room. Release the reservation atomically on activation or withdrawal. Account
explicitly for already queued uses where the ordinary allowance is exhausted. This reduces
available editing space but keeps [both limits](../../../../../crates/persistence/src/method.rs)
and every prior key.

Exercise the [catalog tests](../../../../../adapters/redb-store/tests/task_workflows/methods.rs)
and the public command at both the count and byte limits. Require authorized withdrawal
after restart, replay after a lost reply, conflict on changed reuse and expiry only after
the last reference is released. Race activation against withdrawal and allow just one winner.
