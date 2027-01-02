# 0054 — Continuous work within one daemon-owned workflow

**Accepted December 18, 2026.** Supersedes the conflicting choices in
[0051](0051-daemon-task-workflows.md). [Status](../product/status.md) distinguishes
implemented behavior from this decision.

A person can leave while work is under review and return after a change of direction.
The daemon must be able to advance useful work during that absence, account for an earlier
invocation that is still running and explain why the next decision changed. A one-off
question still needs only a task. Keep the existing scheduler, control and host boundaries.

## Why this design

A checklist is cheaper for a single question but requires someone to launch each round.
A finite planner on the current document would work for short investigations. As history
grows it rereads settled work and reserves output against past admissions. Moving to a
fresh workflow would need a second owner for cumulative spending and outstanding effects.
A project journal with disposable jobs could correlate work across objectives, at the cost
of new recovery, editing and disclosure boundaries even for one-off work. Instead, keep
one workflow, index the active work and retain evidence separately. This adds conversion,
accounting and collection costs. Reconsider them if measured work still scales with history
or if users consistently prefer restarting every round.

## Freedom to pursue the objective

The owner chooses whether to delegate continuing work. The workflow records a versioned
direction, explicitly protected requirements, authority and resource ceilings, environment,
approval boundaries and finish conditions. The owner need not anticipate the solution.
An agent can invent a technique, combine available tools in a new order, admit tasks,
revise future work, conduct experiments, evaluate results and correct failures. Check each
proposed change and actual effect against the current scope. Novelty alone requires no
approval. A permitted plan cannot grant itself access or relax a protected outcome.

Keep ordinary required tasks editable until start. A protected requirement survives removal
or replacement of a particular task. Protect its evidence contract, allowed selection rules,
inputs, dependencies, verifier and approval scope against indirect substitution. A workflow
may require evidence from a particular tool or approval by a particular actor. Bind that
decision to the actual input, verdict and evidence versions. A workflow that needs human
judgment can reserve a nondelegated approval scope. Pairing browser observations and asking
a person to judge causation are choices in one investigation. Keep domain checks in authorized
tools. The daemon checks the agreed contract. Neither human attestation nor a fixed list of
permitted strategies is universal.

A new direction carries outstanding checks forward. Changing one requires a separately
scoped, explicit amendment showing the loss and reason. Retain the earlier disposition as
superseded and revalidate dependent work. Never relabel it passed.

Control accepts a single guarded operation for each intention, via the same public path for all
actors. Ordinary editing does not imply authority to steer, amend criteria, verify, renew or
resolve effects. Check the actor, grant revision and resource intersection on admission, access,
activation, start and final entry. A delegated response is bound to the intersection of its
source authority, current grant and admitted workflow policy. It cannot obtain the submitting
person's administration powers. Keep existing grants unchanged unless explicitly replaced.

### Applying a redirect

Show the person a preview of queued changes, frozen starts, entered effects, proposed survivors,
shared resources and the remaining required evidence. Bind the acceptance to the reviewed
direction, affected task versions, evidence versions, resource claims and closure of affected
dependencies. A change to that set requires a new preview. Use an atomic workflow generation
check at commit. A race reloads and revalidates the same observations. Never replay a changed
request under the old identity.

Following only dependency edges is unsafe. A task with no edge can pursue the
same discarded premise or write the same folder. Fence all old-direction work by default.
The owner can explicitly carry forward independently justified tasks in the redirect, including
their unchanged prerequisites. Control validates their evidence, scope, source and resource
independence. A surviving started task keeps its original start plus a new permission to use its
result. An unprovable survivor waits. A new task binds the new direction. Independent work can continue without inferring intent from prose.

| At redirect commit | What happens next |
| --- | --- |
| Unfrozen old work | Hold it for prospective revision, explicit carry-forward or withdrawal. Include its consumers even if they are off page. Represent large holds by the direction guard so a partial scan cannot leak starts. |
| Frozen, no entry | The final gate tests the direction again. If superseded, release preparation with proof and settle as stopped before entry. A distinct replacement can then start. An ordinary pause instead defers the exact start. |
| Entry won the race | Preserve the entered invocation, ask for cancellation where requested and permitted, retain claims and spending. Fence subsequent locally mediated steps. Independent tasks may run within free slots and disjoint resources. |
| Old suggestion arrives | Record its basis and conflict. Do not repair it with its old instructions. A new assessment sees the current directive, the relevant dissent and permitted evidence. |
| Old observation arrives | Reconcile the effect by exact identity. Make its evidence available under the old direction. Reuse needs an explicit current decision checking compatibility. It cannot reopen old consumers or satisfy changed checks on its own. |

If the person chooses **Pause**, fence all new starts, activations, automatic changes and new
locally mediated model and tool entries. Keep reporting, accounting, authorized future edits and cancellation available.
Record an independent pause identity. An input, a model reply or clearing a diagnostic cannot
consume it. Resume names that exact pause, rechecks present blockers and releases no other hold.
A stop ends further planning, withdraws unstarted work with reasons and requests cancellation
of outstanding work. Show “stopping, proof needed” while an effect is unresolved.

### Bounded reconsideration

A relevant new result, review, failed check, owner edit or explicit resume marks affected checks
for assessment. Coalesce by workflow, direction, check and evidence version. At most one assessment
is pending or running per such check at a time. Remember a newer change for the next turn. When
several checks share a dependency, the same source fact can wake them without duplicating a
measurement. A system-generated assessment uses the normal authorized task admission path and a
durable trigger identity. The runtime can select an already authorized deterministic next step.
An external reviewer can propose a disposition with reasons, cited evidence and a typed batch.
Prose alone has no effect.

Control verifies the proposal against the current direction and the exact observed read and
write sets, including missing values, method and capability generations, dependencies and claims.
Derive these from the scoped context and changes on the daemon. A newer unrelated report can
survive revalidation. Changed relevant facts supersede the proposal. Store source, dissent,
decision and reason, trigger consumption, aliases, resulting edits and receipt atomically.
A lost reply returns that result. A model response alone cannot consume a trigger twice.

| Evidence and authority | Permitted decision |
| --- | --- |
| Unsupported criticism, current plan still valid | Record the objection and reason to preserve the plan. Let previously authorized work continue. With no pending work or new evidence, wait. |
| Missing evidence or competing explanations | Develop and run a permitted investigation. Otherwise ask for a named input or authority. |
| Failed task with settled effect and an allowed repair | Add a linked correction. Require compatible success and explicit adoption for named future bindings. Preserve failure, sibling success requirements and verifier independence. |
| Malformed proposal with unchanged premise | Offer bounded format feedback using current authorized sources. A stale direction, denial or capacity refusal cannot become format feedback. |
| Conflicting evidence, uncertain effect, material change or repeated lack of progress | Block dependent work and ask for evidence, an owner decision or reconciliation. Stop when the policy says to stop. No silent widening of tools, spend or success. |
| All checks satisfied | Verify current evidence, required approvals, completion intent, no outstanding dependencies, open assessment, applicable holds or unresolved effects. Append completion. Otherwise expose what still prevents it. |

Track consumption of each assessment, repair, failed proposal and external entry. Normalize
step identity by check, operation, input digests, configuration and outstanding evidence gap.
Renaming or reshuffling work cannot clear a streak. Only a validated missing observation, newly
satisfied check or authorized substantive decision advances the evidence state. A second artifact
with cosmetic differences is insufficient. If semantic novelty is uncertain, count no progress.
At the configured finite consecutive limit wait for a person. A separate cumulative round ceiling
survives new IDs, genuine progress, edits and restart. This bounds even a reviewer that invents
new wording forever. It does not establish that the authorized next step is useful.

### Delegating one check

The owner separately authorizes [ongoing assessment](../reference/control-api.md#ongoing-assessment).
Enrollment alone leaves decisions manual. Each reviewer uses a normal task
and a frozen, scoped manifest. The daemon binds a single outstanding source
and coalesces newer evidence. It commits the disposition, any admitted work
and the receipt together. An invalid reply closes that source with a recorded
refusal. It cannot consume another reviewer's authorization.

Commissioning a reader delegates the accepted definition. If the owner
replaces it, the old review loses the implicit right to see its output or
revise the replacement. The owner can still select that task explicitly.
The verifier and the dissent cited in a redirect remain explicit evidence
when renewing the review. An unresolved earlier delegation must wait if
its records cannot establish who commissioned the revision.

An amendment that retires results and introduces others at the same time
is a replacement, even when both names and verdicts change. Preserve the
largest round count among the retired results as a minimum for each new
or returning result. Keep exact survivors separate. The owner can declare
independence by adding a check in its own amendment before removing another.
This conservative rule may require a higher limit for an ambiguous change.
It prevents regrouping edits from refunding rounds or transferring grants.

The current implementation treats a matching positive verifier result or a
substantive change of direction or criteria as progress. It counts even a
useful-looking intermediate trace against the consecutive limit. This can
ask a person to intervene early when an investigation has no machine-checkable
verdict. It keeps novelty judgments out of prose and prevents an unlimited
series of renamed operations. Owners can still direct a new strategy themselves.

## What the clients should expose

Keep the answer and follow-up first for ordinary work. For ongoing work lead with the current
direction, changes since a selected point, evidence for and against, tasks underway, what is
blocked and the smallest decision needed. Derive this scoped page from accepted facts with
stable source links, remaining allowances, restricted or expired labels where authorized and
a continuation when truncated. Offer a decision preview showing which work continues, stops
or may still have effects. The list, optional canvas, CLI and accessible keyboard/touch actions
use the same commands and consequences. Control 3.15 returns the eligible output name
on the authorized result. The CLI and browser bind that publication directly so
an ambiguous answer cannot become an implicit choice in one client.

[Manual steering](../reference/control-api.md#manual-steering) in Control 3.16
binds preview and acceptance to the same decision and actor grant. A person
chooses the operations and permitted effects at enrollment. Carry-forward
requires proof of independence. The current reader conservatively refuses
tasks with path claims, tools or write permission. A check names a verifier
and exact positive publication. The runtime keeps its transitive inputs
fixed. Control rechecks the original approver's grant at finish.

Keep session identity pins, memory-only credentials and unsent drafts. Warn before losing a draft.
Offer bounded actor-scoped recent acceptances to recover a missing reply on another device. A title
match alone cannot authorize resubmission. Use versioned snapshots, scoped expiring cursors and
coalesced invalidations with an explicit resync on gaps. One in-flight refresh per selection with
one pending rerun prevents a burst from starving the display. Discard superseded replies, clear
revoked data and fetch only changed pages. No client timer decides whether work proceeds.

## One transition, bounded reads

Replace the giant snapshot with a small workflow header, indexed live tasks and bindings, separate
immutable definition versions, starts, ordered reports, results and decision records. Index by
workflow and stable identity, with secondary keys for unsatisfied edges, ready work, pending
decisions, due times, open attempts, protected references, expiry and recent authorized discovery.
Keep entry and managed selection proofs addressable by invocation within artifact and host
transactions. Store large content once through the existing artifact owner. Keep its references,
sizes and provenance in these records. The header carries versions, direction pointer, counters,
finish intent and compact outstanding totals. Derive displays from those facts.

The dispatch presented to a worker includes an authorization decision. Final entry
evaluates authority again. Retain the preparation and entry decisions separately so
the new decision cannot erase the old one. A converted start may carry only the
final decision. Its selection decision cannot prove which earlier checks ran.

Keep the readiness predicates in runtime. A queued task can require a successful
producer and separately accept another producer's failure. A supplied name can
become absent again after a replacement. Index both the outstanding producer
checks and the required supplied names. An edit that leaves the same number
of tasks and reserved bytes can still change which task may run. Bind the
projection to the workflow and its decision generation, and check the selected
rows again before entry. The guarded write must retain obligations outside
the selection and charge each open clock once.

Use bounded reads of the addressed rows and their versions. Under the runtime transition guard
revalidate the read set, including absence, and commit changes with a generation check. Crash
before commit leaves the old state. Crash afterward exposes the full new state and exact receipt.
Checking cycles or a redirect can require traversal of the active set. Limit vertices, edges,
bytes and inspected references before accepting additions. Settled producers expose terminal
facts directly. They cannot acquire new predecessors. Do not traverse their entire ancestry at
each admission. Stopping a task before entry can leave a path back to a
queued predecessor. Follow reverse links from edited definitions to rule
out that path before skipping a settled producer's earlier dependencies.
Keep the failure count even when the last obligation in its lineage
settles. A later correction can reopen the same account. A historical
reference with no retained proof refuses.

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

For peer work, physical format 43 stores the binding alongside the frozen start. The
daemon can therefore look up an accepted request after losing the reply and restarting.
It makes at most three scheduled checks per operation. An operator with both the workflow
and peer in scope can request another observation through Control 3.17. Conflicts park
recovery for independent review. An older unbound start has no trustworthy query target.
Keep its hold even if a person supplies independent evidence for a new planning decision.
Neither that decision nor a lookup miss proves physical cleanup.

### A pause inside an invocation

The [model loop](../../crates/capability-host/src/model_loop.rs) checks stop and authority.
Require a runtime decision through the existing execution boundary for **each** locally
mediated provider turn, file or process call. Serialize that decision with pause and redirect.
Check the current basis and persist the step identity, exact selection, input digest and charge
against the parent's reserved envelope before releasing the guard and calling out. Do not charge
the same maximum twice. Preserve the accepted reservation and each prior step
when appending another entry. A later edit cannot supply a missing account for
an earlier call. Reserve space for these bounded steps before the parent starts. A lost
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
Fix a workspace ceiling independently of the workflow task count. The first
start or upload establishes it. A later policy change must preserve the
workspace of an earlier publication and every open attempt. Check outstanding
record counts as well as bytes before promising space to new work.
Charge all retained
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

The storage manager must already be authorized to inspect the shared
balances and change daemon configuration. A separate increase operation
binds the actor, installation, observed storage generation, extra amounts
and reason. Reserve one entry and 8,192 bytes for its successor. At the
[administrative maximums](../operations/daemon.md#increase-retained-storage),
continued writes can depend on releasing eligible detail. If the exact
receipt account reaches its maximum, new work can remain blocked.

Replacing task detail advances the storage generation so a stale reader
must select again. It cannot change the last authoring decision, last
work time or charges. Preserve the task ID, outcome and original entry
evidence. A delayed cleanup acknowledgement must still name that exact
attempt and invocation. Keep the detail if any remaining owner needs it
or if the compact evidence cannot fit.

## Adoption and removal

Follow the [unreleased API policy](../reference/public-api-policy.md). Choose a coordinated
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

Bind a conversion to the stopped files and a single private destination.
Recreate a reference reader from the source on each retry. This costs a
database copy but keeps the original evidence available after some workflow
rows have been replaced. Seal the predicted tables before the format commit
so the final check can survive loss of that commit's reply. Activation first
publishes a permanent source guard naming the chosen generation. Both roots
may therefore be fenced after interruption. Recovery can finish the same
handover without authorizing a second installation.

Old clients need upgrading. An exact older request can be recovered by key and replayed through
a scoped recovery operation carrying its original version and bytes. It can only look up a prior
acceptance, never execute a missing old request. Preserve this distinction in the old-client guide.
Older result detail can expire after the operator enables retention with a preview of protected
and eligible content. Earlier browser drafts have no migration. Require deliberate operator cutover.

## Inputs and reusable work

Record every supplied value in the same commit as its request. An edit that binds a name
twice must retain the first binding even though no start can observe it between changes.
Use the workflow generation and the ordinal among bindings to distinguish them. Creation
uses name order because its inputs form a map. The latest address per name suffices for
future starts. Earlier values remain charged and available for integrity checks without
reconstructing them on every edit. A frozen start keeps the bytes it actually selected.

The [input row cutover](../reference/versions.md) also accepts the preceding addressed
store on a guarded offline copy. Mark its current values as observed at conversion. Even
when a receipt contains similar text, it cannot establish a missing sequence of replacements.
Refuse conversion when the observed map cannot fit the destination's name or content bounds.
Preserve the old generation for use with its original owner.

Keep one generic task. Instructions can be written before their inputs exist. A named input
can select supplied text, a captured file, an exact published output, a declared future output
or a settled outcome. A required missing value waits. Empty text and explicit absence differ.
Each edge states its predicate independently. An ordering edge carries no value. A required
successful output remains required beside an optional or settled binding from the same producer.
Check cycles, accepted producer contracts, publication, type, size and permission before use.
Pin selected sources and freeze resolved values at start. Refuse an unavailable historical source
without guessing a newer substitute.

For repeated investigations save **Compare delivery**. It accepts a report and a fixture choice,
calls a reusable calibration procedure, starts a pair of measurement tasks and passes their
named outputs to a reviewer. One rule can be a named instruction fragment such as “report clock
error” applied to an ordinary task. A rule requiring verification is a check on the workflow.
Pasting that text into the reviewer prompt cannot enforce it. For a one-off instruction prefer
a project Markdown file. Save a method when multiple users or queued uses need a later owner
correction or repeated wiring.

- The daemon stores a versioned template with typed parameters, ordinary task definitions,
  local names, nested references and named exports. Check save authority separately from use.
  A consumer cannot mutate shared content. Users can inspect the current content and affected
  queued uses. An authorized update creates a new generation. Protect references from queued
  uses and saved parents against deletion. Refuse cycles and report incompatible queued uses
  without rebinding them.
- Queue a use by stable ID with bindings, expected interface, purpose, permitted capability and
  effect envelope and explicit activation prerequisites. The use waits until those prerequisites
  and required entry parameters are available. Child-specific late inputs may remain open.
  A preview shows the present version and warns that activation uses current content. Activation
  competes with pause, redirect and edit under the workflow and template generation guards.
- At activation resolve the latest permitted root and nested definitions in one consistent
  snapshot. Recheck access, interfaces, defaults, project selection, cycles, permitted effects,
  protected checks, budgets and source pins. Start with depth 8, 256 visited references, 1 MiB
  combined content and 32 resulting tasks per activation to fit the ordinary batch. Check each
  bound while traversing. Reject hidden side effects, new permissions, recursion and partial
  expansion. If the interface changed, show which parameter to rebind, replace or withdraw.
  If a generation races, retry a bounded fresh resolution before any acceptance or wait for review.
- Use one deterministic activation identity per queued use. Commit the selected versions, content
  digests and immutable source snapshot, local alias map, exports, dependency rewrites, new tasks,
  charges and receipt together. A lost response or restart finds that acceptance before fetching
  current templates. The group has no scheduler, budget or authority. Downstream work waits on
  real child predicates. A later top-level use resolves again.
- Editing a copied unstarted task appends a local version and revalidates every affected export,
  check and future consumer. Keep original provenance and all prior accepted versions. A failed
  child requires real repair or a decision. A label such as “method complete” can never satisfy a
  failed check. Retain the snapshot as long as protected work needs it. Cross-daemon template
  distribution and a shared service are unnecessary here. Future sharing would require an explicit
  authorized copy with fresh local references and no grants or secrets.

The [local method contract](../reference/control-api.md#shared-methods) fixes
the effect envelope at preview. Requiring another review when a task changes
its input wiring, operation, tool, access or project selection costs flexibility
but keeps the consumer in control. Wording remains editable until activation.
The daemon rechecks the consumer and the workflow execution grant separately.
Retention can release the shared snapshot after its last inspectable member
is collected. The compact activation receipt still identifies the accepted
producers without consulting the current library.

## Project files and tools

One daemon owns the workflow. A text investigation can start without a folder. For continuing
work a project optionally registers a named existing permitted folder on that daemon and guarded
default execution settings. Group unassociated work visibly. An explicit association changes
organization and defaults for new work. It cannot change a queued selection or confer access.
Keep captured client text distinct from native paths. The owner can create folders outside
Milkdrift with ordinary tools. Defer in-product directory creation and its extra uncertain
filesystem operation until attaching a prepared folder proves inadequate.

Require actor-filtered discovery, explicit access, stable canonical directory identity and alias
checks including protected operator roots. Check before preparation and entry. A moved or replaced
root blocks. Unregister only unused registrations and preserve files. Distinguish inherit from
explicit empty tool access. On submission bind the reviewed project generation, effective access,
location and configured capability. Text edits preserve them. Recheck current permissions when
using them. A process with incompatible configured cwd refuses. Host processes capable of mutation
require writer claims even if the model lacks a write-file tool. Claims coordinate declared
Milkdrift work. They cannot exclude a person's editor or make a trusted process read-only.

Store association separately from task definitions. This lets a person group existing
work without changing a receipt or a queued start. Guard the association and current
settings in the task transaction. For a trusted host process, reserve its configured
writer paths separately from the model's file permissions. Combining the two would
let a file reader inherit a process's broader access.

Use the same canonical native claims across workflows and local environments. Another writer
or overlapping reader waits for a writer, including an uncertain one. Parallel alternatives can
use separately prepared worktrees. Never manage branches or merge files implicitly. A selected
external model can use permitted tools on the workflow daemon. Model location alone never grants
file access. If a workflow requires read-only operations, refuse a process that cannot enforce this restriction.

Let a project owner offer a particular model revision for file inspections.
An independent read-only task can return a finding without sending its tool
history to the next model. Routing every call through another model would add
a second decision and another data destination even for a fixed command.
Keep inspections optional and show their host folder and model before start.
The existing grant covers both models. An inspection cannot inherit the
project's process access or satisfy a required final check.

Carry the choice in the reviewed project settings. Omit it when off so
existing commands still compare exactly. Require matching clients and daemon
for [Control 3.26](../reference/versions.md). Older readers refuse the new
field. A model change needs a new review before another inspection can use it.

Keep existing Podman owned-volume operation separate. For project-backed tools select a distinct
rootless attachment mode with a pinned source, matching access and verified working directory
at `/project`. Inspect actual mounts, mappings, propagation, generation, lifetime and cleanup.
No recursive ownership change, automatic relabel, engine socket or privileged fallback. Preserve
the installation's independent holds and owned volume. Missing platform evidence disables this
mode. A worker exit or lost client is insufficient evidence to delete or replace user files.
Keep generic lifecycle administration outside bounded task execution.

Use operator-configured authenticated host connections, exact catalog generations and scoped
delegation. Choose a remote location explicitly, using an authorized remote folder or verified
bounded artifact transfer. No local folder appears on another host by implication. Keep remote
credentials and installation administration there. Connection loss preserves the
[operation and proof obligations](#sleeping-waking-and-restart). Do not build a
host-management UI, a proxy, remote workflow ownership or a network overlay for this journey.
