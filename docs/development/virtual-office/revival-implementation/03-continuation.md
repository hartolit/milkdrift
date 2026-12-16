# 03 · Continue past the old lifetime limit without resetting spending

**Proposed owner** · Runtime scheduler and accounting maintainer after [02](02-storage.md).

Use the [packet rules](README.md#rules-for-each-prompt), [implementation](../../practices/implementation.md),
[documentation](../../practices/documentation.md) and [cohesive review](../../practices/cohesive-review.md).

Work from `crates/blueprint/src/task.rs`, `crates/runtime/src/tasks/{scheduling,account,duration,capacity,policy}.rs`,
`crates/control/src/tasks/model_actions.rs`, `crates/authority/src/evaluator.rs`,
`crates/persistence/src/task.rs`, `adapters/redb-store/src/task/`, artifact accounting,
`apps/daemon/src/host/{queue,maintenance,startup}.rs` and both clients' limits, history and search.

Keep 4,096 as an initial live-task ceiling. Replace lifetime task and batch caps with checked
wide cumulative counters and finite authorized tranches. Keep existing accepted ceilings until
explicit renewal. Bind renewal to actor, expected account, direction where present, reason, delta,
currency and a replayable receipt. Preserve spent maxima, elapsed concurrent time, unresolved
reservations and failure counts. New prospective authority needs explicit independent issuance.
Never allow self-renewal, implicit resume, rollover refunds or replacing a frozen grant.

Drive one scheduler from indexed due work and durable coalesced wakes for changes, assessment,
input, settlement, resource release and deadlines. Replace recurring workflow sweeps. Bound rows,
bytes, retries, waiting backlog and edge fan-out. Persist remaining fan-out in fair pages. Recheck
readiness and current holds before entry. Recover lost wakes and occupied slots before scheduling.
Expose exhausted capacity, protected bytes, active limits and independent wait reasons in reads,
CLI and Svelte.

Enable configurable rolling detail expiry with preview for existing stores and a 30-day starting
period for new stores. Use durable time and transitive pins for active inputs, checks, starts,
pending work, transfers, receipts, future method references and unresolved host effects. Collect
in bounded restartable pages with zero-pin recheck. Keep compact lineage, expiration ranges and
exact original receipts including canonical bytes at finite capacity. Preserve reserved mandatory
controls, terminal proof, reconciliation and capacity-increase slots. Report refusal and retained
request content honestly. Never collect project folders or reset key space.

Run blueprint tasks, durable_runtime, task_authority, model_admission, task_workflows,
application_state, authority and client checks. Add the production-path scale exercise specified
in [10](10-acceptance.md#growth-and-interruption) now. Test a pinned chain, racing reader,
restart during collection, saturation, skewed clocks, replay after expiry, cancelled worker,
busy neighbor and idle sleep. Stop on any forgotten key, lost wake, unbounded historical work,
unearned permission or refund. Deliver a long-running manually steered workflow before automation.
