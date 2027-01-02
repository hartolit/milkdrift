# Milkdrift web client

Connect this standalone Svelte client to a Milkdrift daemon to submit a task, watch its actual
execution and return to its retained result. The daemon owns admission, execution and history.
The browser can close while work continues. A fresh browser needs the daemon URL and scoped bearer
credential; it learns the daemon's name and identity from its authenticated session and discovers
permitted workflows without a recovery file or a previously known workflow ID.

## Start with a goal

Choose **New workflow**, describe the outcome and check **Model or agent**.
For one task, choose **Start workflow**. You can read the result later and
choose **Follow up on this answer** to use it in another task.

To let the model plan the work, select **Delegate this workflow** before
starting. This option appears on the first task for models that support proposals.
For example, ask “Develop a Rust approach to learned animation.” The model
can propose tasks and connect their results. The daemon checks each proposal
against the workflow’s permissions and limits. It can start or change tasks,
request stops and finish the workflow without asking again. Later tasks can use
permitted tools and files even if the first task uses none.

Some endpoints reject proposals and tools in the same request. For these
models, set the planner's **Task access** to **No project folder or tools**.
Choose the project and describe the outcome. Workers can inspect the
files using project defaults. For a [single goal without attachments](../../docs/reference/control-api.md#planning-a-single-goal)
the model names the workers, the answers each one needs and what to check.
Milkdrift tells it how many workers fit the remaining limits. Allowing
more tool calls per worker can leave room for fewer workers.
It can request a command check when the project can run programs. Look for
test output after the last edit. A successful command might only have saved
a file. A command printed in the answer is no proof that it ran.

Delegation turns on **Retry proposals with an invalid format**. Clear it to
review malformed proposals yourself. A retry uses the same model, tools and
budget. A failed build still needs a task or tool call that can fix and retest it.
By default, the daemon waits for all tasks to settle and any holds or unresolved
proposals to clear. Required work must succeed or have an adopted correction.

To have a model reassess the objective as results arrive, set up
[ongoing review](#let-a-reviewer-continue-while-youre-away) separately.
You choose the evidence, permissions and round limits.

## Connect and work on the canvas

The daemon owns its name. **Daemon settings** lets an authorized administrator rename it for every
client; readers without that permission see the name without a rename action. Concurrent edits
retain the draft for a new decision. A lost reply offers **Find rename receipt** or **Replay exact
rename**, preserving the original request. Connected clients refresh names through the existing
bounded observation stream, even when workflow discovery is unavailable or has no results.

This browser saves the endpoint, learned identity and last observed name, never the credential.
Disconnected names are explicitly cached. Older profiles retain their endpoint, identity pin and
local selection ID; their former nickname is replaced by the daemon's name on authentication.
If a saved address points to a different daemon, reconnect stops before loading work. Check the
address, deliberately forget the saved connection, then connect afresh. **Connection details**
explains the stable identity; it identifies the daemon, not a device, and is not a setup field.

In **New workflow**, the cursor starts in **What should this task do?**
When the first line exceeds 96 UTF-8 bytes, the suggested title prefers a
complete sentence or a word boundary. Edit it under **More actions** without shortening your
instructions. Select another card to change the details alongside the drawing, or below it
on narrow screens. Close details
to give the drawing more room. On small screens **Expand details** gives the editor or
result the full space. Access review and **Read result** open at full height on small screens.
Choose **Back to canvas**, **Back to list** or **Back to timeline** to return to the
same view. Open a card with Enter to move into details. Escape returns to the card.
**Start workflow** accepts the first task or connected group together. An empty canvas creates no
durable work. Within an existing workflow, **New task** opens a draft. **Run task**,
**Send follow-up** or **Run correction** submits one task. **Apply changes** sends a
group of changes together. Cards and wires remain drafts until that explicit action.
If you are still viewing a new card in an existing workflow when the reply arrives,
the client uses the receipt to open the accepted task without changing pages.
Even when a link to the new task is already visible, the client requests its
details by ID. If other tasks change while that request is in flight, it
finishes the read and checks again. You can keep reading or downloading an
unchanged answer while the workflow progresses.

A proposal from a planner carried over during an upgrade stays on hold. Select its task
and review the response beside the canvas. Add the tasks and connections you want, choose
**Dismiss reviewed proposal** and submit the changes together. Any separate pause remains.

The visible **Model or agent** choice comes from this daemon. A sole available choice or the last
deliberate selection on the same authenticated connection can be preselected. A missing choice
is never silently replaced. **Models & agents** lists available models and configured processes.
Open **View models & agents** from a task to inspect permitted connections. An account with
no choices sees the daemon setup instructions immediately.
Connections are configured once on the daemon computer, then shared with permitted clients.
The browser does not install agents, load weights or write provider credentials. See the
[model setup guide](../../docs/guides/local-model-endpoint.md) and
[process setup guide](../../docs/guides/local-process.md).

Instructions alone are enough for a model task. Check **Models & agents** for the selected
model's support for task proposals, process calls and project files. A text-only model can
describe a command. Running one needs a configured tool and permission to use it.
A manual follow-up on an answer works without automatic proposals.

When adding or editing a task, look under **Tools & autonomy** for
**Let this model propose follow-up tasks**. Check the retry setting separately.
Project access review shows both choices before submission.
Open the proposing task to see what the daemon accepted. **View follow-up**
opens each added task on this page. **View proposing task** takes you back.

On the task, **Add input** or **Attach file**
connects context directly when there is one destination. The task shows missing required inputs.
On the canvas, open **Inputs** to add text or a file as a separate source. Drag a connector to a task or
use **Connect to…** to choose which task receives it. Available inputs come from the daemon. Binding
keys and task identities are generated. Captured files are UTF-8 and bounded by the daemon's
advertised upload limit, currently 16 KiB; capturing a file grants no daemon filesystem access.

## Work with a folder on the daemon

Start a text task without a project. When you need an existing folder on the daemon, open
**Projects** with a credential that can manage it. Choose **Browse permitted folders**, open
a parent and choose **Use** beside the folder. You can also enter its path. Check the name
and environment, then choose **Attach project**. Host file tools start read-only.
**Allow project changes** permits real edits for tasks using those defaults. A trusted host
process needs that permission and a compatible configured working directory. Claims coordinate
Milkdrift access. Your editor and Git can still change files independently.

To let a planner assign file inspection to another model, choose **Tool assistant**
in **Projects** and save the settings. The list shows models on this connection
that can read files. For a delegated single goal, **Review project access** shows
the assistant even when the planner itself has no tools. If asked to inspect,
the assistant receives the goal and its instructions. It can read the project
folder directly on the daemon host, even for a Podman project. It cannot run
commands, edit files or sign off on checks. If the saved model changes, choose
the new version or select **Off**.

**View workflows** opens the list with this project selected. You can start work in
the selected project or choose **Start without a project**. Changing the filter
leaves any existing draft and its access unchanged. **Resume draft** returns to it.

Choose **New workflow in this project** to open the first task with that folder selected.
If you already have an unassigned draft, **Use this project in draft** keeps its instructions.
For a draft that already names a project, **Resume workflow draft** keeps its original selection.
You can change it in the draft before reviewing access. To switch to a read-only
project, first remove any explicit write access from your draft tasks.

On a new drawing, choose **Workflow project** to group the work and **Task access** to
review how each task will use it. Project defaults can include a configured host process
or a Podman worker. Choose host file tools alone to narrow their scope to a subfolder,
or **No project folder or tools**
to send only the task and its inputs. **Follow up on this answer** starts with this empty selection even in a
writable project. **Review project access** asks the daemon to show each new selection,
including the project generation, executor, environment, tools and claimed folders.
Check the preview before submitting. If another client changed the project, return to
the draft, review the new defaults and either change the choice or use the current
generation. The daemon checks access again when the task runs.

If the workflow changes while you work on a project task, choose **Refresh
workflow for review**. Check the current tasks and review project access
again before submitting. Refreshing alone sends no changes.

Use **Filter by project** in **All workflows** to find grouped work or choose
**No visible project**. To organize an existing workflow, open **Workflow**, choose
**Group with a project**, select the registration and choose **Add workflow to project**.
Earlier tasks keep their permissions. Editing their text preserves the accepted selection.
In **Projects**, renaming changes the shared label, and saving new defaults affects future
selections. **Unregister unused project** leaves the folder and files in place.

Each connection retains one unfinished project edit in memory. If a reply goes missing,
**Find project receipt** checks the original request. **Replay exact project request** can
submit it if the daemon did not receive it. Keep the request ID before disconnecting.

### Use a Podman worker

In **Projects**, choose a Podman worker under **Execution environment** to set a default.
Check the worker generation and leave **Allow project changes** off for read-only access.
A worker sees the whole selected folder at `/project` and starts there. A writable mount
allows real changes on the daemon. To use a worker for just one task, choose its read-only
or writable entry under **Task access**. A read-only project offers only the read-only entry.
The [managed installation guide](../../docs/operations/managed-linux.md) explains operator setup.

For one task that must pass the project’s tests, select a model that supports
project checks and choose a writable Podman worker under **Task access**.
Select **Run project checks**, then **Review project access**. The worker image
needs the [project helper and a check program](../../tools/project-worker/README.md).
The model works directly on your instructions. It can edit files and retry failed
checks within the task limits. A passing check ends editing.

To let the model plan the work and still require a passing check, start
with one goal and no attachments. Choose a project with a writable Podman
worker as its default and a model that can also propose tasks. Select both
**Delegate this workflow** and **Run project checks**. Leave **Finish when
required work settles** on. Choose **No project folder or tools** under
**Task access** if the planner should only see the instructions. Review the
folder and worker before starting. The final task can edit the project
even when the planner has no file access. Open that task to check the result.

If **Planning stopped** appears, read the reason and start a new workflow
with both options selected. Include any answer the planner needs in the
goal. Resuming a pause only releases the pause. Once the daemon accepts a
plan, its tasks and connections stay fixed. For a failed worker, choose
**Create correction** and describe the fix. The correction keeps the same
inputs, access and required results. After it succeeds, open the original
task and choose **Use correction for future work**.
Load all task pages and review the waiting tasks. Each one that uses the
original result will receive the corrected result when you apply the change.

**Verified · Project checks passed** means the task completed and the daemon
has a readable receipt for the installed checks. Those checks only cover what
the image’s check program tests. If the task stops or fails, inspect the task
reason and the files before trying again. Earlier edits can remain in the folder.

For a direct command, select that worker under **Model or agent**. In **Worker command**,
enter an absolute path available in its image, such as `/usr/bin/pwd`, followed by each
argument on its own line. The worker runs the program directly. Standalone commands use
the installation’s own volume at `/workspace`. To let a model decide when to call the
worker, select a model that supports tools and choose worker access. Review the tool,
folder, mode and generation before submitting. A result records the selected worker
even if the model never called it.

The daemon offers configured workers and checks the actual attachment before a command runs.
If the worker is unavailable, check the reported reason and choose **Refresh project choices**
in **Projects** after the operator restores it. A changed worker generation requires a new
selection. A refused preview keeps your draft. Return to it and review the current choices.

## Reuse a method

Open **Methods** in the sidebar to inspect saved procedures on this daemon.
With permission to edit the library, choose **New method** to create one.
Only the owner can change a saved method. To build **Compare delivery**,
first save a calibration method with a **fixture** parameter. Choose
**Can arrive after activation** if the measurement can wait for that input.
Add a task, choose a model, connect the parameter and apply a shared instruction
such as “Report clock error.” Choose **Export result** to give a declared
output a name the parent can use. Instructions guide the task. Protected
verification still needs a workflow check.

In the parent, add a **report** parameter and the nested calibration method.
Choose **Add and forward fixture** to create the matching parent parameter
and connect it. If you already have a parameter with the same timing, select
it under **Forward to fixture**. If saving is disabled, use the review link
beside **Save method** to reach the first unresolved nested input.
Connect its exported result and the report to two measurement tasks. Connect
both named measurements to a review task and export its result. For tasks
that need project settings, open the editor from a workflow with a project
and choose **Task access**. The daemon checks the actual project and
permissions of each destination workflow. For worker tasks, check the selected
generation and mount permissions in the expansion preview. The accepted project
access stays with each local task beside its method origin.

Open the destination workflow and choose **Use method**. Give a purpose,
choose how to supply each parameter, and select any tasks that must succeed
or settle first. **Preview method** shows the daemon’s current instructions,
connections, permissions and blocking conditions. **Queue method** keeps a
reference. Choose automatic activation only if the daemon should add the
tasks while you are away. Otherwise choose **Preview queued use** and
**Activate method** when ready. If work advances during submission, the
daemon can refuse the queue change. Review the saved draft and choose
**Preview method** again. The daemon resolves the latest saved content,
including edits to nested methods. A changed interface or effect can require
another review. Use **Repair or replace** to update the choices or
**Withdraw use** to remove a waiting reference. This action stays available
from the queue when a preview fails or method history fills up. It releases
the prerequisites without starting a copy. A queued use or saved parent can
prevent deletion.

To let the model choose the next job, start manual steering without protected
checks. Include the model, tools and worker the jobs need. Under **Use method**,
describe the job in **Purpose**, enter each input as text and select **Offer
to an objective reviewer**. Purpose guides the reviewer. To require an
existing task to finish first, set **Activation prerequisites**. If the task
asks a model to run tests, a successful response alone does not establish
that the tests passed. Review and queue each offer
before allowing ongoing review. Use **Use again** to offer the same nested
procedure for another job. Each copy starts with manual activation selected.
The reviewer gets up to eight numbered purposes. It can start one copy per
review. For an objective, every review counts against both limits. Passing
tests in a job does not reset the count of rounds without progress. For
three jobs and a final review, allow at least four rounds under both
limits. Check **Queued uses** before confirming, since editing a shared
method can change the instructions it runs.

On the canvas, **Offered methods** shows which review received the choices.
Open that input to inspect the numbered list from that round. Each review
card shows the recorded decision. A proposal to finish leaves the workflow
open. Review the admitted results before choosing **Finish workflow**.

A success requirement names one task. Adopting a correction for the workflow
leaves this requirement in place. If that task failed or stopped, choose
**Repair or replace**. When its completed correction is loaded on this page,
use the suggested replacement or edit **Activation prerequisites** directly.
Review the new selection in **Preview method** and choose **Update queued use**.

If the selected executor is busy, the preview can still show the tasks
and let you queue the use. For manual activation, open the queued preview
and choose **Check again** after capacity becomes available. A project
access review for an ordinary task offers **Retry preview** on the same
draft.

To run the same method in two parts of one workflow, choose **Use again**
after queuing or activation, or select the same saved method from **Use method**.
Give the next use a distinct purpose and choose its inputs and prerequisites
afresh. For example, a test method could check row parsing after a build
and report totals after a calculation change. Each queued use lists its
purpose and prerequisites. Expand **Inputs** to check its bindings. When
local tasks have the same title, the canvas and prerequisite choices use
the purpose to tell them apart once the task details load.

After activation, open a task on the canvas or list to see the purpose,
source generations and actual producers of named results. Supply missing
late inputs on the canvas. **Edit task** changes an unstarted local task.
Later library edits leave the accepted copy alone. After a lost reply,
**Find method receipt** checks the original request. **Replay exact method
request** can submit it if the daemon never received it. Drafts and pending
requests stay in this authenticated browser session only.

## Check capacity

Open **Capacity & waits** in the workflow to see missing inputs,
dependencies, pending executor cleanup and limits across all pages.
Several conditions can apply at once. Resuming leaves other holds in place.

With detailed health access, open **Daemon capacity** in daemon settings
and choose **Refresh capacity** for current totals across workflows.
If a live update arrives during the check, the confirmation waits for
the newer session read. Losing access removes the totals.
Each total includes the amount protected for accepted work. Receipts
can keep submitted text even after the command finishes.

A [storage manager](../../docs/operations/authority.md#storage-management)
opens directly in settings. Choose **Increase storage**, enter the extra
amounts and a reason, then **Review increase**. Check the daemon and totals
before **Approve increase**. If the reply is lost, use **Find storage receipt**
or **Replay exact increase**. Before disconnecting save the request ID and
daemon ID for [recovery](../cli/README.md). The browser keeps an unconfirmed
request only in memory while connected and authorized.

With a retention manager credential, open **Workflow retention** in
settings. Set the period or clear **Expire settled task details**, then
choose **Preview retention**. Review the daemon, sample and cutoff, and
give a reason before approving. The [period applies to all workflows](../../docs/operations/daemon.md#review-workflow-retention).
Keep the request ID for recovery before disconnecting. Use **Find retention receipt**
if a reply goes missing. The canvas and search only show retained detail.
Changing the period cannot bring back expired results.

## Review the allowance

Before starting a workflow, open **Workflow** and choose **Customize task limits**.
You can also reach this panel from **Task limits** on a model task that supports
tools. Set the total tasks, model batches and shared execution time before
starting. Count the initial task, each review and every expanded task.
Set **Tasks at once** to one for a single execution slot. Use **Back to task**
to continue editing. **Use daemon defaults** removes all overrides.

The daemon checks whether the maximum time for the task fits alongside running work.
For a model with tools, it allows time for each permitted tool call and another
model reply. A worker call includes setup and cleanup. Even a short command can
exceed the available time if **Tool calls per task** is high. A refusal shows
the requested and available milliseconds at that decision, including any time
reserved by other tasks. Lower the call limit only if the task can still finish
within that many calls.

In an existing workflow choose **Workflow** and read **Current limits & spending**.
The approved amounts bound changes made with **Review limits**. The panel
shows proposed changes alongside the current spending until you apply them.
If a refresh is needed, check the values again before submitting. If the
workflow needs more, a different actor with a renewal grant can choose
**Renew allowance**, enter additional amounts, explain why and choose
**Approve renewal**. This leaves pauses, policy holds and prior spending in place.

Increasing the amounts alone keeps the same execution grant. When the daemon
offers a newly issued grant, compare it with the current one in **Renew allowance**.
Choose **Use the offered grant for new starts** to replace the permissions for
future starts. To change just the grant, leave all three amounts at zero and
give a reason. Tasks with a recorded start keep their original grant, even if
they have yet to run.

If the review becomes stale, **Use current limits** keeps the amounts and
reason but clears the grant choice. Check the current offer before selecting
it again. After a lost reply, **Find submission receipt** and **Replay exact
submission** use the original request, including the grant you selected.

## Read and continue

Open a workflow from **Current & recent** or search **All workflows**. A search stops at
the first page with results or after eight pages. When a task supplies the match,
**View task** or **Read result** takes you straight there, even on another task page.
Opening the result checks your current access. **No match yet** means there is more to search.
Choose **Next page** to check one more page or **Find next match** to check up to eight
more pages, stopping at the first page with results. **Cancel search** stops at the last
page received. You can continue there or submit a new search to start at the beginning.
While a workflow is open, live updates refresh its tasks and the recent list. Returning
to **All workflows** keeps the query and returns keyboard focus to the
card you opened when it is still on the page. A phrase in a retained answer
can match even if it is absent from the title and description.
If the daemon rejects a saved page or stream position after a restart or
access change, the client clears the old results, checks the session and
starts again from fresh pages. A failed fresh request stays visible.
For one task, choose
**View task** to inspect progress or **Read result** once the client confirms there is text
or a named output. If a failure was recorded without any output, **View task** shows the
reason. With several tasks, open the one you want. The result appears above a collapsible
**Instructions** section. For a model answer, expand **Response
details** for other retained text. **Download result** includes all retained text, even when the
reader can show only a preview. To save one output as its original bytes,
expand **Individual outputs** and choose its name. For a binary result the
named downloads appear directly. The daemon checks access again when
you request the bytes.

Even a completed task can end mid-answer. The reader and the correction
comparison warn when the intact model response in the preview says the model reached its output
limit. With a clipped preview or missing response details, check the
download before relying on the answer.

Expand **Compare with correction** to read a loaded correction without replacing
the original. Open the correction to use its answer. For a task that already started,
choose a prerequisite to inspect the input it used. **Read source** opens the producer.
The result may contain other outputs in addition to the one this task received.

**Follow up on this answer** starts a draft with the completed answer linked as an input. The shortcut appears
when you can edit, the daemon identifies a readable answer to reuse and a model accepts it as
context. It uses the same model if its configuration is still current. Otherwise **Follow up with**
asks you to choose a model. The link gives the model the whole named output, even when you see
only a preview. Tools, project folders and automatic proposals start
off. Review the instructions and model, then choose **Send follow-up** to send the draft.
If the draft is still selected, its receipt opens the accepted task in the inspector.
The canvas and list stay on the same task page, even when the new task is on another
page. **View selected task** reopens that inspector after you close it.
If the detail is unavailable, choose **Retry task**. A receipt can outlast the result
or your permission to read it.
After completion, **Read result** identifies the executor. It names the source task and output
when the captured context is visible and the source is on this page.

For other connections, choose a task on the canvas. The client offers actual declared or
retained named outputs, not the combined display preview. It adds the implied prerequisite.
**Use the outcome even if it fails** deliberately accepts the settled failure report. Optional
absence is a separate choice. **Run after…** adds ordering without importing a result. New
ordering and required-result connections wait for success. An optional output or an outcome
connection waits for settlement, including failure. A required named result must still be
available. Editing a different connection preserves the existing scheduling choice. Removing a
wire retains prerequisites still needed by other wires or an explicit ordering relationship.
New work and its inputs are submitted atomically; drawing a card never starts it before wiring.
When a draft producer exposes several results, the connection panel shows how they share its
daemon-advertised output allowance before applying that choice. Existing accepted output contracts
stay fixed. Accepted prerequisites do not record whether they originally came from a wire or an
explicit order; removing a result wire therefore retains its **Run after** relationship until you
deliberately remove that ordering connection too.

Queued missing inputs appear as sources that can be supplied in place.
Before replacing a shared value, load all task pages and check the listed
future consumers. **Supply input** waits for those details. Workflows with
more than 200 retained tasks exceed the canvas review limit. Started tasks
keep their frozen versions. The canvas distinguishes missing, restricted,
expired and outside-page sources and leaves unavailable content absent.

**Required result** describes what the next task needs. A completed model
task can return a report of a failed build or test. Open **Inputs used at
start** to identify the source task and output for a visible result on the
current page. Read that report before treating the work as verified.

The rail keeps the daemon switcher, workflow creation, recent workflows and **All workflows**
discovery. Browser Back/Forward restores location without submitting work. Each authenticated
connection retains up to eight canvas drafts in memory. A canvas bounds its staged changes to 32,
loaded tasks to 200, sources to 400, edges to 1,024, draft data to 2 MiB and selected-task cache to
8 MiB. Older unselected details can leave the cache to make room for the current task.
Capacity refusal preserves existing work and offers explicit discard. No automatic splitting
of a large batch occurs.
At the eight-draft limit, other workflows remain available as a clean view. **Clear cached details**
releases loaded detail without discarding drafts or accepted connections; select a task to load it
again.

Before you disconnect or forget a daemon, the client warns if that connection still has drafts
or unconfirmed requests. Choose **Cancel** to keep them. The client also requests a browser
warning before you close or reload a tab with drafts. Browsers can suppress that warning.
Reloading loses unsent work. Identity replacement and loss of access clear inaccessible state
immediately. Draft content and credentials never enter browser storage or URLs.

Pan, zoom, fit and the accessible list operate on the same graph. Use **Fit**
to see all the branches. Click the zoom percentage or press **0** with the
canvas focused to center the selected card at 100%. A closable left inspector stays
compact at narrow widths. The timeline shows the interval from freezing inputs to settlement.
It includes preparation and any wait before entry. Results have bounded previews
and explicit complete-content downloads; technical facts remain separate from ordinary authoring.
Access restrictions and uncertainty remain visible.

**Pause workflow**, **Resume workflow** and **Request stop** submit immediately and leave
unrelated drafts alone. Review the question before resuming. A newer decision needs a fresh
choice. Changes to inputs never release the pause. Entered work can still finish and a stop
request remains pending until settlement. The inspector distinguishes frozen work from
external entry. A queued task with a frozen start will reuse its original instructions.

If Milkdrift could not read a model reply, check the endpoint format and
whether the provider cut off the reply at its token limit. Review earlier
tool calls and any file changes. An uncertain task can still hold a claim
on the project folder, including its subfolders. A correction waits for
the original task to settle. Pausing the workflow leaves that claim intact.

**Edit task**, **Create correction**, **Use correction for future work** and
**Remove unstarted task** are contextual actions. Workflow actions expose wait, resume, completion
and prospective limits. If a failed task has a frozen start with no external entry,
**Create correction** copies its instructions into an editable draft. Review access
and submit the new task. If the workflow is waiting for a decision, review the hold
and choose **Continue after review** separately. After the correction succeeds,
open the failed task and choose **Use correction for future work**. The browser
preselects a sole loaded success. Check the choice and any future consumers,
choose **Use selected correction**, then **Apply changes**.

Rejected model proposals can be reviewed and dismissed with repaired work
in the same atomic change; dismissal does not resume a separate human wait. Model continuation,
automatic repair and tools remain deliberate permissions. For work without a project, open
**Tools & autonomy** and **Daemon files** to select a permitted folder and access mode
supplied by the daemon, with an optional relative subfolder. Ordinary input
connections require no file-tool permission. Rust rechecks authority and native paths before entry.

Concurrent changes or a task starting can refuse a prospective edit. The drawing remains for a
new explicit decision after refresh. A lost response instead preserves the exact target, payload
and request identity for receipt lookup or exact replay across navigation. Neither recovery path
silently expands permissions, resumes waiting work or increases limits. Started definitions,
failed history and frozen inputs remain unchanged when a successful correction redirects future work.
If a selected task changes or leaves the detail cache, reopen **Use correction for future work**
and check every destination again. The browser will not stage a partial selection.

## Guide an investigation

Open **Workflow** from the canvas or list. If you have steering access, **Set objective and permissions**
lets you set an objective for an existing workflow. Choose the exact operations and generations
you need, including any verifier. Tools and writes start off. These choices limit future work.
If an executor declares unknown effects, review **Allow writes** even
for a model that only answers questions. The direction must permit its
declared effects. File and tool access still require separate permission.
Each task still needs its own permissions. Select the tasks you intend to keep and their
prerequisites. When a method's task details are loaded, the checklist and
preview show its purpose beside the task title. Check the ID and version
when two uses share a purpose. Unselected work loses permission to start. Entered work can still finish and
incur charges.

Explain the decision and choose **Preview decision**. Compare the permissions before and after
the proposed change, check the evidence and review every protected requirement. Only the
confirmation sends the decision. It leaves an unsent drawing and a separate pause in place.
If the workflow changes, check the current direction and preview your choices again. Leaving
the inspector keeps the draft in this authenticated session and drops the preview.

**Redirect work** lets you cite a completed challenge and keep independent work such as
calibration. Select each task again. Use **Change protected checks** to replace the complete
set of requirements. For each check choose an accepted verifier, its required text output and
the exact positive verdict, including any whitespace. You can reserve approval to the original
owner. Redirecting or replacing checks reopens previous approvals. **Recent decisions** shows
the earlier reasons and evidence digests.

Use **View challenge** or **View verifier** to inspect retained results. Follow the frozen inputs
to their sources. **Close evidence** returns focus to the source you opened
when it is still available. The preview also identifies the exact named
publications and digests. For a verifier with several outputs, download the one named
by the check. The result preview may show another output. A completed verifier can still report a negative verdict or
use different inputs from the ones the check requires. With approval access, choose
**Draft approval** and explain why the observations support your conclusion. Preview
checks the evidence. If it refuses approval, review the result and its sources
before trying again. Only confirmation submits the approval.
**Finish workflow** asks the daemon to recheck the evidence,
approvals and remaining work. **Stop workflow** withdraws future work and requests cancellation
of outstanding effects. After reconnecting, open **Your recent acceptances** to check a personal
receipt by request ID and generation without sending the decision again.

## Let a reviewer continue while you’re away

Choose **Set up ongoing review** from an answer, or open **Workflow**. If the
workflow has no objective, first choose a model marked **Can review** and keep the
tasks you will need as evidence. Confirming the objective leaves automatic review
off. A model marked **Unknown external effects** needs explicit permission for
possible writes. That choice alone grants no tools or project access.
The workflow owner also needs separate permission for ongoing review. In **Workflow**,
choose **Set up ongoing review**, select an open protected check or the workflow objective
if there are no checks, then choose a reviewer. Select up to eight evidence sources.
Each selected task shares all its published outputs. That can include the full model
response, even if the answer pane shows only a summary. The reviewer also receives
any challenge and the chosen check’s verifier. Review waits for its sources to settle.

For a model with a command tool, a completed answer can still show **No commands ran**
or **Command failed**. Open the task to check the latest outcome and any earlier
failures. For a new task, open **More actions** and choose **Include last command
output**. In a saved method, use **Declare result** and select **Command results
(include last output excerpt)** after choosing command access. Only include output you are willing to share
with result readers and reviewers. Open **Last command output** to compare the
counts and diagnostics with the request. If the preview is too short to show
the report, download the named result. A successful command alone cannot tell
you which checks ran.

**Answer only** means the model had no project access or tools for that
task. A repair described in its reply still needs someone with access to
apply and check it. If a review had no result, choose **Inspect review**.
You can follow one link per source task even when it supplied several
outputs. For a request that was too large to send, reduce the selected
inputs or choose an authorized reviewer with a larger allowance.

Set a total of 1–32 rounds and a limit of 1–8 consecutive rounds without progress.
Choose **Preview decision** to review the sources, permissions and limits. **Start ongoing review**
lets the daemon run reviews and accept permitted work even with the browser closed.
It preserves separate approval requirements and the workflow budget.

On return, choose **Review direction** to see what the reviewer recommended, what the
daemon accepted or declined and why. Open a reviewer response or an admitted task to
inspect its instructions and result. A reviewer that chooses to wait starts
no work. If it is waiting for a test that nobody started, check the queued
method uses and choose **Redirect work** to clarify the next step. A redirect keeps the limits and asks for a fresh assessment. To change the
reviewer, sources or limits, choose **Edit review** for the relevant check.
Enter a new reason, preview the decision and choose **Update ongoing review**.
An outstanding review keeps its place. Changing the limits cannot launch a
second copy. **Review history** shows the rounds recorded under each name,
including earlier grants that are now disabled. A different check can use
the same name today.
Rounds already spent on the same verifier, output and verdict still count
after a rename. Use **Preview decision** to check the total limit.
**Disable review** ends permission for future reviews under that grant.
Work already underway can still finish and incur charges.

An **incomplete proposal** adds no work. When the daemon has a complete reply,
the reviewer can spend one more authorized round to fix the format on the
same evidence. That includes reaching the model’s output limit or asking
for work without a task. If the review stops, open **View reviewer response**
to inspect the reply. Check both limits before authorizing more rounds.

A finish recommendation still needs your judgment. A model task can finish
without returning an answer. The graph shows the output limit when the
complete response confirms it. For results loaded in this view, **Check
incomplete result** opens an affected source or recent task from the
recommendation. Inspect files and test results before deciding whether work
is complete. A command printed in an answer is text. It cannot change files
or run tests. Use **View response details** for the original response.

If the reviewer's outcome is uncertain, choose **View outstanding review**.
The assessment waits for evidence of that attempt's outcome. Continuing
or changing the grant cannot start a second review in its place.

## Check a lost peer reply

Select the uncertain task from the list or canvas. Open **Original operation**
to check its identity. An authorized reviewer can choose **Check original
peer request** after automatic checks stop. Read the updated task to see if
the peer proved an outcome and whether its output is available. See
[peer recovery](../../docs/operations/peers.md#check-an-interrupted-workflow-task).

## Run locally

Use Node.js 24 or newer and the locked dependency tree:

```sh
cd apps/web
npm ci
npm run dev
```

The development server listens on `http://127.0.0.1:5173`. Configure that exact origin in the
daemon's `serving.browser_origins`; `localhost` and `127.0.0.1` are different origins. An empty
origin list disables browser access. The daemon's [README](../daemon/README.md) owns daemon and
account setup. Use a new explicitly selected development store when trying the client, preserving old
stores and running services.

Choose a saved daemon from the landing page or choose **Connect a daemon** and
enter the daemon origin. Retyping a disconnected address uses its saved pin
and checks the authenticated daemon identity again. Paste your bearer credential or choose
**Use a local token file** to select the same token you use with the CLI. Select only your
credential file. It can contain one token of up to 4,096 printable ASCII characters without
spaces and an optional final line ending, with a total limit of 4,097 bytes. Check the URL
before choosing **Connect**. The client reads the selected file only when you connect. It
clears the selection on submission, even if the connection fails.

The client learns the authenticated daemon identity, checks the saved pin on reconnect
and sends that identity on subsequent requests. Credentials stay in memory. Disconnect aborts requests and
observation streams, clears the credential and removes that connection's data. Browser storage
contains only cached daemon names, origins and learned identity pins. A second connection has its
own actor, requests, cursor, search and selected workflow.
The client retains at most 16 connections. **Forget** disconnects a connection and removes
its saved non-secret settings, so another connection can be added without dropping existing connections.

If a reply is lost, **Find submission receipt** checks the original drawing and destination
without submitting work. If the daemon has no receipt, **Replay exact submission** can
submit the retained request.
The draft retains the exact destination and request across navigation. A confirmed receipt opens
its workflow if that draft is still current; it never pulls you away from another workflow or daemon.
If another change arrives before you submit, choose **Refresh workflow for review**.
Your edits stay in the draft. A task that has started keeps its original instructions.
Copy your changes into a new task or choose **Discard edit**. If the task is still
editable, review the latest work before applying the changes again.

In **Drafts**, **Check workflow access** means the workflow is
outside the current views or its permissions need checking. Select the draft
to read the workflow again. If access is refused or the workflow is gone,
the client removes that draft and keeps your other work.
After a complete browser restart,
authenticate and discover the accepted work through the workflow list and search instead.

## Host independently

`npm run build` produces static files in `dist/`. Serve them at the root of an independently
hosted site; no Node application server, CLI subprocess or access to the daemon store is needed.
`npm run preview -- --port 4173 --strictPort` serves a local inspection build. Add its exact origin
to the daemon configuration when using it.

For phones or LAN use, serve both the static site and daemon endpoint through browser-trusted
HTTPS. Point the daemon's HTTPS proxy at its configured private listener, allow the static site's
exact origin, forward the bearer and `x-milkdrift-daemon` headers and disable buffering for
`/v1/workflows/stream`. Keep the stream response open and flushed. Verify this through the actual
proxy before relying on live updates. Loopback HTTP is the development exception. The client
refuses plaintext LAN endpoints and an HTTP daemon from an HTTPS page; certificate bypass is not
a supported setup.

## Maintain and verify

`src/style.css` owns shared colors, typography, spacing, controls, focus, navigation and authoring
panels. It loads before component styles in `src/main.ts`. `src/canvas.css` owns the canvas workspace, execution lanes and inspector. Extend these owners when
adding a surface so forms and status cues remain consistent. Keep labels alongside state colors,
allow long names to wrap, and preserve draft content when toggling the inspector.
[The supplied logo](public/milkdrift-logo.svg) is the maintained brand asset. Change its display size
in CSS without changing its paths or colors; the original supplied copy remains in Git history.

Rust owns transport DTOs and protocol negotiation. After changing their declarations in
`crates/control-protocol/src/tasks.rs`, regenerate from the repository root:

```sh
cargo run -p milkdrift-control-protocol --example export_web --features web-codegen
```

Do not edit `src/lib/protocol.generated.ts` by hand or add a second task semantic validator in
TypeScript. The client handles presentation, drafts and HTTP/SSE transport; daemon responses decide
readiness and outcomes. Fetch-based SSE sends bearer headers. While a selected workflow or
discovery page is loading, further invalidations request one more refresh. Changing pages
cancels the earlier read. With no previous stream cursor, the first hint cannot
confirm that the viewer still has the same access. The client clears recent
titles, search results and task details, then rechecks the selected page.
A stream gap or rejected cursor restarts discovery at the first page.
Both checks clear the folder browser, project choices and method queue.
After the session check, the client reloads the selected method and its
visible uses. Choose **Browse permitted folders** again for current folders.
If you chose **Use**, the client checks that folder before restoring the
copied path and name. It keeps any name you typed. The client never sends a
manually typed path for this check. A change to other folders leaves edits
and unconfirmed requests for projects you can still manage intact.
Permitted drafts and the search query survive these checks.

Run the frontend checks from this directory:

```sh
npm ci
npm run check
npm run lint
npm run test:unit
npm run build
npm run test:browser
```

The browser suite uses a production static build and two real daemons started by the repository's
Rust evidence harness. Supply its private configuration file through `MILKDRIFT_BROWSER_CONFIG`.
For the complete canvas suite, start a fresh fixture with **serve --canvas-cases**, as documented
in the [Rust harness guide](../../tools/evidence/README.md). Set `MILKDRIFT_CLI` to the absolute
path of the matching `milkdrift` executable. The fixture uses it to check a lost follow-up
reply and connect a queued task to the accepted answer before the browser recovers.
That fixture
also supplies independent renewal credentials to test a second actor's
approval without giving the author additional permissions.
The method owner case uses the fixture’s separate method credential. It
changes a nested instruction before and after activation, reconnects in a
new browser context and uses an exported publication downstream.
On Linux the fixture supplies a separate project owner and disposable folders.
The project case recovers a lost registration reply, unregisters an unused folder,
checks a changed default from a second browser and reads a brief through a real file tool.
Its follow-up uses an explicitly empty tool selection. This fixture has no Podman worker.
Component tests exercise offered workers, changed generations and access refusals using
controlled daemon responses. Physical attachment checks belong to the separate
[managed Linux lane](../../docs/development/verification-evidence.md#managed-linux-installations).
The additional executors are isolated
test cases; ordinary user-review fixtures omit them. The suite fails setup if those required cases
are absent. Use a fresh root for a complete run: the controlled endpoint has a finite call allowance,
and repeated suites must not rely on a previously consumed fixture.
The configuration names each daemon's URL, identity and credential, the `cargo-report` capability,
two captured Cargo inputs and expected report terms. Backend launching, process fixtures and fault
orchestration stay in Rust. The TypeScript tests operate the client, inspect public responses and
invoke the Rust seed command for bounded retained-state scenarios; they do not write daemon stores.
When the harness supplies `model_capability` and `model_expect`, the suite also exercises the
controlled external model through the same canvas and verifies the retained response.
The delegation case uses `planning_capability` from that Rust harness. It submits
one goal with a brief, then checks that the daemon accepted the proposed
research, composition and correction. It checks overlapping task intervals,
the original failure and completion without another browser submission.
The fixture controls external responses and delays. The daemon schedules the work.

For assessment, start a fresh Rust **serve --assessment** fixture. Set
`MILKDRIFT_ASSESSMENT_CONFIG` to its private `browser.json` and run
`npm run test:browser -- assessment.spec.ts`. Alongside the two unattended
reviews, this checks a grant after a restart and an exchange of check names.
An evidence approver inspects the verifier result without the owner's
approval rights. The owner submits one new grant on the separate workflow
used for that exchange.

For the separate steering case, start a fresh Rust **serve --comparison** fixture with the
comparison verifier. Set `MILKDRIFT_COMPARISON_CONFIG` to that fixture’s private `browser.json`
and run `npm run test:browser -- comparison.spec.ts`. This opens the operator’s token file,
reviews the paused investigation, confirms enrollment and redirects work from the list and
canvas. It leaves calibration paused for the next evidence step. Clear the variable before
running the ordinary suite.

For the [two return visits](../../tools/evidence/README.md#return-from-another-client),
use a new comparison with `--return-visits` and supply the CLI and fixture
binary paths. This extends the same case through approval, finish and
reopening. Keep all test tokens and timing data private.

For a lost peer reply, create an empty private directory directly under
`target/revival-05`. Set `MILKDRIFT_PEER_REVIEW_ROOT` to its absolute path
in both terminals. From the repository root run
`cargo test -p milkdrift-daemon --test two_daemon_peer --all-features recovery::browser_reconciles_lost_measurement_after_restart -- --ignored --exact`.
When `ready.json` appears, run `npm run test:browser -- peer-return.spec.ts`
here. After the reviewer disconnects, create an empty `stop` file in that
directory. Wait for the Rust case to verify the retained result, replay
and restart. Clear the variable before using the ordinary suite.

Install the matching browser once with `npx playwright install chromium`. Browser tests produce
desktop and phone result screenshots under ignored `test-results/`; traces are disabled because
they can capture bearer headers and credential form values. Unit/component tests cover connection
separation, credential disposal, fragmented observation framing and accessible refusal messages.
Passing these focused checks supplies evidence for this client boundary. The abandoned sprint did
not complete its integrated gate or actual user review. Further executable changes follow the
[verification policy](../../docs/development/workflow.md#choose-verification-for-the-change);
[status](../../docs/product/status.md) records the retained implementation's evidence limits.
