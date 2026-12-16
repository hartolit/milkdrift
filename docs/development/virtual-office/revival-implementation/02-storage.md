# 02 · Change one task without rewriting the workflow

**Proposed owner** · Persistence and runtime maintainer after [01](01-pause.md). Use its
frozen-start, pause and step facts as conversion inputs.

Use the [packet rules](README.md#rules-for-each-prompt), [implementation](../../practices/implementation.md),
[documentation](../../practices/documentation.md) and [cohesive review](../../practices/cohesive-review.md).

Trace `crates/runtime/src/tasks.rs` and its modules, `crates/persistence/src/task.rs`,
`adapters/redb-store/src/{task,artifact,admin,store,offline}`, schema and native and managed guards,
`crates/control/src/tasks/`, `apps/daemon/src/host/tasks/reads.rs` and startup. Follow uses into
backup, role change, integrity, public discovery, model admission, materialization and host proof.

Replace the online whole-record read and save port with guarded reads and one atomic change
set. Store compact headers, individual live rows, immutable versions, input history from cutover,
ordered reports, outcomes and decision facts. Index unresolved edges, open invocations, pending
admissions, claims, due/ready work, pins, expiry, summaries and actor receipts at commit.
Keep per-invocation entry and managed proofs available in the artifact transaction. Charge actual
retained and pending content once and reserve future output per unsettled obligation. Remove
lifetime output multiplication, snapshot-based worker scans, discovery decoding every document
and parallel online writers. Maintain scoped paged reads, current admission ceilings and commands.
Keep the lifetime limit in this checkpoint. Apply the migration hold below.

Implement exclusive offline conversion into a separate private destination with new markers
distinct from the project branch. Preserve source bytes. Support baseline physical 20, internal
22, task schema 3 and the 01 checkpoint. Adopt physical 19 on a copy through its existing narrow
reader. Refuse missing evidence, unsupported formats, inadequate space or ambiguous ownership.
Use bounded pages, checksums and durable progress. Compare replay bytes, IDs, grant and clock
lineage, spending, effective success/settlement predicates, queued edits, frozen starts, pending
responses, uncertainty, artifacts, installation identity, peer and managed holds. Verify all
projections before exclusive activation. Old owners stay available on failure. No rollback to
a stale source after new effects. Keep manual editing and corrections. Hold legacy automatic
responses, including future replies to pre-cutover planners, for explicit individual review.
Enrollment never releases these replies. The owner can adopt selected changes under current
checks. Only a fresh assessment may continue automatically after enrollment in 06. Preserve
the existing checked proposal path for newly created tasks in the meantime.
Do not invent historical values. Provide authorized exact lookup of old envelopes with no ability
to execute misses. Document coordinated client upgrade and unsupported branch stores.

Run redb-store task_workflows, contracts, application_state, integrity_regressions,
daemon_schema_adoption and open_faults, plus offline, runtime, control, client and host suites.
Crash each copy/commit boundary. Check old reader refusal, archive conflicts, artifact provenance,
and useful edits after conversion. Compare one waiting task after 1, 33, 257 and 481 admissions.
A 32-task batch to 513 with adequate grant and task limit must no longer spend 513 output
allowances. Stop unless each accepted fact, receipt and effect can be accounted for and the
maintained path no longer serializes all history.
