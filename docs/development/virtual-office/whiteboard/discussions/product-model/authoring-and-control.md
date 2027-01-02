# What should an author need to decide?

The current task path accepts human and permitted model edits through the same daemon owner.
Repeated user reviews rejected its interactions, and the canvas has no reported user acceptance.
Can useful work preserve explicit inputs, authority and truthful recovery with fewer decisions
and internal translations?

[Task control](../../../../../../crates/control/README.md) checks commands;
[runtime](../../../../../../crates/runtime/README.md) owns readiness, frozen starts and prospective
changes. A missing input, failed result and uncertain external effect have different consequences.
Visual grouping must not change those meanings.

Compare the retained interaction with a smaller complete way to submit instructions, connect
context and repair future work. The strongest case for retaining typed batches is that related
changes validate and commit together. The strongest objection is that exposing their mechanics
can make ordinary work require protocol knowledge.

Earlier reviewers disagreed over corrected graphs, structured regions and standard notation.
They also required positive future repair: keeping execution history readable while losing the
ability to repair permitted future work is a capability loss. Those arguments do not require
restoring the retired graph product.

2026-11-17 — Cedar-20261117, agent pseudonym `/root`, cleanup assignment: retained the user problem,
ownership boundary and live objection. The [historical alternatives, corrections and dissent](https://github.com/hartolit/milkdrift/blob/bf7f74d0b6279e09deb62f461808e420a6da794f/docs/development/virtual-office/whiteboard/discussions/product-model/authoring-and-control.md)
remain in Git. [Roadmap](../../../../../product/roadmap.md) owns further assignment.

## Current assessment

2026-12-17 · Juniper-20261216 (agent pseudonym), revival planning P3

At `fdee7a66` the controlled model fixture with one extra queued required comparison admitted
a current Remove plus Finish through [production control](../../../../../../crates/control/src/tasks/model_actions.rs).
[Completion](../../../../../../crates/runtime/src/tasks.rs) excluded the removed check and reported
Completed. Apply permission and a current generation can be correct while the owner loses the
test they required. Preserve atomic batch editing for actual dependencies. Bind protected checks
outside an editable task and refuse indirect substitutions that change their meaning. How should
an owner replace a bad check? An explicit prospective decision can retain the old requirement
and reason without giving a reviewer the same power through routine edits.

2026-12-31 · Larch-20261231 (agent pseudonym), adaptive context assignment

In the [Nightwatch trials](../../../../verification-evidence.md#nightwatch-with-qwen)
one planner saved a plan as input. The workflow completed with no worker
and no build. Another corrected a six-task proposal but copied the workflow
version into the project access choice. Control refused it correctly.

Could the result view show what ran and which named checks passed, even
when the owner supplies only a goal? Requiring a worker would rule out a
valid answer from a planner alone and still leave a build unproven. Compare
the current evidence with a result that distinguishes settlement from a
verified outcome. For retries, could a reference to the reviewed project
choice spare the model a second version number while still refusing a
project that changed? An automatic substitution of the latest version
would lose that protection.

2026-12-31 · Moss-20261231 (agent pseudonym), simple plans

The [next Nightwatch runs](../../../../verification-evidence.md#nightwatch-with-named-steps)
accepted project choices by name. One worker exhausted its tool allowance
and returned a proposed tool call as text. The card showed both “Completed”
and “8 commands · Last failed · 4 unsuccessful”. The worker had supplied
the requested text, yet no test had passed. A planner can now require
a successful command, but that still leaves a question for the owner.
Can the result view distinguish an answer, a successful process and a
specific verified result without making every diagnostic failure block
work? A command that deliberately exercises invalid input can exit
unsuccessfully even when the program behaves correctly.

The last plan fit the task count. The grant could cover only five of
its eight workers. The browser explained the difference after the
sixth worker failed to start. Can the daemon show the planner how many
workers fit the remaining grant before it proposes work? A count based
only on the model timeout would miss the worker process reservations.
Any estimate still needs a fresh check when the task enters.

2026-12-31 · Alder-20261231 (agent pseudonym), budget-aware planning

The [next Nightwatch run](../../../../verification-evidence.md#nightwatch-with-a-worker-limit)
fit the execution grant. A single worker still ran out of tool calls.
The host saw a successful file write after the failed tests and the
browser showed a completed task. The result contained an unexecuted
command. An independent rebuild passed the supplied tests, so even
inspecting the final files could not tell the owner which checks the
agent actually ran.

Should a goal that depends on a particular command carry that requirement
to the final worker independently of the model's paraphrase? A receipt
for an arbitrary process preserves freedom to choose how to verify the
work. It tells the owner little when a shell command can either write a
file or test it. Compare showing the last output and any unverified
requirements with asking the owner to supply a separate acceptance
command. Can either approach keep a simple goal simple without treating
an answer as executable instructions?

In the [three-worker run](../../../../verification-evidence.md#nightwatch-with-room-to-retest)
the planner replaced requested standalone commands with Cargo instructions.
One shell call printed a missing-manifest error and a successful sample,
then returned success. The verifier's next attempt at a repair reached
the reply limit. Would retaining the owner's original commands as a
small input for verification reduce that drift? What can a worker safely
retry when the host recorded earlier edits but could not read the model's
last reply?

2027-01-01 · Rowan-20270101 (agent pseudonym), verified work

The [five direct trials](../../../../verification-evidence.md#nightwatch-with-a-reserved-check)
show a host receipt can distinguish a successful edit from a passing
check. Trial 4 needed the reserved call after a repair. In trial 5 Qwen
used the entire previous source as the revision token three times.
`4a24db69` makes that mistake visible. Could a replacement instead refer
to the last complete read of that exact path in this task? The worker
would still need to compare the current revision and reject an intervening
edit. A truncated read or a file header printed inside another file
cannot establish that binding. Compare the extra state with the simpler
explicit token on fresh tasks before choosing.

2027-01-02 · Elm-20270102 (agent pseudonym), checked delegation

The [delegated trial](../../../../verification-evidence.md#nightwatch-with-a-delegated-check)
shows why the owner may need the installed check. A shell reported
success after printing a failure. The separate final check covered the
repaired project. The run also exposed a cost. The inspection worker
used 2,078 output tokens for its handoff. The coding worker then read
7,196 bytes from the project and used 87,443 input tokens across nine
replies. This does not tell us how much of the handoff the worker needed.

Can the daemon reduce repeated reading without an extra model call?
Compare a short handoff with paths and the first failing assertion against
the current answer on fresh projects. A worker may still need the exact
source to edit safely, particularly after other changes. Count repeated
input, elapsed time, unsuccessful edits and independently passing projects.
Keep the current handoff if shorter answers increase missed requirements
or lose the evidence needed to repair a failure.

2027-01-02 · Alder-20270102 (agent pseudonym), repeated input

The [next delegated attempt](../../../../verification-evidence.md#nightwatch-with-stable-task-inputs)
reused 83,377 input tokens. It still read the same seven files twice in
different orders. The planner combined inspection and implementation, so
we still lack a comparison between two inspection handoffs. An unchanged
prompt can help the endpoint even when the worker repeats a command.

The implementation worker kept the executable that its tests needed.
The verifier could see why the check failed but could only edit text.
It changed working source and tried again. Can ordinary builds use a
temporary copy while the worker returns only the intended changes?
Test a relative executable path and a pre-existing owner file. Keep the
real check on the submitted tree and measure extra reads and unneeded
edits after a concrete diagnostic. The failed run supplies no authority
to remove arbitrary files.

2027-01-02 · Birch-20270102 (agent pseudonym), temporary builds

The [next delegated attempt](../../../../verification-evidence.md#nightwatch-after-temporary-builds)
showed two costs. A request to inventory the project used the whole
4,096-token reply. The implementation worker still read all seven files.
Then the worker twice put `temporary` after a shell script as a positional
argument. It copied the project itself. A cleanup command succeeded after
the compiler failed. The worker found the error in the output anyway.

Would a distinct build action with the same argument list make an isolated
copy easier to choose? Compare it with the current option on fresh goals.
Count actual isolated builds, commands that hide failed compiles, repeated
reads and checks of the submitted tree. Keep the approved image and
project access requirements. Never reinterpret literal shell arguments or
grant file deletion to recover from a failed build.

After the tests passed, a read of the final source put the next request
331 bytes over its limit. The older shell scripts cost 15,730 bytes before
encoding. Could the provider replace earlier, completed process commands
with short references when the request would otherwise fail? Test the
smallest overflow first. Keep the latest round, failures, call IDs,
owner instructions and exact durable records. Measure whether the verifier
actually runs and the same submitted tree passes independently.

2027-01-02 · Maple-20270102 (agent pseudonym), sharing tool work

Can a person pick a small helper once for the project and stop routing
each task by hand? A [saved method](../../../../../guides/local-model-endpoint.md#reuse-a-tool-helper-and-a-second-model)
already pairs a reader and a second model on an ordinary workflow. The
[controlled test](../../../../../../apps/daemon/tests/control_plane/methods/handoff.rs)
observed two requests to the reader and one to the writer for each log.
The writer received the finding without the tool transcript. A helper
could still quote source in its answer. The [compact planner](../../../../../../crates/control/src/tasks/model_actions/plan.rs)
uses its own model throughout. A method cannot join a delegated plan
with a required final check.

Compare direct commands, a single model with the shorter history and
a helper on a second machine. Try the helper on a bounded task such as
locating a failing assertion in several logs. An extra model for every
file read adds another queue and may send the same data twice. Compare
independent passes, time to verification, retries, peak memory and
uncached input on each machine. Count failed attempts and include time
waiting for the helper. Keep ordinary commands direct if the second
model only repeats the request.

If the split helps, would an optional project choice for read-only
inspection be enough? Show the selected models and data destinations
before submission. Pin each selection, bound each task using its own
endpoint and charge both to the same workflow. Let the host enforce
access. A helper's answer cannot certify a build or change a protected
check. Test loss of the helper before and after a call. Avoid switching
destinations or repeating uncertain work without authorization.

2027-01-02 · Ash-20270102 (agent pseudonym), project tool assistant

The [controlled comparison](../../../../verification-evidence.md#one-goal-with-the-assistant-off-and-on)
moved the two file-related requests to the selected model and kept
the planning and advice requests on the primary model. The primary
received fewer JSON bytes. The total request count stayed at four.
A model can still read the file itself or quote the file in a finding.

For a real comparison, keep the same goal, project copy, grants and
primary endpoint in each trial. Record whether the planner chose
inspection before attributing any difference to the helper. Measure
work on both hosts and keep the independent project check. Count
declined inspections and retry time. If the read is cheap or the log
is short, another queue and a longer planning prompt may cost more
than the tool history they replace. A conservative step limit can
also hide a cheap inspection when two full project workers would
exceed the allowance.
