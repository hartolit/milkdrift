# Keeping a decision recoverable as history grows

Proposed mechanics for the [decision](decision.md). The cost to avoid is loading every earlier
task to decide whether C may start. A working set is the unfinished work plus the bounded facts
needed for its next decisions. Its members stay in one workflow even as completed detail ages out.

## Who can change what?

| Fact | Sole semantic owner and commit boundary |
| --- | --- |
| Valid definitions, input predicates, output contracts, method shapes and finite limit types | Blueprint validates immutable values. Control resolves aliases, references and defaults for a concrete admission. |
| Grants, scope, validity and revocation | Authority evaluates exact current claims. Neither settings nor a retained receipt confers permission. |
| Which operation an actor may request, including a delegated response | Control authenticates the operation through daemon-supplied identity, checks authority, basis and sources and submits the same guarded mutation. |
| Workflow identity, direction, holds, requirements, decisions, accepted definitions, trigger consumption, starts, entry, reports, outcomes and cumulative accounts | Runtime alone decides each transition under the workflow guard. One commit also records affected references, charges, reservations, ready work and command result. |
| Durable bytes, exact actor-key lookup, indexes, capacity and collection cursor | Persistence defines the ports. redb commits the runtime's change set atomically with accounting and receipts. It enforces uniqueness and consistency without inferring readiness. |
| Project and method records | Separate daemon command modules under the owner queue manage their generations, content and access through control. The workflow owns the accepted selection or expansion. |
| Invocation permit, materialization, tool steps, local claims and physical release | Capability host and its existing native and managed owners. Adapters supply external observations. The serving host owns its independent acceptance and evidence. |
| Public commands, pages, disclosure and transport | Rust protocol owns encoding. Daemon reads project authorized facts. CLI and Svelte own presentation, pending requests and drafts only. |

No second scheduler, event replay engine, project-wide master plan or universal invocation ledger.
A summary or index must be checkable against its owning rows. A failed integrity check blocks
new entry and exposes recovery diagnostics. Rebuilding an index cannot invent execution evidence.

## One transition, bounded reads

Replace the giant snapshot with a small workflow header, indexed live tasks and bindings, separate
immutable definition versions, starts, ordered reports, results and decision records. Index by
workflow and stable identity, with secondary keys for unsatisfied edges, ready work, pending
decisions, due times, open attempts, protected references, expiry and recent authorized discovery.
Keep entry and managed selection proofs addressable by invocation within artifact and host
transactions. Store large content once through the existing artifact owner. Keep its references,
sizes and provenance in these records. The header carries versions, direction pointer, counters,
finish intent and compact outstanding totals. Derive displays from those facts.

Use bounded reads of the addressed rows and their versions. Under the runtime transition guard
revalidate the read set, including absence, and commit changes with a generation check. Crash
before commit leaves the old state. Crash afterward exposes the full new state and exact receipt.
Checking cycles or a redirect can require traversal of the active set. Limit vertices, edges,
bytes and inspected references before accepting additions. Settled producers expose terminal
facts directly. They cannot acquire new predecessors. Do not traverse their entire ancestry at
each admission. A historical reference with no retained proof refuses.

Start with at most 4,096 live tasks per workflow, 32 public changes per batch, 200 rows per
scheduling slice and the existing stricter byte, dispatch and concurrency limits. Separate the
live bound from a checked, wider lifetime count. Set explicit configured ceilings for active
bytes, edges, checks, in-flight reservations and total ready/backlog rows across workflows.
Reserve all index and terminal growth for accepted work. Refuse an oversized closure as a whole
with a narrower selection suggestion. Bound reads by rows **and** bytes, including decoding.
High fan-out settlement writes a durable continuation over a stable edge range. Process it in
fair slices. A successor must recheck actual predicates before entry. A missing wake can delay
work but cannot create permission. Use a generation guard to restart or skip obsolete slices.

## Sleeping, waking and restart

On an accepted edit, input, result, relevant grant change, resource release, assessment or timer,
write the affected ready, blocked or due keys in the same transaction. Notify the daemon after
commit. Its existing owner waits for requests, a coalesced wake or the nearest due deadline.
Use a bounded indexed sweep for lost wakes at startup and a slow safety interval. No full-history
poll on idle. Rotate across workflows and then oldest eligible work within a workflow. Limit
work per turn and yield to reads and mandatory controls. Recheck all dependencies, direction,
claims, current grants, concurrency and budgets on selection and again at relevant entry gates.
For a busy resource, wait on release with a bounded delayed retry and a finite expiry that asks
for help. Keep one wake per reason. A full in-memory notification queue leaves the durable key.

Recovery first restores the clock watermark, occupied slots, claims and accounts from open rows.
Validate indexes and resume interrupted commits, pending responses and activation receipts before
dependent starts. Fence affected work until checked. Allow unrelated validated work to progress.
Treat a missing worker as a reason to inspect the exact dispatch.

- Unentered with exclusive non-entry proof can be deferred while paused or contended. Drop prepared
  handles before releasing claims, retain the frozen input, selection, start time and invocation,
  and free the worker slot. Recheck the exact generation, lease and authority on retry. Expiry or
  revocation ends or blocks that start explicitly. Never silently replace the executor.
- Entered, ambiguously handed off or lacking proof of cleanup stays uncertain. Preserve its time,
  capacity, writer and installation holds. An acknowledged stop proves only a request. Missing
  terminal evidence forbids a new effect under a fresh identity.
- Before staging inputs or submitting remotely, persist the exact target identity, generation,
  request digest including the original deadline, originating dispatch and stable peer request key.
  Bind this fact through the runtime reporter before the adapter can proceed. Recover with the
  existing authenticated peer lookup by key even if no execution ID came back. Check its digest,
  then read contiguous observations or the archived summary. Never send an execute request to
  discover whether it ran. A negative lookup can race an in-flight submission. Absent conclusive
  proof, an unreachable, expired, missing, mismatched or unknown record stays uncertain.
- A late proof goes through a scoped reconcile command. Verify host identity, invocation, generation,
  request, sequence, terminal status, artifact bytes and digests against the saved operation.
  Accept exact repeats once. Reject contradictions and retain a bounded dispute for inspection.
  Append the resolution beside any earlier uncertainty. Derive the effective outcome without
  overwriting the old terminal report. Host physical release still needs its own proof. An
  authorized operator can record verified out-of-band evidence or abandon further work with
  unresolved holds visible. Merely declaring success cannot release them. Terminal proof may
  close an account even when the result bytes have expired. Missing bytes cannot satisfy an input.

For M, verifying a late read stops its clock and preserves the old measurement. For C, restarting
before entry recovers the exact client trace if still permitted. Neither decision waits for a new
browser session. A conflicting writer never benefits from M's apparent absence.

### A pause inside an invocation

The current [model loop](../../../../crates/capability-host/src/model_loop.rs) checks stop and
authority. Add a runtime decision through the existing execution boundary for **each** locally
mediated provider turn, file or process call. Serialize that decision with pause and redirect.
Check the current basis and persist the step identity, exact selection, input digest and charge
against the parent's reserved envelope before releasing the guard and calling out. Do not charge
the same maximum twice. Reserve space for these bounded steps before the parent starts. A lost
commit reply needs lookup. A committed step may still run and missing proof keeps it uncertain.
If the pause wins, refuse the step and end the partial conversation with its evidence when safe.
Never redispatch a partially entered loop as a pristine start. Resume may authorize a linked new
attempt after settlement. An opaque remote operation is one entered effect. The origin cannot
fence internal steps there. Exclude such operations when step-level intervention is required.

## Four distinct limits

1. **Active planning.** Keep open checks, current tasks, unsatisfied bindings, pending decisions,
   reservations, unresolved effects and necessary compact lineage totals. Move settled detail out
   of active scans immediately. Keep stable IDs, evidence links and last decision available. When
   a large unresolved frontier fills the window, expose the blocking owners and refuse additions.
   Never age it away. Activity can continue as earlier obligations settle.
2. **Participant context.** Freeze an authorized manifest per start. Include the current directive
   and protected constraints relevant to the task, selected inputs, scoped dissent and precise
   evidence links. Record versions, digests, omissions and byte counts. Exclude unrelated branches,
   hidden sources, model-private reasoning and inferred transcripts. If required material cannot
   fit, block and ask for narrowing. Optional omissions are explicit. A summary is a new attributed
   artifact and cannot replace a required observation.
3. **Retention.** Use a configurable completed-detail period, initially 30 days from settlement,
   and separate byte ceilings. Keep compact decision references for open checks. Track pins on
   creation and release in the owning transaction. Roots include active dependencies, frozen
   context, method uses and snapshots, review evidence, in-flight reads/transfers, pending
   publications, receipts requiring bytes, unresolved operations and independent host protections.
   Follow transitive references. Keep edges acyclic by using immutable versions and older evidence
   references. Process releases with bounded durable cursors. Recheck generation and zero references
   at deletion, refusing new pins on a collected object. With unknown reachability retain and
   report pressure. Expire content only after all owners release it. Record bounded expiration
   ranges, cutoffs and reasons. A lookup can say “outside retained history” without claiming a
   specific unknown ID once existed. Never collect project files, live installations or current
   method definitions as result history.
4. **Spending.** Separate retained space, cumulative admissions and rounds, live concurrency,
   measured usage and committed entry maxima. Charge admissions even after removal. Preserve
   current conservative charges for invocations, nested calls, units, artifact allowance and cost
   in one currency. Sum elapsed time across simultaneous and uncertain attempts using the durable
   clock. Release only proved unused live reservations. Neither an expired file nor a new window
   refunds spent allowance. Unknown required cost bounds refuse before entry.

Reserve future output space per unsettled obligation against real pending and committed bytes
without double charging. Preserve per-invocation output and mandatory settlement headroom.
No multiplication of lifetime admissions into a live workspace budget. Charge all retained
state including backlog, pin indexes, decision data and compact summaries. Enforce administrative
maximums checked for overflow. Expose which limit actually bound the decision.

A separately authorized, versioned renewal adds a finite tranche to the same workflow under an
explicit total ceiling. Record old totals, delta, reason, actor, currency and receipt. Preserve
spent, failures and open obligations. A repeated request adds nothing. Refuse a changed key reuse,
stale account, mixed currency, arithmetic overflow or excess. A workflow policy increase within
the original grant cannot exceed its remaining authority. If more is needed, require an independently
issued grant and explicit prospective binding for new starts, checked against remaining aggregate
ceilings. Keep old frozen authority and reservations. Do not sum old and new permissions. Resume
remains separate. A model cannot renew itself or reset a stalled assessment by renaming it.

Retain exact canonical requests and compact original results for the store generation in a separate
bounded receipt account. Index by actor and key, compare exact bytes including original destination
and omissions before evaluating today's defaults. Recheck disclosure. Archival may move bytes
but must preserve equality and conflict. A receipt can contain submitted text after display expiry.
Publish no promise of erasure or infinite writes. Keep the existing 256 MiB and 100,000-entry
defaults until measured otherwise. Reserve one bounded action slot per outstanding mandatory
control, settlement, revocation and reconciliation target and a capacity-management slot. Bind
the first authorized actor and result, with fresh slots reserved before accepting further effects.
When full, preserve reads, exact replay and reserved controls. Refuse new work until an authorized
capacity increase reserves its own successor slot or eligible bytes are reclaimed. Never rotate
a store automatically to forget keys.

## Adoption and removal

Follow the [unreleased API policy](../../../reference/public-api-policy.md). Choose a coordinated
protocol upgrade with exact version refusal. Update daemon, Rust client, CLI including JSON,
generated Svelte DTOs, independent client examples, configuration readers, fixtures, offline
integrity, backup and evidence tools together at each affected checkpoint. Use distinct new
schema markers beyond the inspected branch formats. Preserve stable installation identity, pins,
actor identities and unchanged grant digests. Add explicit scoped operations without silently
expanding existing presets. Keep peer 1.6 lookup and observation. Incompatible peers cannot take
new dependent work.

Use one explicit offline conversion from the currently supported task store, with the old daemon
quiesced and the source preserved. Accept physical 20 with internal 22 and task schema 3. For
physical 19 use its existing narrow metadata adoption on an isolated copy first. Refuse branch
stores, malformed data, older graphs and unknown versions untouched. No simultaneous owners of
the same installation. Verify capacity and authority dependencies before cutover. Convert bounded
pages into a separate private destination with a durable cursor and per-page checksums. Decode
each legacy document under its existing bound. Preserve exact request/result bytes, IDs, accepted
versions, effective dependency predicates, all starts, outcomes, pending model links, balances,
clock, artifacts, claims, peer and managed state. Recompute indexes and compare counts, digests,
replay and conflict, active holds and projected readiness before marking the destination usable.

Keep legacy finish intent and wait state. Do not invent protected checks, missing earlier input
versions or a direction. Existing work keeps its guarded future editing and correction rights.
All pending automatic changes and subsequent responses from pre-upgrade planners wait for
explicit review, including a planner already frozen when the daemon upgrades. Preserve the
response. An owner may adopt selected changes through current checks. New unattended work
requires explicit opt-in and a fresh assessment with a current basis. This loses the former
automatic continuation of legacy proposals.
Expose frozen unentered attempts to the recovery gate and entered attempts to reconciliation.
When a source, host identity or active budget cannot be verified, keep the old owner and refuse
cutover. Operators must complete or reconcile that work there. An interrupted copy is never served.
Rollback to the source is safe only before the new owner accepts work or effects. Afterward use
forward recovery. Retire the online snapshot writer and full-scan consumers together. Keep the
bounded old reader only at the offline conversion boundary.

Old clients need upgrading. An exact older request can be recovered by key and replayed through
a scoped recovery operation carrying its original version and bytes. It can only look up a prior
acceptance, never execute a missing old request. Preserve this distinction in the old-client guide.
Older result detail can expire after the operator enables retention with a preview of protected
and eligible content. Earlier browser drafts have no migration. No migration of live data, new
permissions, or upgrade of existing installations occurs in this planning sprint.
