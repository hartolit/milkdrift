# Operator CLI

`milkdrift` submits ordinary tasks to a running daemon, discovers permitted work and reads retained
results. The daemon keeps working when the CLI exits. The CLI uses the
[control client](../../crates/control-client/README.md) and never opens the daemon database.
Start with the [operator recipe](../../examples/operator/README.md) for a fresh private installation.

If the daemon refuses a change at an active limit, the CLI identifies
the affected resource. Check for outstanding work or executor cleanup
before retrying. Narrow a large batch if it cannot fit. Workflow renewal
does not change the [host limits](../../docs/operations/daemon.md#configuration-and-startup).

To return after a lost reply, look up the original request with
`milkdrift workflow receipt REQUEST_ID`. You can also search by a phrase
in the answer with `milkdrift workflow list --search "phrase"`.
If you see a cursor, repeat the same search and project options with
`--cursor CURSOR`. A page can end before any matches. If a read conflicts
while the workflow changes, repeat the search from the first page.

Use `milkdrift workflow show WORKFLOW` to see waits across all pages.
A paused task can still need an input or a producer. Use
`milkdrift workflow capacity` for current totals across workflows.
Each charge includes the protected amount printed beside it. Without
detailed daemon health access, the CLI explains why the sample is
unavailable and the JSON command returns a null value.

For a [storage manager](../../docs/operations/authority.md#storage-management),
`workflow capacity` shows the daemon ID, storage generation and maximums.
Save the [increase request](../../docs/reference/control-api.md#increase-storage)
and run `milkdrift workflow increase-capacity FILE`. To recover a lost
response use `milkdrift workflow capacity-receipt DAEMON_ID REQUEST_ID`
with the original actor. Both commands return `workflow.capacity-receipt`
in JSON mode. Read capacity again to see the latest totals.

With a retention manager credential, [preview the period](../../docs/operations/daemon.md#review-workflow-retention)
with `workflow preview-retention` before using `workflow set-retention`.
Save the original preview privately and record the request ID for
`workflow retention-receipt`. A change applies across the daemon.
Expired details leave task lists and search. Original receipts can still
contain text submitted with those tasks.

## Review an allowance or replace the execution grant

`workflow show ID` reports spending, active limits and approved totals.
For an increase beyond the approved account, use a separate credential
with renewal permission. Check the workflow generation and account
revision, then supply those values and the additional amounts.

```sh
milkdrift workflow renew WORKFLOW_ID --generation 17 --account 1 --request review-2 --tasks 64 --active-execution-ms 60000 --reason 'Measure both clients'
```

Include `--currency` when the inspector reports one. Increasing the amounts
alone keeps the same execution grant. If a separate grant has been issued,
`workflow show ID` displays the offer to the authorized reviewer. Compare
it with the current grant. To replace the permissions for new starts, copy
all four offered values into the same `workflow renew` command using
`--grant-id`, `--grant-revision`, `--grant-digest` and `--revocation-generation`.
Omit the amounts to change just the grant. Keep the reason, workflow
generation, account revision and request ID.

Tasks with a recorded start keep their original grant. Renewals preserve
spending and holds. After a lost reply, use `workflow receipt review-2` or
repeat the exact command, including the original grant values even if
`workflow show` now lists a different offer. An accepted replacement's
receipt shows both grants. See the
[renewal contract](../../docs/reference/control-api.md#renew-a-workflow).

## From an instruction to a result

With an authenticated daemon, start one task using its sole available executor. If several are
available, use `workflow capabilities` and choose the advertised capability ID with `--agent ID`.
The command derives a title from your instructions. An optional UTF-8 file supplies one unambiguous
text input. The example uses a model.

```sh
milkdrift --json --command-id manifest-review-1 workflow start 'Identify the dependencies in this manifest' --text-file Cargo.toml
milkdrift --json workflow receipt manifest-review-1
milkdrift --json workflow list --search dependencies
milkdrift --json workflow show WORKFLOW_ID
milkdrift --json workflow result WORKFLOW_ID
```

The receipt maps `work` to the task ID. After reconnecting, list and show reveal current work,
the wait question and task IDs. Read the result after settlement. Human output separates a
model's answer from the rest of the response. JSON keeps the combined preview, truncation flag,
digest and artifact identities.

## Delegate a workflow

Use `workflow capabilities` to find a model with **Task proposals available**.
Give it the objective in one command. Replace `planner` with that model's ID.

```sh
milkdrift --command-id dependency-review workflow start --delegate --agent planner \
  --text-file Cargo.toml 'Review the dependency groups and recommend simplifications.'
```

The receipt's `work` task can propose more tasks and connect their results.
The daemon checks each proposal against the workflow's permissions and limits
and runs accepted work automatically. `--delegate` also authorizes
[automatic format corrections](../../docs/reference/control-api.md#correcting-a-proposal)
that spend the same allowance. Later tasks can use tools and files allowed
by the workflow grant, even when the planner itself has no tools.
Use [project preview](#work-in-a-project) to check the first task's access.
For [one goal without attachments](../../docs/reference/control-api.md#planning-a-single-goal),
the model can name steps and dependencies without copying project settings.
The daemon limits the step count using available slots and known worker
costs. A format retry spends part of that same allowance.
If you need tests, include the expected result in the goal and inspect what ran.

Use `workflow show WORKFLOW_ID` to see proposals, waits and task IDs, then
`workflow result WORKFLOW_ID TASK_ID` to read a result. The workflow can
finish when all tasks have settled, required work is satisfied and no hold
or undecided proposal remains. [Ongoing review](#authorize-ongoing-review)
requires separate authorization.

## Use a shared method

Start with `milkdrift method list` and `milkdrift method show METHOD`.
Prepare a [selection](../../docs/reference/control-api.md#shared-methods)
for an existing workflow. Preview it before committing a use.

```text
milkdrift method preview selection.json
milkdrift --command-id compare-one method submit queue.json
milkdrift method receipt compare-one
milkdrift method uses --workflow WORKFLOW
milkdrift method activate USE_ID --expected-version 1
milkdrift method receipt USE_ID
```

`submit` reads the command object alone. For a new queue entry, include
`kind` set to `queue`, `expected_version` zero, the `selection` object and
the preview's `interface` and `envelope`. Keep the request ID for recovery.
The activation uses the returned use ID. Review its exported task IDs
before connecting later work. Use `method withdraw USE_ID --expected-version 1`
to discard a waiting first version. A library owner can inspect
`method uses --method METHOD` before submitting a `save` or `delete`.

If a change hits `method.receipt_entries` or `method.history_bytes`, a
waiting use still has room for withdrawal. Read its current version with
`method uses --workflow WORKFLOW`. If the reply was lost, look up the
withdrawal request ID with `method receipt` before trying another change.

## Work in a project

Look up a permitted directory on the selected daemon. Attach it once and use
the returned project ID. The following example assumes generation 1 and a
configured model called `reader` with native file tools.

```sh
milkdrift project directories
milkdrift --command-id attach-notes project attach Notes /work/notes
milkdrift project receipt attach-notes
milkdrift project show PROJECT_ID
milkdrift workflow start 'Summarize the brief' --agent reader --project PROJECT_ID --project-generation 1 --preview
milkdrift --command-id read-notes workflow start 'Summarize the brief' --agent reader --project PROJECT_ID --project-generation 1
milkdrift workflow list --project PROJECT_ID
milkdrift workflow list --earlier
```

Check the preview's paths and tools before submitting. If settings change,
review the new generation. Use `project preview FILE` for explicit settings
and named inputs. A follow-up consumes the selected answer without inheriting
the first task's tools. See the [request fields](../../docs/reference/control-api.md#project-folders).

Run `milkdrift project environments` to find an installed worker. For example,
if the listed capability is `managed.slotbook.worker` at generation 1, use
the following command to select read-only access for future tasks on a
project still at generation 1.

```sh
milkdrift --command-id use-worker project settings PROJECT_ID --expected-generation 1 --environment podman --capability managed.slotbook.worker --operation workspace.execute --environment-generation 1
```

The worker sees the entire directory at `/project`. Add `--allow-changes`
only if you intend to allow edits to the real files. Review the returned
project generation before starting a task.

### Offer a tool assistant

On Linux, run `workflow capabilities` and choose a model with **project
files available**. To offer it for future inspections, include
`--tool-assistant reader --assistant-generation 2` in `project settings`,
using that model's ID and generation. Send the full environment and
changes choice each time. Omitting both assistant flags turns it off.

Review the new project generation with `workflow start --delegate` and
`--preview` for a single goal without attachments. The planner can ask
the assistant to read files directly on the daemon host, even when an
installed worker runs in Podman. The assistant can receive the goal,
inspection instructions and contents of files in the folder. It can
return a finding to another task. The main model still handles required
project checks. See [running two models](../../docs/guides/local-model-endpoint.md#reuse-a-tool-helper-and-a-second-model).

## Require a project check

Use `workflow start --check-project` for one model task that must pass the
worker's check to succeed. Choose a model with **project checks available**
in `workflow capabilities`. The project needs a writable Podman worker
with [project tools and a checker](../../tools/project-worker/README.md)
installed in its image. Review what the checker tests before relying on
the result. This example assumes project generation 2 and a model called
`builder`.

```sh
milkdrift workflow start 'Fix the failing interval tests' --agent builder --project PROJECT_ID --project-generation 2 --check-project --preview
milkdrift --command-id fix-intervals workflow start 'Fix the failing interval tests' --agent builder --project PROJECT_ID --project-generation 2 --check-project
```

Verify the preview shows the intended folder, write access and required
check. The model can inspect files, edit and retry failing checks within
its tool allowance. A passing check ends editing. The submission receipt
confirms acceptance. Inspect `workflow show WORKFLOW_ID` for the outcome
and `--json workflow result WORKFLOW_ID` for the `project_check` output.

To let the model plan the work and still require a passing check, add
[`--delegate`](#delegate-a-workflow) to both commands. Describe one goal in
the instructions and leave out `--text-file`. Choose a model that can also
propose tasks. The preview should show write access through the project's
default Podman worker and say the final worker must pass the check.
Use `workflow show WORKFLOW_ID` to find the final task, then inspect
`--json workflow result WORKFLOW_ID TASK_ID` for its `project_check`
output. The planner's response alone cannot confirm a passing check.

If `workflow show` says no worker can complete the check, review the goal
and any planning question. Include the answer in a new `workflow start`
with both flags and a new command ID. Resuming a pause only releases the
pause. Once the plan is accepted, keep its tasks and connections intact.
A correction for a failed worker must retain its access, inputs and
required results.

## Pause and return

Use `milkdrift workflow pause WORKFLOW "Check the proposed direction"`. Run
`milkdrift workflow show WORKFLOW` to see the question, frozen starts and recorded entries.
Answer that decision with `milkdrift workflow resume WORKFLOW PAUSE_GENERATION`. Use the number
next to the question. A later pause has a different number. Supplying input leaves a pause in
force. A pending stop or policy hold can still prevent entry. After a lost reply look up the
original command identity before sending a fresh request.

## Check an existing peer execution

Use `milkdrift workflow task WORKFLOW TASK` to see the peer request.
With the [reconciliation grant](../../docs/operations/authority.md), run
`milkdrift workflow reconcile WORKFLOW TASK` to ask the peer about that
same operation. Read the task again after the receipt. An unreadable or
unconfirmed outcome keeps its holds. Even a confirmed success can lack
usable content.

## Review a change of direction

Ordinary tasks and follow-ups need no enrollment. When a workflow needs a shared objective,
inspect `workflow show WORKFLOW_ID`. It shows your permissions, recent accepted request IDs,
the next decision, spending and any outstanding effects on this page. Use the cursor to
inspect more tasks. After enrollment the same view shows the objective, reasons, challenge,
protected checks, current approvals and earlier approvals reopened by a change.
The remaining allowances show how much of each current workflow limit is
unused. Other holds or host limits can still prevent a start.

For an open check, use the displayed `workflow task` command to review the
verifier's frozen inputs, even if it is on another page. Read the result
when available. A completed verifier can still report a negative verdict.
The visible answer and combined preview can contain text from other
publications. Find the check's exact output name under `outputs` in
`milkdrift --json workflow result WORKFLOW VERIFIER`. Use its `artifact_id`
with `milkdrift artifact get ID --output NEW_FILE` and compare the file with
the required text, including whitespace. If the daemon refuses an approval preview, refresh
`workflow show` and check your grant, any owner restriction and the exact
sources and verdict before reviewing again.

Put **one decision** in a JSON file. For example, to redirect an enrolled workflow after a
review, replace the example task IDs with the IDs of a completed challenge and an independent
calibration task. Include any prerequisites of the calibration in `carry`. An empty list holds
all earlier work. Use `null` for `dissent` if there is no challenge.

```json
{
  "kind": "redirect",
  "objective": "Compare the two client traces",
  "reason": "The server measurement omits client delay",
  "dissent": "review-task",
  "carry": ["calibration-task"]
}
```

Use the workflow generation you reviewed. Choose a new output file in a private directory.
The preview displays each affected task's old and proposed permission, declared paths,
recorded entries, evidence and checks. Review those effects before confirming the guide
command. Already entered effects can finish and stay charged.

```sh
milkdrift workflow show WORKFLOW_ID
milkdrift workflow preview-direction WORKFLOW_ID redirect.json --generation 7 --output review.json
milkdrift workflow guide review.json --request compare-2
milkdrift workflow receipt compare-2
```

Omit `--output` to inspect without saving. The proof stays in the saved file, including in
`--json` mode. Keep that file private and retain the exact `--request` ID separately.
For a noninteractive submission, add `--yes` after reviewing the preview. If the reply is
lost, check the receipt on the original daemon as the same actor. To replay, use the same
file and request ID. A changed workflow can invalidate the preview. Read the new generation,
review its consequences and use a fresh request ID for a new decision.

Use this same preview and guide procedure for each decision. Every decision needs a
`reason`. The [control API](../../docs/reference/control-api.md) describes the wire format.

| Decision kind | What to review |
| --- | --- |
| `enroll` | Give the `objective`, `operations`, `checks` and initial task IDs to `carry`. For each operation select the `capability`, `operation` and `generation` from `workflow capabilities` and specify `allow_tools` and `allow_writes`. |
| `assess` | Authorize ongoing review of a `check` by one enrolled model. Choose the `reviewer`, task IDs in `sources`, total `round_limit` and consecutive `stall_limit` without progress. |
| `disable_assessment` | Name the `check` to withdraw permission for future rounds. Earlier effects can still settle. |
| `redirect` | Replace the objective and name only independent earlier work to keep. A writer cannot carry forward. Prior approvals reopen. |
| `amend` | Replace the complete `checks` list, including unchanged requirements, with permission to change criteria. Review each check's `name`, `verifier` task ID, `output` name, exact `positive` text and `owner_approval` flag. |
| `attest` | Supply the `check` name. Inspect the verifier's frozen inputs with `workflow task` and its result with `workflow result`. Approval requires direct authority and can be reserved to the original owner. |
| `stop` | Withdraw future work and request cancellation of remaining effects. Inspect settlement separately. Use `workflow stop WORKFLOW TASK` to request cancellation of just one task. |
| `finish` | Resolve outstanding work and approve every protected check against its current evidence before requesting completion. |

### Authorize ongoing review

For one more answer, use [follow-up](#continue-from-an-answer). A task with
proposals enabled can submit a batch of changes to future work. Ongoing
review gives a model repeated opportunities to inspect evidence and request
more work within your limits. The original owner needs the current workflow
grant and permission to assess, available with the `workflow_assessor` preset.

1. Inspect `milkdrift --json workflow capabilities`. In `value.authoring`,
   match the capability ID, operation and generation. Choose a reviewer with
   `supports_assessment` set to true. Read `side_effect` for each operation.
   When `requires_allow_writes` is true, enrollment requires you to accept
   writes even with tools off. This includes providers with unknown external
   effects. File access and tools require separate permission.
2. If the workflow has no direction, preview and submit an `enroll` decision
   with those operations and the tasks to keep. This establishes the objective
   and permissions. Review is still off.
3. Refresh `milkdrift --json workflow show WORKFLOW_ID`. Check
   `value.review.can_assess` and use the new generation to preview a separate
   `assess` decision. Replace the model and evidence IDs below. With protected
   checks, replace `objective` with an open check name.

```json
{
  "kind": "assess",
  "check": "objective",
  "reviewer": "review-model",
  "sources": ["calibration-task"],
  "round_limit": 3,
  "stall_limit": 2,
  "reason": "Check the delay estimate against the calibration"
}
```

Submit the saved preview with `workflow guide` only after reviewing its
consequences. The [total limit](../../docs/reference/control-api.md#ongoing-assessment)
includes earlier rounds. Return to `workflow show` for the evidence gap,
spending, review source, recent decisions and admitted task IDs.

## Continue from an answer

When the first task completes, add another task to the same workflow. This command **submits**
the new task. It uses the original model if it is still available at the same generation.

```sh
milkdrift --json --command-id manifest-review-2 workflow follow-up WORKFLOW_ID 'Which dependency should we review first?'
milkdrift --json workflow result WORKFLOW_ID SECOND_TASK_ID
```

Use the second receipt's `work` ID for the result. For a workflow with several tasks, specify
`--from TASK_ID` on a follow-up. A single visible task on a partial page
is insufficient. If you omit the task, the terminal shows the retained
results available on the current page and how to ask for a specific one.
A result offers a follow-up command when the daemon identifies a readable
publication for that action.
Use `--agent ID` to choose another model or to continue from a process report. Follow-up
requires permission to edit the workflow. The daemon identifies the answer available to
your account in `follow_up_output` on the JSON result.
The new task receives that named artifact directly. Tools, project folders and automatic
proposals stay off. If the field is null, the shortcut submits nothing. Inspect the source with
`workflow task WORKFLOW_ID TASK_ID`. For other permitted connections use `workflow edit`.

Give each submission a stable command ID. Otherwise the CLI generates one and includes it in its
JSON envelope. If a reply is lost, check `workflow receipt COMMAND_ID` first. Repeating an ID with
changed content or a different generation conflicts. A fresh follow-up reads the current generation,
which can already have advanced after acceptance. Use the receipt to recover the original decision.

## Submit and return to work

`workflow capabilities` reports the daemon identity, current actor, effective limits and configured
task choices. `workflow upload FILE --request ID` captures at most 16 KiB of UTF-8 file bytes.
The daemon also checks the combined instructions and selected inputs before task admission. Put the returned input
identity into a typed create request, then use `workflow create FILE`. The daemon allocates workflow
and task identities and returns their durable receipt. The [control API](../../docs/reference/control-api.md)
owns the JSON request shapes; the [Svelte client](../web/README.md) provides the same ordinary path.

For verification use the original protocol version and the JSON as sent to the daemon.
A typed client may have filled in fields omitted from a local file. If you have only the
request ID, use the receipt command. Neither lookup starts work.

| Need | Command |
| --- | --- |
| Discover work without a saved ID | `workflow list --search TEXT --limit 50` |
| Inspect a workflow and its task page | `workflow show WORKFLOW`; use `--cursor CURSOR` for another page |
| Read selected instructions and frozen inputs | `workflow task WORKFLOW TASK` |
| Read retained output | `workflow result WORKFLOW [TASK]` |
| Add a model task using a completed answer | `workflow follow-up WORKFLOW INSTRUCTIONS [--from TASK] [--agent ID]` |
| Recover a lost acceptance reply by ID | `workflow receipt REQUEST_ID` |
| Verify the original JSON without submitting | `workflow verify-receipt ORIGINAL.json --protocol 3.3` for a create, adding `--workflow WORKFLOW` for an edit |
| Change future work | `workflow edit WORKFLOW FILE` with an exact request ID and observed generation |
| Review a complete future batch without submitting | `workflow edit WORKFLOW FILE --preview` |
| Request cancellation | `workflow stop WORKFLOW TASK`; inspect the resulting state to establish whether it stopped |
| Inspect the installation | `daemon readiness`, `health`, `authority`, `capability`, `provider` |
| Read the shared daemon name and its generation | `daemon name` |
| Rename the daemon for every client | `daemon rename NAME --expected-generation N --request-id ID` |
| Recover an accepted rename | `daemon rename-receipt REQUEST_ID` |
| Use an independent execution host | `invocation prepare`, `start`, `lookup`, `show`, `observe`, `cancel` |
| Retrieve immutable artifacts | `artifact metadata`, `artifact get ARTIFACT --output NEW_FILE` |
| Operate configured infrastructure | `peer` and `resource` command families |

Use family `--help` for exact arguments. Started definitions are immutable. An edit can supply a
missing input, add work, revise an unstarted task, request a stop, or explicitly adopt a successful
correction. Queued work with a start timestamp already has frozen inputs awaiting safe entry.
`uncertain` means a possible external effect lacks settlement evidence.

The daemon owns its display name. Read `daemon name`, then use the returned generation in
`daemon rename`; the separate configuration permission is required even when the actor can edit
workflows. The CLI authenticates to read the daemon identity and binds the rename and receipt request
to that identity. Duplicate display names are allowed, so continue selecting the intended endpoint.
A rename affects other clients and persists when the daemon restarts. The operator's configured name
seeds absent metadata and does not overwrite a saved rename.

Keep the request identity, name and expected generation after an interrupted rename. Use
`daemon rename-receipt` or repeat those exact arguments. The CLI never replaces a stale generation
with the current one, and it never automatically retries a rename. A later rename can supersede the
name recorded in an earlier receipt; read `daemon name` for the current value.

Use `workflow edit WORKFLOW changes.json --preview` before submitting a batch. It displays the
exact request together with the current workflow generation and each guarded task's version and state.
The preview is a read: it does not validate authority for the proposed actions, reserve work or
change stale guards. If a human or model changed the workflow, inspect `workflow show` and
`workflow task`, review the affected definitions, then deliberately create a new request with
current guards. The daemon either accepts every change atomically or refuses the batch.

One batch can add parallel tasks with local aliases, set required/optional input policies, consume
a failed task through `settled_outcome`, revise future dependencies, supply missing inputs and
adopt a successful correction with explicit version-guarded consumer redirects. For each task
in `dependencies`, set the matching ID or alias in `dependency_predicates` to `success` or
`settled`. The latter accepts any proven terminal outcome. Required output bindings still
require producer success. Correction adoption preserves the failed original and
started consumers' frozen inputs. Use an explicit `finish` change for completion, `wait` for a
decision, `resume` for a named pause and `continue` to reconsider a separate policy hold.
Workflow inspection exposes the shared cumulative limits. Resume never resets prior spending.
Use `set_limits` to change complete finite ceilings prospectively. `dismiss_admission` closes a
response decision and can share a batch with explicitly reviewed replacement changes; it preserves
the model's immutable result and grants no additional capability. `workflow show` reports the
current wait question, cumulative task/model admissions, elapsed execution and source-response
decisions for that task page. Task definitions opt in to model actions with `actions` and select
their exact native/process tool catalog with `tools`; plain model text alone never schedules work.

## Automation and recovery

Use `--json` and an overall `--timeout-secs`. Task create/edit identities are inside their typed
JSON documents; the global command ID identifies the CLI record and other maintained command
families. A successful submission establishes acceptance, not task completion. Safe reads have
bounded transport retries, while mutations are sent once. Ctrl-C or a deadline ends the client's
request and observation; it does not cancel daemon work.

A timeout can follow durable acceptance. Preserve the exact body and identity for replay. Changed
reuse conflicts; a new identity expresses new work. After a complete client restart, authenticate
and use list/search to rediscover work. Ordinary tasks need no local recovery file.

Independent invocation preparation still uses an explicit private request file because its exact
host/caller-bound request is its replay contract. Input preparation checks every local file before
upload, then checks its bytes again before sending. Preserve `input.uploading` and `input.uploaded`
records if preparation fails partway. Repeat with the same host, actor, request identity, order and
original bytes. Already accepted uploads remain retained and consume capacity.

Artifact downloads verify full size and digest before publishing to a new destination. The CLI
uses private staging and refuses to overwrite a file, directory or symlink. Failure cleans staging
without deleting another writer's destination. Unix staging is `0700` and files are `0600`;
publication syncs the parent directory. A sync or cleanup failure remains explicit, including when
the file was published but durability is unconfirmed. Keep the output parent and its ancestors under
operator control. Forced termination can leave staging behind.

## Contribute

`main` owns arguments and the overall deadline; `session` owns the authenticated client.
`command/workflow` is a thin task protocol caller. Input preparation, staged output, error mapping
and observation framing have their own modules. Workflow semantics belong to the daemon.
The production parser checks maintained command examples, CLI child tests exercise framing and
local failures, and daemon integration tests exercise real durable operations. Follow the
[verification policy](../../docs/development/workflow.md#choose-verification-for-the-change).
