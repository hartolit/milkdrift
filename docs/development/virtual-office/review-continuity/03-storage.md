# 03 · Preserve accepted work with fewer storage rules

**Owner** · Persistence maintainer, phase A. Follow the [working agreement](README.md#working-agreement),
[implementation](../../practices/implementation.md), [documentation](../../practices/documentation.md)
and [cohesive review](../../practices/cohesive-review.md). Coordinate the
format decision with the orchestrator and both runtime owners before editing.

## Establish the supported evidence

Capture disposable, stopped examples with the original writers before changing
them. Use `3b2f0612` for physical 48 and `008bc523` for physical 47. Build
earlier writers from Git in isolated directories when needed. Include physical
48 workflows with pending and accepted assessments,
an entered manual operation, spent and disabled accounts, outstanding grants,
a blocked reader and prior refusals. Use real commands to establish the state.
Include older opaque review history with an outstanding reply and grant where
supported. Test the conversion and the next public command on the same store.
A synthetic digest test alone cannot establish that combined behavior.

Use the [version table](../../../reference/versions.md), [reader](../../../../adapters/redb-store/src/store/schema.rs)
and [0055](../../../decisions/0055-stopped-store-adoption.md). Keep physical 19
and 20 with internal 22, matching 25 through 47, current 48 and manual
documents 7 and 8. Retain the private 19-to-20 preparation step. If new
semantics require incompatible storage, use one distinguishable final format
and direct adoption from all supported inputs. Document the compatibility
decision in an ADR. No chain of sprint writers. Refuse unknown or damaged
inputs untouched. Verify source preservation, interruption and rollback.

Do not infer past entry, non-entry, spent rounds or comparable inputs from
missing facts. For opaque history, block automation wherever the available
proof cannot rule out repetition across checks. Test the actual reach of that
hold with two checks. Keep provably independent work and scoped manual control
available. Explain the scope consistently in diagnostics, the API and versions.
Preserve the old decision, exact replay, conflict checks and pending obligations.

## Simplify the durable boundary

* Compare [runtime assessment](../../../../crates/runtime/src/tasks/assessment.rs)
  and [direction](../../../../crates/runtime/src/tasks/direction.rs) with the
  store's [assessment](../../../../adapters/redb-store/src/task/decisions/assessment.rs),
  [steering](../../../../adapters/redb-store/src/task/decisions/steering.rs)
  and [pin checks](../../../../adapters/redb-store/src/task/retention/pins.rs).
  Give shared bounds, action meanings and protection changes one narrow owner
  through the existing [persistence port](../../../../crates/persistence/src/task.rs).
  Remove repeated runtime policy from storage. Preserve independent validation
  of historical bytes, references, physical holds, generations and atomic wakes.
  Inject inconsistent facts and require detection before acceptance.
* Remove the duplicate numeric conversion mapping in the schema reader.
  Check every accepted marker pair, gaps and invalid combinations. Preserve
  genuine differences in table families and planner handling. Reconcile
  [API guidance](../../../reference/public-api-policy.md) with the reader.
* Measure a supported steered copy with a large inherited permission list
  against a small copy and fresh direction at the same live width. Use the
  [growth harness](../../../../tools/evidence/src/bin/connected-tasks/growth.rs)
  and actual pre-cutover data, targeting 4,096 historical IDs. Record actual
  width, metadata and decision bytes, rows, reads, writes and restart through
  ordinary edits, revision, expiry and redirect. If ordinary edits keep copying
  the inherited set, move that cost to bounded adoption or immutable proof.
  Keep a simpler representation when measurements establish bounded ordinary
  work independent of that accumulated set. Prove missing membership refuses,
  including a revised task reusing an old ID. Never synthesize permission.

## Verify and stop

Run persistence, runtime `durable_runtime`, Control history and direction tests,
redb unit tests, `contracts`, `task_workflows`, `application_state`,
`integrity_regressions`, `daemon_schema_adoption` and daemon `storage_admin`.
Repeat [stopped-copy conversion](../../verification-evidence.md#resumable-conversion-and-activation)
including interrupted activation, full withdrawal accounts, held writers and
peer proof. Require real recovery through the new readers, a measured cost
decision and one authoritative path for each shared rule. Report any missing
fixture as an evidence gap.
