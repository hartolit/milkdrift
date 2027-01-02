# Local control API 3.26

Use this API to submit ordinary tasks, discover permitted workflows and inspect retained results.
All clients use the daemon's owner queue. The standalone [Svelte client](../../apps/web/README.md),
[CLI](../../apps/cli/README.md) and [Rust client](../../crates/control-client/README.md) project the
same operations. Independent capability serving uses the separate invocation routes below;
remote hosts use the [peer protocol](peer-protocol.md).

## Transport and authentication

Every route requires `Authorization: Bearer …`, including negotiation and health. Configuration
maps that credential to an immutable actor/grant revision. JSON cannot choose an actor.
Negotiate the exact version before use. The daemon refuses earlier versions, including 3.18.

```json
{"protocol":{"major":3,"minor":26}}
```

Send this to `POST /v1/version`. `GET /v1/session` returns `daemon_id`, `daemon_name`,
`daemon_name_generation`, `can_create`, `can_inspect_workflows` and `can_rename_daemon`, together with the authenticated actor, available
task capabilities and effective defaults. First connection needs only the endpoint and credential.
The session also projects `authoring` contracts from the configured adapter generation: readable
executor labels, exact input slots, real output keys, conditional publication, byte bounds and an
owner-defined default output when one exists. Missing metadata means the client cannot offer direct
connectors for that executor. These facts contain no argv, environment or secret configuration.
`task_output_limit_bytes` gives the aggregate declaration allowance shared by a task's selected
outputs; individual port bounds do not add more allowance. An omitted value from an older server
is unknown (decoded as zero), so clients cannot invent an allocation before refreshing metadata.
`filesystem_roots` contains only current granted filesystem roots and read/write modes; choosing one
does not grant access. Native paths still pass the ordinary Rust path and authority checks.

The browser learns the stable daemon identity through this authenticated bootstrap, then sends it
in `x-milkdrift-daemon` on subsequent requests. First-use trust comes from the supplied endpoint and
transport policy; discovering an identity does not independently verify the endpoint.

The browser saves the endpoint and learned identity together and compares the identity before
loading work on reconnect. A supplied mismatched pin returns `daemon_identity_mismatch` with HTTP
409. On mismatch the browser clears active state. Forget the saved connection and
connect afresh. Drafts and results stay with the original daemon. Repeated or malformed
pins return HTTP 400. A pin is required to look up a storage or retention approval. Elsewhere
supplying it enables the same mismatch check on
task and metadata routes. Rust callers can use `ControlClient::with_daemon_identity` to bind their
requests. Keep credentials in memory and out of URLs, logs and browser storage. All closed requests
reject unknown fields and duplicate keys. The bounded JSON reader limits bytes, nesting and
collection sizes before dispatch.

Success bodies use the common envelope:

```json
{"protocol":{"major":3,"minor":26},"request_id":"req-1","value":{}}
```

Errors use a stable code and redacted explanation. They never include credentials or task content:

```json
{"protocol":{"major":3,"minor":26},"request_id":"req-1","code":"conflict","message":"workflow generation changed","retryable":false,"details":{}}
```

`unauthenticated` means the credential failed, `unauthorized` means the current grant does not
permit the action, and `not_found` means no permitted retained object is available. `conflict`
requires inspecting current state before choosing a new request. Capacity/overload refusals are
explicit; retryability never authorizes changing or blindly repeating a semantic action.

When a workflow change would exceed an aggregate active limit, HTTP 429
returns `overload` and a named `details.limit`. The possible values are
`workflow.active.rows`, `workflow.active.edges`, `workflow.active.checks`,
`workflow.active.reservations` and `workflow.active.bytes`.
The daemon did not accept the change. Another workflow can free space.
Check the current generation before retrying. This signal is distinct
from a lost reply, which requires receipt lookup or exact recovery.

## Shared daemon name

The daemon owns one display name; clients have no competing local rename operation. Duplicate
names are permitted, so connection selectors also show the endpoint. The stable installation
identity remains separate from the name and continues to bind requests, receipts and cursors.

| Method and route | Purpose |
| --- | --- |
| `GET /v1/daemon/metadata` | Read `daemon_id`, `name`, `generation` and the current actor's `can_rename` permission. |
| `POST /v1/daemon/rename` | Submit `request_id`, `expected_generation` and the proposed `name`. |
| `GET /v1/daemon/rename-requests/{request_id}` | Recover this authenticated actor's accepted rename. |

Metadata and receipt reads use the authenticated session negotiation permission; an inspector can
read the shared name without configuration administration. A rename requires `RenameDaemon` and
the `daemon_configuration` resource fact within configuration scope. Only the Controller preset
includes that operation; Supervisor workflow editing does not imply it. Both daemon roles expose
the same naming boundary. Clients display the returned permission but the daemon checks current
authority on every mutation.

The Rust metadata owner trims surrounding whitespace, requires 1–80 Unicode scalar values after
trimming, and rejects control characters anywhere in the submitted name. Operator configuration
`name` seeds absent metadata; omission supplies `Milkdrift`. Startup never overwrites an accepted
rename with the seed. Generation starts at one, independently of any workflow generation.

Acceptance atomically stores the new name and an actor-scoped receipt containing `request_id`,
`daemon_id`, `name` and `generation`. Exact canonical request comparison occurs before stale
generation or capacity rejection. The canonical request retains the untrimmed submitted name:
changing spaces in that value is changed reuse, even when both names would normalize identically.
Replaying an earlier acceptance returns that receipt without undoing a later rename. After a lost
reply, query its receipt or replay every original field; do not substitute the current generation
or allocate another request identity. The CLI's `daemon name`, `daemon rename` and
`daemon rename-receipt` use these same operations.

Rename request identities contain 1–512 UTF-8 bytes without control characters. Spaces and Unicode
are preserved; encode the complete identity as one URL path segment for receipt lookup. The exact
identities `.` and `..` are refused before mutation because URL path normalization would prevent
unambiguous recovery.

The store retains at most 1,024 accepted rename receipts, with at most 16 KiB of combined canonical
request and saved result data per receipt. A full receipt family refuses new renames with a
nonretryable `overload`; name reads, receipt reads and exact replay remain available. Accepted keys
are never evicted. Another actor cannot retrieve this actor's receipt, even with the same request
identity. A generation conflict leaves the client's draft available for a deliberate new request.

## Shared methods

Use the [method contracts](../../crates/control-protocol/src/methods.rs) on the
workflow daemon. A template can refer to another source by ID. Its tasks use the
current authoring generation and real input and result ports. A named instruction
is text. Keep a required verification on the workflow.

| Route | Request or result |
| --- | --- |
| `GET /v1/methods` | Read summaries, versions and editing permission. |
| `GET /v1/methods/{id}` | Read a complete shared template with its owner and generation. |
| `GET /v1/method-uses` | Supply one of `workflow_id` and `method_id`. The latter includes affected parents within current access. |
| `POST /v1/method-preview` | Send a selection to review the current tasks, sources, effects, exported producers and waits. |
| `POST /v1/method-commands` | Submit a `request_id` and one tagged `command`. |
| `GET /v1/method-receipts/{request}` | Recover this actor's acceptance. For activation use the queued use ID. |

Use `save` with no method ID and generation zero to create. To edit, send the
whole replacement with its ID and current generation. Each task has a local
alias. A nested call maps the child's parameter names to parent parameters.
Bind an input to a named output of that call and declare its dependency
predicate. The preview qualifies a nested producer such as `calibrate:clock`.
The receipt maps that alias and the exported output to a real workflow task.
Remove calls and withdraw waiting uses before deleting the referenced source.

A selection names `workflow_id`, `method_id`, `purpose`, `bindings`,
`prerequisites` and `automatic`. Supply inline text or a required workflow
input for each parameter. A missing `text` value blocks activation. A
`late_text` input can keep only its consuming tasks waiting. Choose up to
32 existing task IDs with `success` or `settled` conditions. Set `automatic`
only when the daemon should activate the use without a connected client.

To let an objective reviewer choose this use, set `automatic` to false
and `reviewer` to the permitted model capability ID. Omit `reviewer`
for ordinary manual or automatic activation. Only the current workflow
owner with method and assessment permissions can offer uses. Enter
each input as inline text. Members must have no proposal permission or
correction target. The owner can offer up to eight uses per reviewer and
direction. A protected check has its own evidence rules and cannot use
these offers.

If a named executor has no free permit, the preview can return the tasks
and a `blocked` reason. You can queue that reference while the executor is
busy. The preview reserves no capacity. The daemon still checks authority,
health, project access and effects, and checks capacity again at activation.

Submit `queue` with the selection, its reviewed `interface` and `envelope`,
no use ID and expected version zero. Before activation, a new preview lets
the consumer repair bindings or replace the source using the same use ID
and current version. Use `withdraw` to cancel the waiting use. For manual
`activate`, set both `request_id` and `use_id` to its stable ID and include
`expected_version`. The prefix `use:` is reserved for activation.

Shared wording can change before activation. A change to the interface,
direction, grant or effects requires another review. The entire expansion
must fit the remaining workflow limits and the traversal limits of eight
levels, 256 visits including the root, 1 MiB combined and 32 tasks. The
daemon accepts up to 128 templates and 128 outstanding uses within 8 MiB,
including at most 512 KiB of queued rows. The 4,096 receipts and 64 MiB
shared with retained snapshots include one slot and 10 KiB reserved for
each new waiting use. Each use waiting at adoption has its own one-time
withdrawal allowance. No other change can consume it. If a save or activation
reports `method.receipt_entries` or `method.history_bytes`, read the current
use version and withdraw any unwanted use. A withdrawal releases its inputs
but leaves its receipt, so another save can still hit the limit.
At capacity, a refused change creates no partial copy. Exact accepted
activation requests remain workflow receipts after task collection.

Inspect `method_origin` on a task for the selected generations, purpose,
alias map, exports and local changes. Use ordinary workflow edits for
unstarted copies. A later source edit leaves the copy unchanged.

## Project folders

The session reports `can_inspect_projects` and `can_manage_projects`. Each request
also checks the selected folder and operation under the current grant. A project
name or ID never conveys permission. Use these routes on the workflow daemon.

| Route | What to send or expect |
| --- | --- |
| `GET /v1/projects` | A page of visible registrations. Pass `limit` and the returned `cursor` to continue. |
| `GET /v1/projects/{project}` | Name, folder, generation, settings, availability and whether the caller can manage it. |
| `GET /v1/project-directories` | Granted roots or children of `parent`. Keep the same parent and actor when continuing a page. |
| `GET /v1/project-environments` | Configured tool environments, their generations and any reason a choice is unavailable. |
| `POST /v1/project-commands` | Supply `request_id` and one tagged `command`. Use `attach`, `rename`, `settings`, `associate` or `remove`. |
| `GET /v1/project-receipts/{request}` | The authenticated actor's recorded result. Read the project separately for live availability. |
| `POST /v1/project-preview` | Supply `project_id` and a task `definition`. Inspect the resolved executor, paths, environment, tools and generation. This reserves nothing. |

Attach takes a name, existing absolute daemon folder and settings. Other commands take
`project_id` and `expected_generation`. Association also takes `workflow_id` and requires
edit permission on that workflow. Recovery compares the original command before consulting
mutable settings. Changing it under the same key conflicts. The daemon supports 1,024
registrations and retains up to 8,192 operations of at most 32 KiB each. At capacity
it refuses further mutations and retains exact replay.

On Linux, `settings.tool_assistant` can name a model for
[single-goal planning](#planning-a-single-goal). For example,
`{"capability":"reader","generation":2}` selects the reviewed revision
of `reader`. Use a current `model.generate` entry in session `authoring`
with `supports_file_tools`. The daemon checks availability when saving.
Send the full settings each time. Omit the assistant to turn it off.
Changing it leaves accepted tasks and their receipts intact.

An inspection can send the goal, the inspection instructions and file
contents to this endpoint. It uses native read-only access to the project
folder on the daemon host, even if the primary worker uses Podman. Check
the resolved folder in the preview. Neither the setting nor a preview
grants permission to read files or contact a model.

Omit `project_id` and `execution` for standalone work. Filter workflow discovery with
`project_id` or `earlier=true`. On a project workflow, new tasks choose `execution.kind`
`project` to use the reviewed defaults or `explicit` with complete `settings`, `access`
and `tools`. Both require `expected_generation`. For text only, select the host,
disable changes, use `none` access and an empty tool list. Keep the top-level tool list
empty when submitting these choices. Explicit file scopes can narrow the project.
Submit the original selection with the reviewed executor generation. A fresh task
cannot assert the preview's `bound` result. A text revision may retain its own accepted
binding unchanged. A `restricted` projection cannot be resubmitted.

Select an available `podman` environment with its exact `capability`,
`operation` and `generation`. A read or write covers the whole folder at
`/project`. A write also requires `allow_changes`. A direct task selects
that worker as executor with no tools. Supply the named input `command` as
inline text containing JSON such as `{"argv":["/usr/bin/cat","brief"]}`.
For a model, select only that worker as a process tool. No host file tools
are implied. An installation or project change requires a new review for
new work. A readable result can include `project_worker` with the selected
capability, generation, access and working directory. This shows what the
task could use. Check the execution record to see whether a model used it.

For [temporary builds](../operations/managed-linux.md#use-a-project-folder)
on an approved attached worker, a direct task sets `"temporary":true`
alongside `argv`. A model with ordinary command access sees a separate
build tool that takes only `argv`. Both start in a fresh copy with the
original mounted read-only. Build and test together
using relative paths. No files are copied back. Check the command's
`worker_result` for its outcome. The task's project selection still
describes the access granted for the entire task. The build tool shares
the command allowance. A required project check still runs on the submitted tree.

## Ordinary task routes

| Method and route | Purpose |
| --- | --- |
| `GET /v1/workflows?search=&limit=50&cursor=` | Discover permitted workflows without a known ID. |
| `POST /v1/workflows` | Atomically create a workflow and assign IDs to local task aliases. |
| `GET /v1/workflows/{workflow}?cursor=` | Read workflow state and a bounded page of task summaries. |
| `POST /v1/workflows/{workflow}/changes` | Apply one generation-guarded atomic edit batch. |
| `POST /v1/workflows/{workflow}/direction-preview` | Review a manual decision and its consequences without accepting a change. |
| `GET /v1/workflows/{workflow}/tasks/{task}` | Inspect a selected task, frozen start and result preview. |
| `GET /v1/workflows/{workflow}/tasks/{task}/result` | Read authorized result metadata and a text preview. |
| `GET /v1/workflows/{workflow}/tasks/{task}/result/content` | Download complete bounded UTF-8 result text. |
| `GET /v1/workflow-requests/{request}` | Recover this actor's durable request acceptance. |
| `POST /v1/workflow-requests/{request}/verify` | Compare the original create or edit with this actor's stored receipt without submitting work. |
| `POST /v1/task-inputs` | Capture an actor-owned UTF-8 file. |
| `GET /v1/workflows/stream` | Receive authenticated snapshot invalidation hints. |

The following request creates a finite process task. Replace the capability with an exact choice
returned by the connected daemon. The daemon assigns workflow/task IDs and returns the `report`
alias mapping; the alias has no identity outside this request.

```json
{"request_id":"project-report-1","title":"Inspect project","description":"Report the supplied Cargo project","tasks":[{"alias":"report","definition":{"title":"Inspect Cargo manifest","description":"Describe targets and dependencies","instructions":"Inspect the supplied file and summarize its package, targets and dependencies.","capability":{"id":"cargo-report","operation":"process.execute"},"inputs":{"brief":{"kind":"supplied","name":"brief","optional":false},"file":{"kind":"supplied","name":"file","optional":false}},"outputs":{},"dependencies":[],"required":true,"corrective_of":null,"paths":[]}}],"inputs":{"brief":{"kind":"text","text":"Give a concise project report."}},"finish_when_settled":true,"limits":null}
```

This task remains queued because `file` is missing. Capture file bytes with:

```json
{"request_id":"manifest-upload-1","name":"Cargo.toml","media_type":"text/plain","text":"[package]\nname = \"sample\"\nversion = \"0.1.0\"\n"}
```

A supplied `{"kind":"absent"}` value also keeps a required binding queued until an authorized
input edit supplies a value. Optional consumers may start with that same explicit absence;
each consumer's binding decides readiness. Empty supplied text remains a value, not absence.

Use up to 256 distinct supplied names per workflow. Each name takes 1–128 UTF-8 bytes.
An edit may bind the same name more than once. The last binding supplies future starts.
Storage retains and charges each accepted binding, including intermediate and equal values.
Retrying the exact request returns its receipt without adding another binding.

Bind the returned `input_id` under the current workflow generation:

```json
{"request_id":"supply-manifest-1","expected_generation":1,"changes":[{"kind":"bind_input","name":"file","value":{"kind":"uploaded","input_id":"input:replace-with-upload-receipt"}}]}
```

Uploads retain exact UTF-8 bytes, basename and digest. Binary files and oversized requests are
refused. The text limit is 16 KiB per value/file. Combined rendered input is also bounded; an oversized
composition is refused before accepting a task or edit. JSON escaping counts toward that bound. Upload references belong to the authenticated actor.
At start, captured content and selected producer artifacts become immutable task inputs.

Every create/change request has an exact canonical identity. JSON object ordering and whitespace do
not matter; omitted fields and explicitly supplied defaults remain different requests. A duplicate
returns its original receipt. Changed reuse conflicts, including changed upload identities. If a
reply is lost, query the receipt or replay the exact request. A local recovery file is optional;
after losing the client entirely, discovery still finds accepted work.

For example, send the original JSON body to
`POST /v1/workflow-requests/supply-manifest-1/verify?major=3&minor=3&workflow=WORKFLOW_ID`.
Supply the original destination for edits and omit `workflow` for creates. Use the current
daemon protocol for transport. The query selects a supported public request format
(3.1–3.3 or 3.7–3.26). Earlier receipts did not record the sender's version, so a match
establishes the destination and canonical request only.

The daemon checks the actor's current inspection permission on the recorded workflow before
returning a receipt or a conflict. An unsupported version or inconsistent request ID returns
400. A different destination or body conflicts (409). A missing receipt returns 404.
Verification never submits a command, even when the lookup misses.

## Capacity and waits

A workflow read includes `capacity` across all task pages, even when the
first page contains only settled tasks. The `waits` counts can overlap.
For example a task can lack a supplied value and wait for a producer
during a user pause. A dependency count can include a queued update
after the producer finishes. Check the workflow hold and any
`model_admission_wait` source separately. An entry in `exhausted`
identifies the specific limit reached. It does not prevent independent
actions such as supplying a missing value or resolving an uncertain effect.

When an uncertain task has a pending stop, the card shows the latest
status. A task detail read that can see the retained result also includes
the earlier failure in its bounded reason when a stop has superseded it.
Neither message proves the attempt stopped.

The live ceiling applies to live tasks plus open proposals whose source
has settled. Live tasks plus pending executor releases must fit the same
ceiling independently. `active` gives this workflow's runtime charges.
`promised_output_bytes` includes the full output allowance of unfinished
tasks, including any bytes already written. A release acknowledgement
can change the pending count without advancing the workflow generation.

On a workflow daemon, `GET /v1/session` includes `host_capacity` only with
both `InspectDaemonHealth` and access to detailed daemon health. Absence
means the caller cannot see a sample. The sample includes outstanding
executor cleanup and the aggregate active ceilings. For history bytes,
receipt bytes and receipt entries, `charged` includes `protected`. These
reserves let accepted work finish or receive a required control even at
a limit. Exact receipts can contain the submitted text. Read the session
again for fresh totals. Another workflow may consume shared space before
the next write.

## Increase storage

A workflow daemon reports `generation`, `maximums` and `can_increase` in
`host_capacity`. Check `can_inspect_workflows` separately before requesting
workflow discovery. A storage manager can have no workflow access.

Send `POST /v1/daemon/workflow-capacity` with the original `daemon_id`,
the storage generation from the session and increments for all three
categories. Use zero for unchanged amounts. At least one must increase.

```json
{"request_id":"storage-7","daemon_id":"studio-a","expected_generation":1,"delta":{"history_bytes":1048576,"receipt_bytes":8192,"receipt_entries":1},"reason":"Keep the current project history"}
```

The request ID and reason must be nonblank and fit in 128 and 512 UTF-8
bytes respectively. Avoid control characters and standalone `.` or `..`
in IDs. The complete canonical object must fit in 2,048 bytes. Preserve
all fields including whitespace in the reason.

On an interrupted reply, use `GET /v1/daemon/workflow-capacity/requests/{request}`
with the original `x-milkdrift-daemon` header and the ID encoded as one path
segment. Both routes require [current management access](../operations/authority.md#storage-management).
Only the original actor can recover an approval. Replaying the same request
returns the same actor, daemon, key, reason, previous limits, delta, resulting
limits and generation. Changed key reuse or a new request with a stale
generation returns 409. Read the session again for current usage.

An `overload` response with HTTP 429 and `retryable` false can name
`workflow.storage.history_bytes`, `workflow.storage.receipt_bytes` or
`workflow.storage.receipt_entries` in `details.limit`. An approval that
would leave too little room for its successor reports `workflow.storage.successor`.
Review the [protected space](../operations/daemon.md#increase-retained-storage)
before requesting more. An increase leaves active limits, workflow
allowances, execution grants, pauses and outstanding effects unchanged.

## Workflow retention

The period applies to settled task detail across the installation. Fresh stores
start at 30 days. Adoption preserves the policy from physical 41 and disables collection for older sources. All three
routes require [current retention authority](../operations/authority.md#workflow-retention).
Missing permission returns HTTP 403. An execution-only daemon returns 503.
Check `host_capacity.can_manage_retention` in the session before interpreting
`retention_seconds`. When permitted, `null` means collection is off. Other
capacity readers see `null` even when collection is on.

| Method and route | Purpose |
| --- | --- |
| `POST /v1/daemon/workflow-retention/preview` | Sample the effect of a proposed period without changing the policy. |
| `POST /v1/daemon/workflow-retention` | Approve the reviewed period for future collection. |
| `GET /v1/daemon/workflow-retention/requests/{request}` | Recover this actor's original approval. |

Send a JSON object such as `{"daemon_id":"studio-a","period_seconds":2592000}`
to preview 30 days. Both POSTs require the installation ID and an explicit
`period_seconds`. Use a whole number from 1 through 315,360,000 or `null`
to disable collection. Omission, zero and positional arrays return HTTP 400.

The preview includes `current_seconds`, the proposal and a private `preview`
token. The policy `generation` starts at one and advances on each approval.
It is independent of the storage generation in `host_capacity` and each
workflow generation. The daemon measures `observed_at` and the
inclusive settlement `cutoff` in Unix milliseconds. The cutoff is null
when the proposal disables collection or the cutoff would precede the epoch.

`eligible_tasks` counts sampled tasks that could expire now under the proposal.
`protected_tasks` counts the rest, including recent and unfinished work. The
corresponding `eligible_bytes` and `protected_bytes` measure task detail
before replacement. Compact evidence still takes space. The sample covers
up to 64 tasks with an 8 MiB target including workflow records. A larger first
record can stand alone. If `more` is true the counts are partial. There is
no continuation. The token binds the proposed policy. Tasks can age, gain
references or lose them before the daemon checks each settlement again.

To approve, copy `daemon_id`, `period_seconds` and `preview` from the sample
and send its `generation` as `expected_generation`. Add a nonblank `request_id`
and `reason` within the [storage request bounds](#increase-storage), including
the 2,048-byte limit for the whole canonical object. Keep the token private.
A new decision requires the same actor, credential and running daemon.
An invalid token or unchanged period returns 400. A valid preview overtaken
by another approval returns 409. Get a fresh preview after a restart,
credential rotation or policy change.

The receipt gives `request_id`, `daemon_id`, `actor`, the resulting `generation`,
`previous_seconds`, `period_seconds` and the original `reason`. After a lost
reply, supply the original `x-milkdrift-daemon` header and encode the request
ID as one path segment for lookup. A missing approval for this actor returns
404. Exact resubmission returns the original receipt even after restart,
credential rotation or later approvals. Changing the token, period,
generation or even whitespace in the reason under an accepted key
conflicts (409). Read the session for today's period.

Even disabling collection consumes ordinary receipt space. A full account
can refuse the change with HTTP 429 while protecting the next storage
increase. [Review the consequences of expiry](../operations/daemon.md#review-workflow-retention)
before shortening the period. A later change cannot restore expired detail.

## Peer reconciliation

On an uncertain peer task, inspect `peer_recovery` on the task detail. It
requires workflow and peer read scope. A null value discloses no binding.
Its `generation` is the original descriptor revision as a decimal string.
Keep every digit even on clients with limited integer precision. The
workflow edit generation remains a separate number.
`pending` means the daemon still has a scheduled observation. `waiting`
means automatic attempts have ended. An earlier `unbound` start lacks an
exact request to query. A `disputed` response identifies a conflicting
proof and blocks further automatic settlement. `resolved` records the
terminal status and execution ID. When `missing_content` is true the
terminal still closes the account, but no output is offered.

If `can_reconcile` is true, submit one change to the existing workflow.
Use the task ID and latest generation from the same daemon.

```json
{"request_id":"observe-7","expected_generation":17,"changes":[{"kind":"reconcile","task":"measurement"}]}
```

This checks the original operation under current authority. The receipt
confirms the observation request. Read the task again to learn whether the
peer proved a terminal outcome. Replaying the same command returns the
same receipt. A new request may verify a prior resolution but cannot
replace it or enter the operation again.

## Manual steering

Read the workflow's `review` alongside its capacity, pause and spending. Before
enrollment, `direction` is null. The response includes current permissions,
the next decision, and the caller's entries among the last eight ordinary
direct acceptances. Look up an older key individually. Held, carried, protected
and outstanding task IDs refer to the displayed page.

`review.next_decision` points the caller to work that needs attention.
`can_attest` describes the caller's approval grant. For an `owner_approval`
check, the caller also needs `is_owner`. Neither field establishes that the
evidence qualifies. Use the check's `verifier` ID to read its frozen inputs
and result under the current grant, even when it is outside this page.
A completed verifier can publish a negative verdict or use the same
publication twice. The daemon checks the exact sources, verdict and current
authority at preview and again at submission.

Send `expected_generation` and one `decision` to the preview route. For example,
to keep only a calibration task and cite a completed review, replace the IDs in
this request with the returned task IDs.

```json
{"expected_generation":17,"decision":{"kind":"redirect","objective":"Compare client refresh times","reason":"The daemon measurement alone cannot explain display delay","dissent":"review-task","carry":["calibration-task"]}}
```

Inspect the old and proposed permissions, start and entry flags, resource claims,
published identities and checks. To accept, send a change batch at that same
generation with one `guide` change. Include the same `decision` and set `preview`
to the returned `proof`. A changed decision, grant, generation or evidence needs
a new preview. Use an unchanged request ID and body to recover an accepted reply.

Read `requests_stop` separately from `permitted`. Withdrawing a review
can stop an unstarted reviewer even though its task still belongs to the
direction. Count further requests in `additional.stop_requests` when the
preview is truncated. An entered effect still needs settlement evidence.

| Decision | Consequence |
| --- | --- |
| `enroll` | Choose an objective, reason, exact operations with generations and tool and write permissions, initial checks and task IDs to carry. Older planner responses require individual review. |
| `redirect` | State a new objective and reason, optional dissent and all independent survivors including prerequisites. Other old tasks lose permission. A committed effect can still finish. |
| `amend` | Supply the entire replacement set of checks and explain the loss. Prior dispositions stay with the earlier change. |
| `assess` | Authorize [ongoing assessment](#ongoing-assessment) of an open requirement using a named external reviewer. |
| `disable_assessment` | Withdraw that permission for a named check. Existing effects retain their original status. |
| `attest` | Name one open check and explain the judgment. Approval closes only that check. |
| `stop` | Withdraw unstarted work and request cancellation of outstanding effects. A request leaves the outcome open until evidence arrives. |
| `finish` | Require successful obligations, no remaining waits or effects, matching evidence and current approval grants. |

Every decision requires a reason. Steering, changing criteria and approving
evidence have separate scopes. Enrollment with checks needs criteria scope too.
Stopping also requires cancellation scope. Use the existing pause and resume
commands for a temporary hold. A protected check names its verifier task, required
plain-text output, exact positive text and whether the original owner must
approve. The verifier must consume required named task outputs. Review at most
32 checks, 32 operations and 32 survivors, with at most 256 source tasks in
the combined closure. Evidence reads are limited to 16 MiB per review.
The preview shows up to 64 task rows within 400,000 encoded bytes.
The `additional` counts describe permission transitions and outstanding
entries beyond that window. Review the workflow pages for individual tasks.
The proof covers the complete affected set even when only a page is displayed.
An operation whose executor declares writes or unknown effects requires
`allow_writes` even if the task has no tools. The daemon checks the
recorded executor when carrying a task and the selected executor before
a new start. Permitting an effect does not grant filesystem access.

An enrollment conflict can include `details.requires_allow_writes_index`.
This decimal string gives the zero-based index in the proposed `operations`
when the daemon confirms the current selection and finds missing write
permission. Review that operation's external effects before deciding whether
to allow it. Other checks can fail first, including a stale generation or
an incompatible frozen task. Without an index, refresh the workflow and
executor choices before revising the decision.

New definitions admitted under the current direction can run without joining
the list of survivors. Settling them frees live slots. Renewal preserves the
objective and earlier spending. A redirect requires a new decision about which
work may continue. Releasing the last hold on old work lets automatic collection
check it again under the approved retention policy.

## Ongoing assessment

Use the direction preview and guide routes. Check `review.can_assess`. The
original owner needs steering, apply and `assess_workflow` permission, and
must use the current execution grant. For example, after choosing a direction
with no protected checks, replace the example capability and task ID.

```json
{"expected_generation":17,"decision":{"kind":"assess","check":"objective","reviewer":"review-model","sources":["challenge-task"],"round_limit":5,"stall_limit":3,"reason":"Check whether setup time explains the delay"}}
```

With protected checks, use an open check name. Choose a `model.generate`
operation in the current direction. Match its capability ID, operation and
generation in the session's `authoring` list and check `supports_assessment`.
An `assess` conflict with `details.reviewer_unsupported` set to the string
`"true"` means the model cannot return the required structured proposals.
Choose an eligible enrolled model or request another answer manually.

Select up to eight distinct evidence
tasks. A check can use 1–32 reviews in total, with a consecutive limit of
1–8 without progress. The limit includes reviews already admitted, even
when their replies arrive too late to use. For withdrawal send
`disable_assessment` with `check` and `reason`. Check
`review.can_withdraw_assessment` for the owner's current permissions.
The owner can still withdraw after a grant change or loss of an executor.
Both preview and submission require the exact workflow execution grant
and current executors to authorize further rounds.

An objective review can receive a frozen `method_choices` input listing
numbered uses and their purposes. The menu takes one of the 32 input slots
and at most 8,192 bytes. To commission one method, return `investigate`
with `{"kind":"activate_method","choice":1}` as the only change, replacing
1 with a number from this review. A library or queue change invalidates
the selection. Check the current numbers on each round. The daemon checks
the active grant, prerequisites, project access and reviewed effects again.
The decision, use consumption, alias map and new tasks share one commit.
Read the activation receipt with the use ID. A refused choice leaves the
use queued and the review spent. A proposal to finish still needs an owner.

The verifier, output name and exact positive value identify the result
being sought. Exchanging two check names disables both affected grants.
Authorize each reviewer again using the new name and a ceiling above the
rounds already spent on that result. A change to who may approve it
preserves the spending and the count of rounds without progress. Amending
other checks or the approver also keeps the unchanged reviewer's queued work
in view. A reply based on the earlier checks still needs a fresh review.
Replacing the criterion can clear the count of rounds without progress
while keeping the rounds spent. When several results disappear together,
each result introduced in that amendment inherits at least the largest
of those round counts, even when restoring an earlier verdict or changing
the name. Exact survivors keep their own accounts. Add an independent check
in a separate amendment before retiring another one.
The objective without checks has its own account, even if a protected
check is also called `objective`.

The assessment rows describe grants recorded under their original names.
After a name is reused, the earlier balance can survive outside these rows.
If the proposed total cannot cover another round, the authorized preview
returns a conflict with the decimal count in `details.assessment_rounds_spent`.
An absent count says nothing about the balance.

Two labels for the same result cannot authorize concurrent reviews.
Wait for an outstanding reply to close before reassigning its name or
requirement. Earlier decisions stay under the names used at the time.
A workflow keeps up to eight review names, including disabled ones.
Amending checks or reusing names can also retain up to eight displaced
balances across the workflow. Spending follows each amendment even if
the owner makes several edits before granting permission again. If an
amendment exceeds that space, only known balances can support further
grants. Freeing a slot later cannot establish how much the omitted
requirement spent. A grant that would erase a balance fails. The owner can still
direct work manually.

A review freezes up to 32 observations and a bounded manifest with named
inputs, relevant dissent, constraints, permissions and an omission count.
In a new review, each observation maps output names to frozen input names
in `output_inputs`. A separate `outcome_input` names a settled outcome when
one was supplied. Use those names to find the evidence. A link to a correction
or original outside the review says `{"outside_review":true}` and withholds its ID.
Missing required evidence or excess context parks that check. A running
task can still be preparing. The observation's `entered` flag becomes true
when the daemon commits intent to invoke the external capability. This
change supersedes a reply based on the earlier observation. It establishes
neither progress nor success. Uncertainty keeps the review waiting.

The reviewer may follow work it commissioned only at that definition
version. An owner's revision ends that implicit observation and prevents
a reply about the old version from editing its replacement. Select the
replacement explicitly to share its publication. The check's verifier and
the current dissent remain in scope when extending the grant.

The model returns `disposition`, `reason`, observed task IDs in `evidence` and a
`batch` at its frozen `expected_generation`. Cite one or more distinct IDs
exactly as listed in the observations. With no observations, return an
empty array. Keep explanations in `reason`. The generated schema requests
at most 256 Unicode characters so even four-byte characters fit the
1,024-byte admission limit. The daemon still checks the UTF-8 byte count
and citations independently. The schema fixes the generation and separates
these choices so a reviewer can generate a complete proposal in one reply.

- Use `investigate` for additions or future revisions and `repair` for a
  correction linked to a settled failure. Include at least one concrete edit.
  Start with the complete `capability` in `definition_example`. An entry in
  the list of permitted operations lacks the fields that identify a suitable
  executor. Change `exact_capability` and `operation` together when needed.
  In the task definition, list task IDs as strings in `dependencies` and map
  each ID to `success` or `settled` in `dependency_predicates`. Give each
  named output a byte limit, for example `"report": {"max_bytes": 2048}`.
  For a project task, include `execution` with the reviewed project
  generation. Choose `project` to request the configured defaults or
  `explicit` with settings, access (`none`, `read` or `write`) and tools.
  The proposal schema pairs `none` with an empty tool list. Explicit
  `write` requires `settings.allow_changes` to be true. Changing a field
  in an example cannot grant access. Admission still checks project
  settings, tools and authority for every new task.
- If the owner offered methods, `investigate` can instead select exactly one
  `activate_method` change. Use a number from this review's list. The next
  review can have a different list.
- Use an empty change list for `keep`, `ask`, `stop` and `propose_finish`.
  `keep` starts no work. The reviewer watches for a relevant change. A
  method offer alone does not run the method.

These recommendations cannot issue owner commands. A new task may use
observed dependencies or new aliases in the same batch. A workflow input
outside the snapshot requires a separate authorized edit.

A reviewer can revise a queued, unfrozen reader to use a distinct
observation if a required publication never arrived. A newly proposed
reader cannot require an output the producer already omitted. Extending
an active review under the same direction, reviewer and execution grant
can keep its unchanged, unstarted plans in view. Keep the prior sources
and select the plans' dependencies, correction targets and referenced
publications. The check verifier is already selected. These plans count
against the observation bound. Withdrawal ends this continuity.
Only an accepted replacement or withdrawal releases the old plan while
it is still pending.
Changing an alias or reordering claims cannot authorize the same operation
again. Enrollment counts attempts still running or uncertain at that point.
Already settled results can supply initial evidence without counting as
attempts. The daemon remembers every later measurement, including carried
tasks and manual work while review is disabled. Settlement, redirect and
expiry do not erase those attempts.
All checks on the workflow share this history.

Pending plans and entered operations share 256 comparison slots per workflow.
At capacity new reviews wait. A stopped copy can also retain earlier entries
whose origin cannot be distinguished. If the saved evidence cannot rule
out a repeat or identify which requirement received an earlier grant, the
hold applies across checks. Inspect the old decisions and use an authorized
manual edit for further measurements.

Read `review.assessments` to see each state, direction version, source, gap,
reason, spending and up to eight decisions in newest-first order. Look up
the returned task IDs individually. A reviewer explanation requires access
to its response publication. A stale response leaves a conflict and cannot
admit work. A newer observation can start one fresh review.

A complete reply that lacks a usable proposal can spend one more authorized
round on the same evidence. This includes a confirmed output limit and a
current investigation or repair that omits its changes. A reply cut short by
the limit cannot commission work, even if the last character closes a JSON
object. The reviewer gets a short explanation in `format_feedback`. Both rounds
count toward the limits. A second format failure waits for the owner.
A stale decision, denied operation or invalid citation cannot fund a retry.

A waiting check can coexist with independent work. If the reviewer itself
becomes uncertain, the assessment reports `waiting` and keeps its `source`.
Inspect that task. Continuing cannot release its response slot or refund
the round. Review the wait before continuing or withdrawing permission.

## Future changes and completion

Changes include `add`, `revise`, `remove`, `bind_input`, `stop`, `wait`, `resume`, `continue`, `finish`,
`adopt_correction`, `set_limits`, `renew` and `dismiss_admission`. Revise/remove carry the observed task version as well as the batch's workflow
generation. Supply a `dependency_predicates` entry for each dependency ID or alias.
Choose `success` for a successful producer or `settled` for any proven terminal
outcome. A required named publication still requires success even alongside
an optional input from the same producer. An already frozen start refuses revision. New definitions never rewrite retained
history. Required producer output and settled producer outcome are different input bindings;
missing required output keeps consumers queued. Definitions default to required.

A `wait` creates a workflow `pause` with a question and generation. To answer it, use a
change such as `{"kind":"resume","pause_generation":17}` with the observed pause identity
and the batch's current workflow generation. Unrelated edits and supplying missing input
preserve the pause identity. An absent or different pause conflicts. Exact retries still return
their original receipts. A separate `wait_question` describes a policy or model hold. The
`continue` change checks limits and reconsiders that hold after any explicit pause is answered.
A proposed model batch cannot release either hold. Singleton controls tolerate intervening
execution progress, but a later start, edit or hold change invalidates the decision.

The summary's `started_at` means the daemon froze the inputs. A queued task with this time
already has a fixed definition. Its `entered` flag records durable intent to call out. An
entered operation can finish while paused. Inspect the result or uncertainty separately.

For Stop, use the task's returned `stop_request_id` with one exact `stop`
change. A client can also choose its own retry key. Keep that key and
the original request for retries. Each task reserves one stop receipt.
A planner separately reserves a dismissal receipt. When ordinary admission
is full, submit the control by itself. A batch that combines controls or
adds work requires ordinary capacity.

The task can remain running with a pending stop or uncertain until
durable evidence establishes the outcome. An entered process without terminal evidence remains uncertain after restart and is
not silently repeated. Native writer claims remain held while its outcome is uncertain.

Correction adoption names a successful corrective task and optional version-guarded future input
redirects. The original failure/result remains inspectable. Each referenced output must be declared
by its producer, including optional outputs. A required-success binding cannot consume a failed
producer's partial output merely because a sibling binding accepts its settled outcome.

Set a model task's `actions` to `{"automatic_repair":false}` to enable structured future-work
proposals or use `{"automatic_repair":true}` to allow a [format retry](#correcting-a-proposal).

### Planning a single goal

For a single planner with no attached inputs and automatic completion,
the daemon asks for a short plan. The model supplies a nonempty `steps`
list or one `question` for the owner. A question pauses work. Each step
is a required worker. Workers use the planner's model unless the planner
selects an offered inspection.

| Step field | What the worker receives |
| --- | --- |
| `name` | A short local name. Use a unique word such as `draft`. The name `owner_goal` is reserved for the original goal. |
| `after` | A list of names in this plan. Each must succeed first. Its answer arrives under that name. An empty list means no predecessors. |
| `instructions` | The work for this step. Each worker also receives the planner's original instructions unchanged as the text input `owner_goal`. |
| `done_when` | A concrete condition to check and report. Every worker must return answer text, up to 65,536 bytes. |
| `use` | `answer` needs no tools. `same` keeps the planner's tools and access. `project` requests project defaults. `check` also requires a successful final process call. `inspect` asks the project's tool assistant to read files. |

Use `inspect` with an empty `after` list. Give it a specific file question,
then refer to the step by name in a later worker's `after` list to use
its answer. Only `read_file` is available. The next worker receives the
named answer, which may quote the files. The tool transcript stays with
the inspection. A required final check still runs on the primary model
after every inspection.

The daemon offers this option only when it can resolve the reviewed
selection, authorize the project read and estimate its cost within the
grant. A narrower path selection cannot enable a whole-folder inspection.
If the selected model changes before execution, review the project and
plan again. The daemon will not substitute a different model.

For example, a step named `review` with `after` set to `["draft"]` receives
the goal and the draft's answer. It cannot see the earlier steps that supplied the draft.
The goal counts toward the worker's input limit. Shorten an oversized
step instead of repeating the goal.

When a `project` or `check` step feeds only other `project` or `check`
steps, its instructions ask for a brief report of paths, results and
errors. Specify any detail the next worker needs in the step. The daemon
passes the full answer through. A final step or a step with a reader
that might lack file access keeps the ordinary reporting instructions.

Every dependency must refer to this plan. The daemon rejects the whole
proposal if it finds a cycle, a repeated name or an incomplete step.

The request gives the model a maximum step count and a choice of access
modes. The daemon counts the planner itself and earlier attempts against
the grant. Each worker has its own tool call limit. The planner sees that
limit alongside the step count so it can leave room to check and retest.
For each access mode the daemon estimates how many workers fit at the
configured maximum cost. It drops modes that cannot fit once and uses the
smallest remaining count, capped by free task slots. A plan mixing text
and commands can therefore have room to spare. If no worker fits, the
request allows only a question. Unknown costs are flagged in the request
and can still stop a worker at execution.

The daemon checks named steps against the saved request even when the
endpoint ignores its schema. It checks known costs again for the actual
workers before admitting the batch. A format retry gets a new estimate.
An estimate reserves nothing. Time can elapse and other work can spend
the grant before a worker starts.

The planner can request the selected project's tools even if it has no
folder access itself. A narrower directory selection cannot expand to the
whole folder through this shortcut. Control uses the workflow and project
versions from the original start. A settings change requires a new
decision. A saved input or a finish request alone cannot settle this goal.
The daemon retains the submitted plan and the assigned task identities.

#### Require the final project check

Set `actions` to `{"automatic_repair":true,"require_project_check":true}`
on the single required planner. Leave its inputs and outputs empty. Choose
the writable Podman project defaults or give the planner no tools and no
folder access. Preview and creation also check whether the actor can use
the project's default worker. The worker image needs an
[installed project check](#project-checks).

Use named steps. Include one `project` or `check` worker that depends
on every other project worker, directly or through successful predecessors.
It can be the only step. Control requires `project_check` on that worker
even if the planner chose `project`. Earlier `check` steps still require
successful commands. A text report can follow the check. The planner
cannot choose `same`, submit arbitrary edits or substitute a report for
the check. If no checked worker fits, the planner can only ask a question.

Workflow reads include `require_project_check: true` on every page of
this plan. This is the owner's requirement. Look at the final project
worker's result for evidence. A failed or stopped worker can be corrected
by adding one optional correction with the same model, execution settings,
inputs, dependencies and outputs. Adopt the successful correction to
satisfy the original obligation. Include redirects for every pending
consumer of the original result. Missing one would leave that worker
waiting permanently, so the daemon refuses the whole adoption. Changing
or extending the graph beyond this correction requires
a new goal. A stopped consumer with an already failed prerequisite also
needs a fresh goal because its fixed inputs cannot be redirected.
If planning ends with a question or an unresolved rejection,
start a new goal with the clarification. The read flags
`checked_goal_needs_restart` when planning has ended without workers.
Dismissal or resume alone cannot create a plan or satisfy the check.

### Planning edits

For attached inputs, changes to existing work or a separate finish
decision, the daemon supplies a bounded authoring snapshot and requests
a canonical `TaskBatch`. A provider that already emits typed batches can
also create required work or ask a question for a single goal without a required final check.
Start with `definition_example` to add a worker. Give it its own instructions.
The example has `actions: null`. To have a later task plan again, explicitly
give that task an action policy. Pass needed results through named inputs.
Ordering a task after another task alone supplies no content.
An `add` change requires an alias and a definition. When the planner is
the only task, its schema leaves out operations on other tasks. A `bind_input`
change supplies a typed value. Saving a plan as a value creates no work.
With automatic settlement a workflow can therefore complete without
running a worker. Check the admitted tasks and results before relying
on the outcome.
The model can request a wait. Only an authorized direct command can release the hold.
Plain result text never becomes commands. The immutable response and pending admission are retained
before control processes it. Accepted changes, source linkage and alias receipt commit together.
A restart or lost reply recovers that admission without issuing new children.

The canonical response is named `model_response`, with media type
`application/vnd.milkdrift.model-response.v1+json`. A structured-only response can have no
`final_text`; an action task that requires a named result should declare `model_response` instead.
Ordinary text responses may separately publish `final_text` with media type `text/plain`.

### Project checks

For a model task using one writable Podman project worker, declare a
required output named `project_check` with media type
`application/vnd.milkdrift.project-check.v1+json` and at least 1,024 bytes.
Use a model advertising this optional output and a
[prepared worker image](../../tools/project-worker/README.md). Proposal
permissions and `successful_command` are incompatible with this output.
The separate `command_results` excerpt is still optional.

The host offers `inspect_project`, `read_file`, `apply_patch`,
`inspect_changes` and `run_checks` on the same approved worker. Every
call uses one tool slot. Keep the final slot for checking. A plain answer
or spending the penultimate slot without a check triggers the check
automatically. A batch that would spend the last slot on other work or
edit after a check is refused before its first effect. A failed check
returns diagnostics while enough calls remain to edit and retest.
Uncertain effects stop the loop.

Success requires the installed checker to exit successfully and the
model task to finish. The host publishes a JSON object with
`schema_version` 1, `status` set to `passed`, the one-based `call`
and the worker artifact reference in `result`. The check applies to that
invocation. A later change to the directory can invalidate the result.
Inspect the operator's checker to understand coverage. Project contents
and check diagnostics go to the selected model.

### Command results

Unless selected for the [final project check](#require-the-final-project-check),
a `check` step requires the host's `successful_command` output. The host
publishes a JSON object with `call`, `tool` and `status` only if the last
process succeeded. A missing call, a failed final call or a prose claim
alone leaves the required output missing. The worker can repair and retry
within its tool allowance. A successful command does not prove which tests
ran or whether the worker satisfied a text criterion. Inspect the results
or use a protected requirement for independent verification.

A successful host model loop with a process tool also publishes `command_results`
(`application/vnd.milkdrift.command-results.v1+json`). Version 1 has
`schema_version: 1`, an ordered `commands` array and a `last_output` object.
Each row gives the call number, the zero-based tool index and the observed terminal
status. File tools have no row. An empty array records that no process ran.
A missing publication, including one from an older host, gives no such evidence.

By default `last_output` is empty. To share command output, explicitly declare
`command_results` with that exact media type and at least 2,048 bytes. The
host retains up to 8,192 bytes for the whole report, within the task's allowance.
For the last process it uses `worker_result` when present, otherwise `stdout`
and `stderr` when provided. Each value is either null for unavailable text
or a UTF-8 suffix in `text` with an `omitted_bytes` count. Each suffix starts
with a limit of 4,096 bytes and shrinks to fit the report. The host excludes
arguments, but program output can itself contain sensitive data. This publication
follows the same result access and assessment source rules as other named outputs.
An assessment can receive it as `command_results_N` with its task binding in
the manifest. Success describes a process exit. It cannot certify which tests ran.

For a completed `model.generate` task whose results are shared, the
observation includes `model_tools` with the available tool kinds. An empty
array means the model had no tools. Null gives no information about tool
access. Availability alone supplies no evidence that a call ran. Where
the same observation includes a full model response and byte-identical
answer text or provider metadata, the
[adapter](../../adapters/model-provider/README.md) may refer to that
response field in the prompt. The source bindings and artifacts stay intact.

### Correcting a proposal

Human edits and task starts invalidate stale model snapshots. Progress reports do not invalidate the
source task's own snapshot. Invalid/conflicted output retains a bounded decision reason. With
`automatic_repair:true`, control can admit a format correction for malformed output while its
original basis is current. The task keeps the same capability, tools and account.
For a single goal, the correction depends on the preceding planner and receives
the original `owner_goal` with only the latest rejected response as data.
The daemon checks the source's saved plan format before asking for another plan.
Named steps receive the original goal and their direct answers without the
rejected replies or correction instructions. Earlier proposals remain inspectable.
For a typed batch, the correction preserves caller inputs even when they
share a name with the rejected response.
For a malformed input binding, worker alias, edit target or project selection, the
daemon can include a fixed hint about the expected fields. It never
copies arbitrary decoder diagnostics into instructions. At the rejection
limit the workflow keeps the last rejection reason and waits without
scheduling another correction. Substantive changes, including input replacement, rule
out retrying an earlier proposal. Denied authority waits for a person.
Workflow reads expose decisions for source
tasks on their page, and selected task reads expose their admitting origin independently of paging.
An admission with `review_required: true` belongs to a settled planner from before the
upgrade. The response retains its original status and reason. Neither pending actions nor
automatic feedback may run from it, even when the response arrives after conversion.
An editor with current access can submit selected changes through the ordinary guarded batch
and include `dismiss_admission` naming that source. This also closes ordinary rejected proposals.
Dismissal leaves the response in history and cannot execute it or clear a separate pause.

`set_limits` supplies a complete limits object prospectively. Task, model-batch and elapsed-time
ceilings cannot fall below their retained consumption; increasing them never changes the underlying
grant. Continue does not replenish tasks, model batches, the rejected-response count, failed-lineage
spending or unresolved time. An accepted model batch that adds work resets the rejection streak;
automatic feedback itself does not. At a model-batch ceiling, already admitted work can run, but
another proposed batch is refused. Explicit waits and undecided admissions prevent finish, even
when every external task has settled. Feedback and dismissal may clear their own rejection wait;
they do not clear a separate pause accepted by a person.

The task's `tools` list may contain `{"kind":"read_file"}`, `{"kind":"write_file"}` or
`{"kind":"process","capability":{"id":"configured-tool","operation":"process.execute"}}`.
Only model tasks may use this catalog. Native file tools require declared read/write `paths`; process
tools select existing configured capabilities. The host rechecks authority at every model/tool call,
retains bounded feedback and uses one cumulative task reservation. Generic binary model inputs remain
unsupported; captured text and supported textual artifacts carry exact bounded content.

`active_execution_ms` is a shared cumulative allowance. Before external entry, the daemon reserves
the adapter's enforced attempt duration alongside all live reservations and previously observed
elapsed time. A task whose bound cannot fit is refused before entry, even if it might finish early.
Preparation without an enforceable duration is also refused. Concurrent clocks consume the same
allowance; restart and uncertain outcomes retain the open account. Reaching the limit requests a
stop, but only terminal evidence can establish that execution stopped. A client HTTP deadline is
not proof that remote physical work has terminated.

## Renew a workflow

Read `account` for the approved totals and revision, `limits` for the policy in
effect and `admitted_tasks`, `admitted_model_batches` and `active_execution_ms`
for amounts already used. `set_limits` can tighten or restore these three limits
within the approved totals. A further increase requires an independent actor
with `renew_workflow` for this workflow. The `can_edit`, `can_stop` and `can_renew` hints let clients show
each action separately. The daemon checks authority again on submission. A model proposal cannot contain a renewal.

Submit one change to `POST /v1/workflows/WORKFLOW_ID/changes`. Copy the
observed generation, account revision and `spending_currency`, including
`null` when no currency has been established. Give the reason in 1–4,096
UTF-8 bytes with some non-whitespace text.

```json
{"request_id":"review-2","expected_generation":17,"changes":[{"kind":"renew","renewal":{"expected_account":1,"tasks":64,"model_batches":0,"active_execution_ms":60000,"currency":null,"reason":"Measure the two clients independently"}}]}
```

All amounts are additional. At least one must be positive unless the
reviewer selects a new execution grant. Each request can
add up to 4,096 tasks, 4,096 model batches and 604,800,000 ms. Cumulative
ceilings and the account revision cannot exceed 9,007,199,254,740,991,
the largest safe integer shared by the clients. The same increment applies
to the approved and current limits, preserving any earlier reduction.
The `renewal` receipt keeps the actor, request and `before` and `after`
accounts. A retry must reuse the exact original request. A renewal leaves
holds, failure counts, charges and reservations in place.
It cannot add storage space or release an uncertain attempt.

The owner and reviewer can see the current `execution_grant`. When the
operator has issued a different eligible grant for that owner, the reviewer
also sees `offered_grant`. Copy the complete offer into `renewal.grant`
only to change the authority for future starts. Omit it to keep the current
grant. The four fields are `grant_id`, `grant_revision`, `grant_digest` and
`revocation_generation`. The two counters are unsigned decimal strings
without leading zeros so browser clients can return every digit.

The daemon rechecks the exact owner grant and its scope at admission.
A replacement in the same lineage needs a higher revision. The new
ceilings must cover existing commitments and occupied slots. They replace
the old ceilings. Existing starts keep their frozen grant and still need
permission at entry. The receipt includes `previous_grant` on a change.
An earlier proposal cannot use the new grant for automatic feedback.

## Reads, pages and streams

Discovery searches workflow and task titles, descriptions and authorized retained text results.
One request examines at most 4,000 workflow headers and fetches at most 50 task rows across
the whole search. A title or description match on a workflow needs no task rows.
When a task supplies the match, Control 3.24 adds `search_match` to that workflow's
summary. It gives the first matching task's `task_id` and `title`. Open the task
details when `result` is false or the result reader when it is true. The daemon
checks the task title and description before reading any output. Search stops at
the first match in each workflow, so other tasks may match too. An empty query
or a match on the workflow itself omits `search_match`.

Retained results can be large. After reading 2 MiB of text or attempting eight artifact
ranges, discovery finishes the current task before yielding to other requests. The last
task can add up to its full 2 MiB of text. Keeping its outputs together preserves matches
across output boundaries and requires access to the whole result. Small named results
also count toward the range threshold because each publication requires a permission check.

Follow `next_cursor` even when `items` is empty. A page may end within a workflow. Its
cursor follows the last task searched, even if the daemon fetched more rows. Stop asking
for pages to cancel a search. The page already dispatched can finish.
Cursors bind the daemon, actor, grant and search. A changed workflow can cause a generation
conflict during a page read. Restart the search to get a fresh view. Workflow task pages use
`next_task_cursor` and contain summaries without captured inputs. These live
pages can change between requests. Both item counts and encoded page bytes are
bounded. Refetch from the beginning after edits when a consistent current view matters.

Discovery and workflow reads count retained detail in `task_count` and
settled tasks with only compact evidence in `expired_tasks`. Collection
advances the workflow generation while preserving `updated_at`, cumulative
admissions and spending. Expired detail leaves task pages and search.
Reading that task or its result returns the same 404 as an unknown ID.
The original create and change receipts still support exact replay and
conflict detection. They can still contain submitted text.

A selected task contains its definition and frozen input provenance. Frozen text and combined
result text have explicitly labelled 16 KiB previews; their digests refer to complete content.
Search, preview and combined download check access to the result's artifact metadata and
named outputs. A restricted result cannot match on the text of one accessible output.
A result match can fall outside the preview or in the response details. Open
the task again to check current access before offering its contents.
When a model publishes named `final_text`, the result preview and complete text download put that
answer first, followed by the remaining textual artifacts in retained order. Canonical response and
tool evidence remain available; clients do not parse provider JSON to extract a different answer.
`result_restricted` preserves permitted task-state inspection while indicating inaccessible output.
The explicit result route still refuses unauthorized output reads. Captured inputs also recheck
current artifact permissions; restricted previews and digests are withheld. Non-UTF-8 declared text
sets `text_unavailable` while retaining task state, artifacts and the complete byte digest. Complete
result text permits 2 MiB of artifact content plus bounded separators; individual immutable artifacts use `/v1/artifacts/{artifact}/content` and bounded ranges.

The workflow stream uses authenticated fetch, not native EventSource with a token in its URL.
It sends `workflow_changed` invalidations every two seconds; clients coalesce a session refresh with
their visible page and selected workflow refresh. Session refresh also updates the shared name when
no workflows exist or discovery fails. A checked name generation cannot replace newer metadata,
and late responses after disconnect or replacement are discarded. It is not a replayable task
journal. The connection has a finite lifetime. On reconnect,
`Last-Event-ID` is checked against actor/grant/daemon binding; an old daemon incarnation yields
`resync_required` and a fresh authorized snapshot is required. Revocation/expiry closes the stream
with a useful forbidden state. Queue/connection saturation refuses admission explicitly.

## Independent host and administrative routes

Health/readiness, capability catalog, current authority, peer administration and immutable artifacts
remain scoped public operations. `/v1/invocations/prepare`, `/v1/invocations`, request lookup,
inspection, observations, output and cancellation retain the independent execution-host path.
`/v1/resources` retains managed-resource generation checks, deployment verification and protected
resource holds. Task creation does not bypass those independent guards. See the
[daemon](../operations/daemon.md), [authority](../operations/authority.md),
[peer](../operations/peers.md) and [managed Linux](../operations/managed-linux.md) guides.

Old graph import/run/revision/proposal/controller/layout/learning/publication routes and their
readers are removed. There is no compatibility execution engine or conversion endpoint.

## Browser hosting

Configure exact allowed origins in `serving.browser_origins`. A mismatched origin is refused;
preflight explicitly allows bearer/identity headers and supported methods. Credentials are not
cookies. Standalone static hosting needs no CLI or filesystem access. Loopback HTTP is the local
development exception. Phone/LAN use requires browser-trusted HTTPS for the static site and daemon
proxy; forward authentication headers and disable SSE buffering. Physical phone and deployed proxy
behavior require separate qualification. See the [web setup](../../apps/web/README.md).

Saved browser profiles retain endpoints, identity pins and local selection IDs. Older profiles keep
their label only as a disconnected cached name until authentication replaces it with the daemon's
name. Disconnected names are labelled as cached. A failed cache write is reported separately while
the authenticated session continues to show the current daemon name; browser labels never become
rename commands. The browser retains no credential in that profile.

[Current versions](versions.md) are checked against their owning constants.

## Canvas source reads and authoring guards

Workflow reads include bounded `supplied_inputs` previews from the daemon-owned shared values.
Selected task reads include the currently supplied values referenced by that task, independently
of its `frozen.inputs`. Each map value distinguishes available, restricted and expired sources;
an absent key means a value has not been supplied. Text previews share a 64 KiB budget and each
value is bounded by the existing 16 KiB task-input allowance. A truncated preview is explicitly
marked and cannot be treated as the complete source for replacement.
`TaskRead.inline_inputs` projects inline values and captured-upload provenance from the owning task
definition under the same bounded, authorized read rules. A fresh client uses it to reconstruct
inline source cards; `frozen.inputs` remains the separate evidence of what a started task consumed.

Task results retain the legacy artifact list and add `outputs`, keyed by actual named publications.
Each accessible entry includes the exact artifact, retained media type and byte count. A result
preview is presentation only and is never an input artifact. An output need not have been declared
in the historical producer definition; future binding admission still validates the retained
publication, outcome rule and current authority through the shared task path.

Use the result's `follow_up_output` as the name in a required `task_output`
binding for a manual follow-up. For an editor reading a completed result the daemon
selects a plain-text `final_text` even alongside provider metadata. A sole named
text output also qualifies. A null value means no shortcut is available, including
when the combined text cannot be decoded. A restricted result stays hidden.
The next task needs its own executor choice and permissions. Admission checks
the binding again when the client submits the change.

Each authoring choice advertises `supports_actions`, `supports_tools` and `supports_file_tools`.
These describe technical support. The actor still needs a grant and the task must opt in.
A text answer can be used in a manual follow-up even when proposals are unavailable.
The daemon refuses unsupported tools or proposals before accepting a new task or revision.
A client reading a session without these flags treats the options as unavailable.

For each generation, `side_effect` describes the executor's declared external
effects as `none`, `read_only`, `idempotent_write`, `non_idempotent_write` or
`unknown`. Use `requires_allow_writes` to show when the operation itself
requires explicit write permission in a direction. Tools and project files
have separate access checks. A true `supports_assessment` means this model
generation accepts the structured request for [ongoing assessment](#ongoing-assessment).
The workflow owner still needs to authorize review separately.

A new or revised task may include `authoring_generation` to bind its composition choices to the
observed registered generation. A stale or unavailable contract refuses the entire request before
acceptance. The guard does not become another stored capability selector. Exact accepted request
replay is resolved before rechecking authoring metadata, so upgrading an adapter does not invalidate
old receipts. Omitting the guard preserves the existing programmatic request shape.
