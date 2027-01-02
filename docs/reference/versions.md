# Current contract versions

Owning constants, strict readers and golden fixtures define these versions. Unsupported versions
are refused except for the narrowly supported physical store adoption described below; it does
not revive graph readers or convert historical workflows. Task
definitions are covered by the control protocol; workflow snapshots also carry the runtime document
version and redb format below.

| Contract or durable family | Version | Read behavior |
| --- | --- | --- |
| Capability descriptor / resolved snapshot | 1 / 3 | Exact owning reader; incompatible input refused. |
| Invocation request | 3 | Exact owning reader; incompatible input refused. |
| Model document / endpoint profile | 1 / 2 | Requests require the fresh marker and accept text or image message parts. Use named inputs for captured text and prior answers. Profiles cannot advertise generic files or provider sessions. |
| Authority grant / authorization decision | 5 / 3 | Earlier operation selectors keep their exact claims and digest. New managed bootstrap grants use revision 3. |
| Administrative integrity cursor | 11 | Checks ownership of task records, invocation proofs, workflow decisions, dependencies, timestamps, supplied artifact links, expiry queue entries and both storage and retention approvals. A position can occupy 1,062 bytes to accommodate the longest stored receipt key. Restart older scans from the beginning. |
| Peer hot record / compact tombstone | 5 / 3 | Exact owning reader; incompatible input refused. |
| Redb internal document format / physical schema | 49 / 49 | Binds inherited permission to the accepted definition, compares operations across checks and keeps review spending with the requirement. |
| Runtime task workflow document | 8 | Manual documents at 7 stay readable. Only offline conversion reads versions 3 through 6. |
| Local-process profile / host materialization | 2 / 1 | Exact owning reader; incompatible input refused. |
| Daemon configuration | 14 | Existing version-14 files remain valid; optional `name` seeds absent metadata and defaults to `Milkdrift`. |
| CLI JSON output | 2 | Exact owning reader; incompatible input refused. |
| Managed resource request / inventory | 3 | Editing transfers have no reader. A held editor keeps the full mutation set and the literal null parent. |
| External control / authenticated cursor | 3.26 / 2 | Exact negotiation. Earlier workflow request formats are available only for receipt comparison. |
| Peer protocol and catalog messages | 1.6 | Exact owning reader; incompatible input refused. |

The daemon refuses earlier formats, including project branch stores. The offline staging
reader accepts physical 19 or 20 with internal format 22, physical 25 through 48 with
the matching internal format.
It locks the stopped source,
copies a bounded inventory to a new private destination and checks file digests. Only on
the guarded copy of physical 19 does one transaction add both daemon metadata tables and
advance the marker to 20. Interruption on either side of that transaction leaves the
source intact. The copy still requires conversion and verification before it can serve.
Staging does not activate a new owner. The [offline task check](../operations/daemon.md)
understands task documents 3 and 4 and verifies their different step reservations.
For physical 25 it checks task document 5 against the task rows and original activity.
It preserves the task content except for marking planners for individual review. The projected
header excludes automatic assessment of these replies. All three readers take the
current supplied map as an observation at cutover.
They cannot recover earlier replacements or their acceptance times.
Physical 26 already has task document 6, input history and planner review flags. For sources
from 26 through 43 the check preserves past holds and marks open planners for review.
It preserves superseded values and compares input rows and
invocation proofs byte for byte. It separates the evidence in each task without changing
the task's last update generation. A start that already entered can lack a separate
preparation decision. The check retains the entry decision without inventing the earlier one.
Physical 27 already stores definitions, starts, decisions, reports and results separately.
The check preserves these facts, adding only planner holds and exact
inherited permissions where applicable. Physical 28 also has a work index. It must
agree with the copied tasks and current inputs. Runtime builds the index for
earlier sources. It checks the projection again after reopening the copy.
Through physical 28 the copy has to include every settled dispatch with a frozen
start in the release index. Restart retries the idempotent release using the saved
attempt and invocation. Physical 29 already records successful cleanup. Its index
survives unchanged so a restart only retries outstanding releases.

The copy records controls and model decisions as observed at cutover. It cannot
reconstruct earlier pauses, waits or reviews. Existing model acceptances still
have to match their original command receipts. Physical 30 already records such
decisions separately. Its history and source links pass through unchanged.

The destination indexes references in tasks and input bindings, including
superseded uploads. It reserves index space for future captures, publications
and terminal outputs and refuses conversion if these do not fit. Neither the
settlement time nor the dispatch lease permits deleting any stored evidence.
Physical 31 already records the links and their reservations. The check keeps
both. It compares all entered invocations and managed selections with the
frozen dispatches before removing closed entries from the workflow. Each
proof keeps its key and bytes. A closed proof confers no output credit.
Physical 32 through 43 already keep closed proofs outside the workflow. The check
reconstructs the earlier entry list from those proofs on the private copy.
For physical 28 through 43 it reproduces the original work index before
building the new correction counts from all tasks. Reopening the converted
copy checks those counts against the same evidence.
The check writes current rows and markers on a disposable copy under an execution guard.
It compares the reopened copy against the staged generation for all shared tables
except the converted workflows, their projection digests, headers, the global balance,
its active charge check and the two format keys.
Across physical 26 through 33 only the document version changes in each header.
These and earlier sources start account revision 1 with the saved task, batch and
elapsed time limits. Physical 34 through 43 already have a workflow account. Its revision,
approved totals and binding to the owner's grant carry forward unchanged.
Missing or invalid limits refuse conversion. Older decisions and receipts
retain their exact bytes.

Physical 35 adds an ordered wake index and the global count of open starts.
The converter charges the new keys against history space and checks each
workflow against its copied task rows and pending releases. Earlier headers
have no retry or deadline times. A conservative first check covers queued
work and open clocks. Later commits record the next useful times and retain
the ready order and resource wait of each affected task.

Physical 36 keeps earlier retry times and release acknowledgments. It checks
the old balances before reserving room for new control receipts, changing
diagnostics and clock advances. An existing stop owner keeps the original
key. New owners bind the exact actor and request key to a stop or proposal
dismissal. Offline inspection checks the projected task rows and counters
separately. It leaves no converted installation. After an interruption use fresh scratch and run again.

Physical 37 adds the charge for each live task to the work index.
The workflow total shares the index digest. The store combines these
totals and the executor releases still awaiting confirmation. Adoption
checks the source format before reconstructing these charges. Physical
36 already includes the reservations for controls and counters even on
a workflow that has yet to record exact wake times. Conversion carries
that credit forward once. An interrupted copy must still fit before
publication.

Physical 38 keeps one addressed failure count per closed corrective
root. Even a root with no failures has a record. If later work reopens
a root, the edit must restore its count before evaluating the allowance.
Offline adoption reconstructs the counts from settled tasks and
preserves the source's unfinished work, holds and unmet requirements.
It checks the previous active charge for physical 37 and protects space
for closing each live root at the destination.

Physical 39 keeps [storage approvals](control-api.md#increase-storage)
under the same installation identity as the workflows. Conversion checks
the stored counts for every closed root in physical 38 and reserves one
additional management receipt. It cannot grant an increase on behalf of
the operator.

Physical 40 separates expired task identities from retained detail.
A guarded write can replace an eligible settled root with its outcome,
digest, cutoff, time and original start evidence. It leaves the workflow
document at version 7 and advances the generation seen by readers. The
store checks the number of admission links and output producers before
relying on a missing link. Sources before physical 40 must contain no
expired identities. Physical 39 and 40 preserve storage approvals and
their successor slot. Earlier stores still need space for that slot.

Physical 41 adds an ordered queue for settled tasks and a durable rotation
position. Conversion verifies the earlier compact records and creates
queue positions only for retained detail. Even physical 40 needs an
explicit review before automatic collection can begin.

An existing physical 41 policy without an approval ledger keeps its
original period and starts at retention generation one. The first
[retention approval](control-api.md#workflow-retention) adds a version 1
ledger to the same table. Each decision records the installation, actor,
exact request, previous and approved periods and the prior total receipt
bytes for this ledger. A separate index supports recovery by actor and
request ID. The store checks the latest decision against the policy and
charges. Paged integrity inspection also checks earlier transitions and
index entries. Earlier physical 41 readers refuse a policy with approvals.
Conversion from an earlier physical format cannot introduce an approval.

Physical 49 records review grants and spending against the requirement they
cover. A changed name alone cannot restore spent rounds or authorize a different
requirement. Entered operations and outstanding reservations share a workflow
limit of 256 comparisons. If earlier evidence cannot rule out repetition,
including an older opaque digest, automatic review pauses across all checks
in that workflow. The criterion recorded at removal in physical 48 cannot
prove which grant paid for the work before an exchange of names. Preserve
that record separately from the grant's current requirement. Two older
names can also carry separate charges for the same result. Disabling
either grant leaves the charges in place. If the daemon cannot account
for them unambiguously, all automatic checks in that workflow wait.
The owner can still direct individual tasks.

Physical 49 already distinguishes a pending comparison from a resolved
one. Rewriting a task row cannot substitute a different operation.
Freezing the version must resolve the inputs, and entry must preserve that
comparison in history. The writer checks those transitions using the
existing records. No older receipt acquires new evidence.
Both readers validate the same operation records. A pending comparison
must identify its reservation's task and version. An appended comparison
requires evidence of entry, including already open work at enrollment.

For an implicitly observed revision after version one, current writers
mark the observation stamp with `commissioned:`. An older unmarked stamp
does not establish who selected the revision. The check waits for a new
authorization when that distinction matters. Earlier explicit selections,
frozen reviews and receipts keep their original bytes.

On a stopped copy with steering, conversion checks the original work index
and rebuilds comparisons from retained evidence. Earlier decisions and exact
receipts keep their bytes. Each retained task named by an older permission
list gets proof for its current definition only. The live queue records the
same permission. The workflow retains a digest of the original list, so
ordinary edits need no copy of that list. A later revision needs its own
permission. Existing manual documents stay manual.

Physical 48 keeps the direction at which a definition was accepted.
Each waiting method use from physical 46 or 47 has room for one withdrawal
even if the original receipt account is full. Existing receipts keep their
original keys, bytes and charges. On copies from physical 42 through 47 the
expiry cursor records a one-time pass over parked tasks. Each step commits
at most 32 rechecks from one workflow and keeps the previous rotation position.
Copies from physical 48 keep their exact position, including any unfinished pass.

Physical 47 permits a Podman selection in a project binding, a managed
use for a specific task tool call and a native claim tied to the entered
task. The stopped-copy step from physical 46 checks the existing managed rows
byte for byte. It adds no selection or worker use.

Physical 46 adds the method library, outstanding uses, receipts and accepted
source snapshots. The offline step from physical 45 adds empty tables and
compares existing project rows byte for byte. Existing tasks have no method origin.

Physical 45 stores each registration, its guarded commands and the workflow association
in separate tables. A task may carry a pinned project selection. An absent selection
means the task uses its own paths and tools. The stopped-copy step from physical 44 adds
empty project tables. It leaves assessment grants, planner replies and receipt
identity unchanged. The planner holds described here apply only through physical 43.

Physical 44 adds optional assessment state to task document 8 and a due flag
to the work index. A new review start has an immutable assessment marker.
The control history binds policy and observation digests, the generation of
the last edit that invalidated format feedback (`feedback_basis`) and each
new disposition. Older sources cannot
supply these fields. Conversion checks their original index and pending
responses before holding any open or pending planner for individual review.
Already accepted batches, existing observation times, peer bindings and
receipt bytes survive. A held planner never inherits ongoing permission.

Physical 43 accepts a peer binding only after the current owner records a
new entry. It can index the next observation of an uncertain peer task and
retain a resolution beside its earlier reports. A stopped physical 42 copy
retains its control history and receipts. Space used by new live direction
proofs comes from the existing scheduling reserve. No earlier
format recorded the exact outbound digest with its deadline. Conversion
leaves that evidence absent and schedules no lookup for such a start.

Physical 42 preserves a physical 41 workflow byte for byte, including the
current retention policy, approvals, queue and rotation position. Earlier
sources still need explicit retention approval. A document at 7 stays
manual until a person enrolls it. The next ordinary direct edit writes
document 8 with the first observed acceptance. Reserved stops and dismissals
can leave that window unchanged. Earlier keys remain recoverable individually.
No conversion creates a direction, an approval or a history of recent requests.
Frozen definitions retain the dependency rules and original bytes of their start.

[Resumable preparation](../operations/daemon.md#convert-a-stopped-task-store)
uses the same readers. A private copy journal binds the ordered source files.
The start marker binds the source digest, destination and required format.
Each workflow projection has a checksummed checkpoint. A second checkpoint
covers the work index, pending releases and observed decisions. Restart checks
the records against the staged task rows and restores closed proposals for the
comparison with the earlier projection. It also checks the task and input
indexes and each workflow's proof digest before reusing a completed step.
Publishing physical 49 removes both tables. An external seal retains the expected digest of the converted records
and their balance for reopen and activation. These files belong only to the
named conversion. They cannot authorize a different generation or a backup.

Control 3.2 adds required session name fields, naming routes and the explicit daemon-identity
mismatch code; daemon and clients upgrade together. Grant schema 5 is unchanged, but adding
`RenameDaemon` changes the Controller preset's grant content. Existing immutable grant claims are
not rewritten by store adoption. Follow the [authority upgrade guidance](../operations/daemon.md#configuration-and-startup)
before changing configured grant revisions or continuing work with an older frozen claim.

Control 3.26 adds an optional [tool assistant](control-api.md#project-folders)
to project settings. Upgrade clients and daemon together. With the assistant
off, new requests omit the field and old requests retain their original
representation. Older readers reject settings that include an assistant.

Control 3.25 lets a single planner carry the owner's
[required project check](control-api.md#require-the-final-project-check)
into the final worker. Workflow reads identify that requirement and
whether planning ended without workers. Upgrade clients and daemon
together before using this option. Older readers reject the new fields.
Existing requests without the option keep their original representation.

Control 3.24 identifies the first readable task or result matching a workflow
search. The session reports each operation’s external effects, whether direction
requires permission for writes, and whether that version can review work. These
hints help clients explain the choices before preview. The daemon still checks
each request. Upgrade the clients and daemon together.

Control 3.23 lets the workflow owner offer specific queued uses to the
[objective reviewer](control-api.md#ongoing-assessment). The optional
`reviewer` field is absent on older uses. They retain their existing
activation policy. The delegated activation receipt identifies its review
source. Clients must upgrade together with the daemon.

Control 3.22 distinguishes authority to fund a review from authority to withdraw it.
The [direction preview](control-api.md#manual-steering) shows stop requests separately
from direction membership, including a count beyond the visible tasks.

Control 3.21 adds the [Podman project choice](control-api.md#project-folders)
and optional worker selection on readable results.
The [assessment preview](control-api.md#ongoing-assessment) can report
`assessment_rounds_spent` in the existing conflict details. Clients
cannot assume a zero balance when the detail is absent.

Control 3.20 adds [shared methods](control-api.md#shared-methods), independent
library permissions and the optional method origin on a task read.

Control 3.19 adds [project registration and task preview](control-api.md#project-folders).
The session exposes permitted native paths as `filesystem_roots`. Both clients require
the same daemon protocol version.

Control 3.18 adds [ongoing assessment](control-api.md#ongoing-assessment)
under an explicit grant. The workflow review describes recent decisions,
charges and outstanding evidence. Control 3.17 request bytes remain usable
for exact receipt recovery.

Control 3.17 adds a [reconciliation command](control-api.md#peer-reconciliation)
and scoped peer evidence on task reads. Configuration 14 accepts a separate
`workflow_reconciler` actor. No existing preset changes its permissions.
Peer messages remain at 1.6.

Control 3.16 adds [manual steering](control-api.md#manual-steering), a bounded
return view and explicit dependency predicates. Upgrade the daemon and both
clients together. Control 3.15 remains eligible for exact receipt comparison.

Control 3.15 moves named answer selection to the daemon's result read.
Upgrade both clients with the daemon. A 3.14 request remains eligible
for receipt comparison.

Control 3.14 adds [workflow retention](control-api.md#workflow-retention)
and reports expired task counts alongside retained detail. Upgrade the
daemon and clients together. Configuration 14 accepts the new
[`retention_manager` preset](../operations/authority.md#workflow-retention)
without expanding existing grants. The workflow receipt verifier accepts
original request formats 3.1–3.3 and 3.7–3.14 over the current transport.
Supplying an older format cannot execute a missing request.

Control 3.13 adds [storage management](control-api.md#increase-storage).
Clients need the new session permissions even if they only display usage.
Upgrade the daemon and clients together. Existing presets keep their
permissions. Workflow receipt comparison still accepts the 3.12 format.

Control 3.12 requires [capacity and wait counts](control-api.md#capacity-and-waits)
on workflow reads. A session can carry a separate sample of daemon usage
for callers with detailed health access. The daemon and clients upgrade
together. Exact request comparison still accepts the 3.11 request format.

Control 3.11 lets a reviewer select a newly issued owner grant on a
[renewal](control-api.md#renew-a-workflow). The optional binding generation
in document 7 is absent for creation-only authority. The first grant change
records it together with the new basis, allowance and approval in the
existing physical 34 decision chain. A prior decision and receipt keep
their original bytes. Earlier readers reject this additional field.

Control 3.10 added [independent renewal](control-api.md#renew-a-workflow)
and current account totals. Existing presets keep their grant digests.
Only an explicit new grant can authorize renewal. The daemon, CLI and web
client must agree on this version.

Control 3.9 adds [exact receipt verification](control-api.md) for retained create and edit
requests. Upgrade the daemon and clients together. The original format parameter is specific
to this lookup. It does not enable older clients to negotiate or execute work.

Control 3.8 adds `review_required` to model admission reads. Upgrade the daemon and clients
together. A held proposal can be closed individually through the existing guarded edit path.
Control distinguishes explicit pauses from policy holds and projects external entry in
task summaries. Model authoring choices identify support for proposals and tools. Absent flags
confer no permission. Intermediate numbers were used on
a separate development branch. A version 3 task document with an unattributed question
retains a pause identified by the observed generation. The offline reader preserves that pause without modifying the source.
Earlier receipts keep their original bytes and comparisons. A new tool-using start records
its bounded step account at entry. Earlier starts have no such evidence and retain that absence.

Control 3.3 adds safe task-authoring contracts, permitted project-root choices, named published
outputs, bounded shared-source reads and an optional authoring-generation guard. Daemon and clients
upgrade together. Stored task definitions and descriptor digests are unchanged; existing canonical
requests and receipts remain exactly recoverable.
