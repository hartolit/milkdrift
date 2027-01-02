# Verification and operational evidence

Use an observation that can establish the claim being made. Tests, current command readers and
actual-binary reports answer different questions. A controlled fixture can establish daemon
construction and recovery without establishing model quality, real-agent interoperability or
physical-host containment.

[Workflow](workflow.md#choose-verification-for-the-change) owns the required local checks.
[Status](../product/status.md) summarizes delivery and acceptance limits.
[Evidence tools](../../tools/evidence/README.md) explain the maintained Rust harnesses.
Raw logs, API inventories, timings and private fixture state belong under ignored `target/` or in
CI artifacts. Preserve source identity, commands, environment, executed cases, failures and limits.

## Project tool assistant on Linux

On January 2, 2027, revision `645f28a6` passed 33 static checks against
`0c2c14cb` and the [workspace gate](workflow.md#full-local-gate) on Linux
x86-64 with Rust 1.95.0, three build jobs and four test threads.
Of 1,762 listed cases, 1,752 passed and ten manual cases were ignored.
The count excludes the nested process used by the [environment test](../../adapters/local-secret/src/lib.rs).
Testing and listing took 7 minutes 29 seconds.
Default and all-feature API comparisons found only the optional
settings fields, the two selection types and the blueprint helpers in
[the API review](../reference/public-api-policy.md). Control, runtime
and daemon exports matched the base. Regenerating the web types
produced identical bytes.

### One goal with the assistant off and on

The [CLI and daemon comparison](../../apps/daemon/tests/control_plane/methods/assistant.rs)
ran the same goal in one project. Each run completed three tasks.
Two controlled HTTP endpoints returned a plan, a file request, a
finding and advice. The daemon read a real test log.

| Selection | Main model requests | Assistant requests | Who received the file result |
| --- | ---: | ---: | --- |
| Off | 4 | 0 | Main model |
| Reviewed reader | 2 | 2 | Assistant |

The main model still received the goal and could use its own project tools.
Its final worker received the same finding in both runs. With the assistant
on, the main endpoint received fewer serialized JSON bytes in total and
neither the log marker nor the tool call ID. The assistant had only
`read_file`. Both runs used four requests. The endpoints ran on one
machine with scripted replies. These results establish routing and the
request size comparison for this fixture. They do not measure real model
choices, tokens, elapsed inference time or hardware savings.

The first CLI test exposed generic error guidance on a stale generation.
A second assertion incorrectly assumed the planner lost its tools.
After the guidance and assertions changed, the test covered stale
generation refusal, clearing the selection, exact replay and a changed
request under the same ID. [Admission tests](../../crates/control/tests/model_admission/projects/checked/assistant.rs)
also exercised missing read access, a removed assistant, recovery after
two rejected plans, and the original goal reaching the reader without
earlier responses. The primary model retained the required final check.

### Project choice and recovery

Svelte checks, lint, 393 unit tests and the production build passed.
The [connected browser cases](../../apps/web/tests/browser/connected-task.spec.ts)
and [retained workflow cases](../../apps/web/tests/browser/z-canvas-seeds.spec.ts)
passed all 51 Chromium journeys with the Rust `--canvas-cases` fixture.
A project owner selected an assistant, lost the registration reply,
recovered the choice without a second submission and turned it off.
The harness stopped both daemons. Browser tests took 7 minutes 24 seconds
using private copies of the executables. They overlapped with the Rust
checks. A second web build matched the served files byte for byte.

## Tool selection and command history on Linux

On January 2, 2027, revision `cedbc3db` passed the 33 static checks
against `456f5114` and the [workspace gate](workflow.md#full-local-gate).
An earlier run at `6451c9a3` failed Clippy on two JSON comparisons.
The retry included those fixes and a regression for misplaced worker
options. Both default and all-feature public API inventories matched
the base for the capability host, model provider and runtime.

Of 1,752 listed cases, 1,742 passed and ten manual cases were ignored.
The count excludes the nested process used by the [environment test](../../adapters/local-secret/src/lib.rs).
Testing and listing took 6 minutes 47 seconds on Linux x86-64 with
Rust 1.95.0, three build jobs and four test threads.

### Fitting earlier commands

The [earlier Nightwatch refusal](#nightwatch-after-temporary-builds)
was 331 bytes over budget. A [controlled process loop](../../adapters/model-provider/tests/mock_endpoints/tool_loop.rs)
created the same shortfall using two real process calls and a loopback
model endpoint. The adapter replaced older verified output and then
the first command's arguments in the outgoing request. The latest
command and result stayed intact. The reduced request fit exactly
at its measured size. One byte less caused a local refusal after four
recorded entries, before a third request reached the endpoint.

The [history tests](../../adapters/model-provider/src/adapter/tool_history/tests.rs)
cover mixed calls, repeated IDs across turns, invalid references, missing
output and failed commands. The [build tests](../../crates/capability-host/src/model_loop/process/tests/build.rs)
compare the resulting worker request, task index and call allowance.
For a worker with temporary builds enabled the model can select a build
using just an argument list. A separate [project check](../../crates/capability-host/src/model_loop/project/tests.rs)
retains its fixed actions. The build tests stop at request construction.
The [installed commands](#installed-command-checks) ran on the earlier
revision. No new Nightwatch attempt established model adoption or completion.

### A tool helper and a second model

A [Linux daemon test](../../apps/daemon/tests/control_plane/methods/handoff.rs)
registered two controlled HTTP endpoints. Assigning the text-only
model to the file task failed before either endpoint received a request.
With the intended selections, the first model requested one read from
a read-only project. Its next turn received the failing assertion.
The second model received the first task's `final_text` as its sole bound
input. The test matched artifact identity and found no raw log, call
ID or tool list in the second model's request.

The same account saved both tasks and their connection as a method.
A second log in the same workflow produced a different finding with
the same two requests to the reader and one to the writer. This checks
[reusable task selection](../guides/local-model-endpoint.md#reuse-a-tool-helper-and-a-second-model).
Both endpoints returned scripted responses on one machine. The test
cannot measure model quality, latency or savings from a smaller model
on another computer.

## Temporary builds and recovery on Linux

On January 2, 2027, revision `05500dda` passed 33 static checks against
`1e856aa0` and the [full workspace gate](workflow.md#full-local-gate).
The first static run on this revision could not refresh the advisory
database because DNS resolution failed. The complete retry used the
usual online check. Of 1,743 listed cases, 1,733 passed and ten
manual cases were ignored. The test run and listing took 6 minutes 36 seconds
on Linux x86-64, Rust 1.95.0, with three build jobs and four test threads.

The [worker tests](../../adapters/managed-linux/src/worker/project/tests.rs)
check the original project claim and the narrower mount at entry. The
[image tests](../../tools/project-worker/src/project/tests/scratch.rs) cover
relative execution, preserved owner files, invalid entries and size limits.
The [host tests](../../crates/capability-host/src/model_loop/project/tests.rs)
force a failed check out of the conversation, retain a short excerpt
and clear it on success. Both provider mappings rejected duplicate tool
arguments in [ordinary and streamed replies](../../adapters/model-provider/tests/mock_endpoints/uncertainty.rs).

### Installed command checks

A disposable rootless Podman 6.2.1 installation used the approved image
with `temporary_builds` enabled. The CLI submitted eight commands through
the daemon against a write-enabled project. Each result was downloaded
again by artifact ID. The temporary working directory was under `/tmp`.
A relative overwrite affected only the copy. A direct write to
`/project/forbidden-note` failed with a read-only filesystem diagnostic.
Compiling Nightwatch succeeded and the next copy contained no executable.
A command with more than ten arguments preserved a literal dollar sign
and asterisk. Ordinary calls read the unchanged owner file and reported
`/project` as their working directory. The submitted tree remained unchanged.

The installed checker rejected the starter and the [previous submitted
tree](#nightwatch-with-stable-task-inputs). It passed the previous
source-only copy. One parallel container startup failed before the
checker ran. Repeating that case alone produced the expected refusal.

### Nightwatch after temporary builds

The CLI refused a stale project generation and accepted the current
preview. It submitted the [same goal and limits](#nightwatch-with-a-delegated-check)
once, with fresh request and project identities. Qwen used one
65,536-token slot. The daemon ran the workflow without further messages,
file changes from the operator or manual scheduling.

Qwen's first plan separated inspection, implementation and the final
check. The inspection reply reached the 4,096-token output limit. The
next worker read the same seven files again. It made a copy in `/tmp`
itself. Rust rejected a borrow after a move. The CLI tests then failed
because the executable was missing. The shell returned success after
cleanup. Qwen still corrected the code on the next attempt and passed
all 18 supplied tests. It wrote the two source files to the project and
ran the tests again in another copy.

Twice Qwen supplied `temporary` as an argument after the shell script.
Neither argument enabled the [temporary build option](../../tools/project-worker/README.md).
The worker chose the directory and copied the files itself.

After the tests the worker read back `planner.rs` and `main.rs`. Preparing
the next request needed 48,459 encoded bytes. The [input contract](../../adapters/model-provider/src/adapter/budget.rs)
allowed 48,128 after template overhead. [History reduction](../../adapters/model-provider/src/adapter/tool_history.rs)
can omit older output text but retains the latest exchange and earlier
call arguments. The three shell scripts alone contained 15,730 bytes
before JSON encoding. The adapter refused locally. Implementation failed
and its dependent verifier stayed queued. The workflow blocked after
812 seconds of active execution without a final check receipt.

| Task | Replies | Calls | Input tokens | Cached | Output tokens |
| --- | ---: | ---: | ---: | ---: | ---: |
| Plan | 1 | 0 | 846 | 0 | 768 |
| Inspect | 4 | 3 | 10,295 | 5,401 | 4,337 |
| Implement | 6 | 6 | 70,567 | 27,103 | 5,439 |
| Total | 11 | 9 | 81,708 | 32,504 | 10,544 |

The server processed 49,204 prompt tokens in 170 seconds across these
requests. The submitted project differed from the starter only in
`planner.rs` and `main.rs`. A separate read-only container with no network
passed all 18 tests, the sample, invalid UTF-8 rejection and 2,000
comparisons against exhaustive search on that tree. This establishes
the checker result independently. It cannot satisfy the workflow's
required check or show that Qwen used the new option. The disposable
installation was removed with no blockers.

## Repeated model input on Linux

On January 2, 2027, revision `138dc203` passed 33 static checks against
`6ae49a6c` and the [full workspace gate](workflow.md#full-local-gate).
Of 1,726 listed cases, 1,716 passed and ten manual tests were ignored.
The test run and listing took 6 minutes 35 seconds on Linux x86-64,
Rust 1.95.0, with three build jobs and four test threads.

The [mock endpoint](../../adapters/model-provider/tests/mock_endpoints/tool_loop/prefix.rs)
exposed a changed system header on the second request before the provider
used the dispatch selection. With the change, active process turns kept
their opening messages, prior exchanges and tools. Each appended the new
result. Exhaustion withdrew the tools. The [host tests](../../crates/capability-host/src/model_loop/process/tests.rs)
cover a 32,768-byte result, a 65,536-byte document and refusal of a
document one byte too large without guidance. The [planning fixture](../../crates/control/tests/model_admission/projects/checked.rs)
checks that even a long answer retains its digest downstream.

### Nightwatch with stable task inputs

After the builds, the CLI submitted the [previous goal and limits](#nightwatch-with-a-delegated-check)
once with fresh request and project identities. The same Qwen model used
one 65,536-token slot and `--cache-ram 0`. The current project preview
succeeded and a stale generation was refused. Nobody chose the steps,
supplied corrections or edited the project during execution.

Qwen proposed implementation followed by verification on its first try.
The implementation worker read the same seven files in two consecutive
calls, corrected its scheduler, then recovered from a failed test command.
All 18 supplied tests and the sample passed at that point. The worker
reported that it left the executable for the CLI tests.

The verifier corrected a missing revision on a replacement and called
`run_checks`. The checker rejected the extra executable. The verifier
edited the scheduler again and got the same refusal. Its tools could
replace source but could not remove a binary. With one call left, there
was no room for an edit and another check. The workflow blocked after
655 seconds of active execution without a passing receipt.

A separate read-only container with no network confirmed the refusal.
The only differences from the starter were `planner.rs`, `main.rs` and
`nightwatch`. A diagnostic copy excluding only the executable passed
all 18 tests, the sample, invalid UTF-8 rejection and 2,000 comparisons
against exhaustive search. That copy does not count as a workflow pass.
The same checker rejected the unchanged starter and passed the earlier
solution. The disposable installation was removed after inspection.

| Run or task | Replies | Input tokens | Cached | Processed | Output tokens |
| --- | ---: | ---: | ---: | ---: | ---: |
| Earlier delegated run | 19 | 125,410 | 0 | 125,410 | 8,641 |
| New planner | 1 | 821 | 0 | 821 | 316 |
| Implement | 9 | 79,741 | 45,038 | 34,703 | 5,518 |
| Verify | 7 | 47,368 | 38,339 | 9,029 | 2,559 |
| New run total | 17 | 127,930 | 83,377 | 44,553 | 8,393 |

For each run, the sum of input tokens minus reported cache hits matched
the server's prompt evaluation count. Its prompt time fell from 398 to
149 seconds. Total input grew by 2%. Both runs requested 15 tool calls.
The new plan skipped a separate inspection step and ended blocked.
These observations establish reuse on this endpoint. They cannot isolate
the effect of shorter handoffs or establish a general speedup.

## Checked delegation on Linux

On January 2, 2027, revision `459f4d2b` passed 33 static checks against
`011e8448`, the [full workspace gate](workflow.md#full-local-gate)
and 51 Chromium journeys using the production web build and two fixture
daemons. Of 1,718 listed Rust cases, 1,708 passed and ten manual tests were
ignored. The run and listing took 7 minutes 11 seconds on Linux x86-64,
Rust 1.95.0, with three build jobs and four test threads. The interactive
browser connection was unavailable. The live trial used the CLI.

After the negotiation change at `b50339e4`, all 33 static checks and
the workspace gate passed again, with the same counts in six minutes.
The [web client](../../apps/web/README.md) passed type checking, lint,
388 unit tests and the production build. All 51 Chromium journeys
passed again using the upgraded binaries. The generated definitions
matched the export. The generator warns that it ignores Serde's
`deny_unknown_fields` attribute. Rust still checks incoming requests.

The [checked planning tests](../../crates/control/tests/model_admission/projects/checked.rs)
use controlled responses. They cover a grant with room only for a report,
one with room for exactly one checked worker, a rejected plan repaired
across restart, missing evidence, refusal of partial redirects and
adoption of a successful correction. The CLI refused a stale project
generation in the disposable lab. Preview created no workflow.

### Nightwatch with a delegated check

The [benchmark](../../tools/evidence/examples/agent-bench/README.md)
prepared a fresh Nightwatch project and its goal. The CLI submitted
`workflow create` once with `actions.require_project_check` and automatic
format repair. The planner had no direct project access. The workflow
allowed 12 tasks, one at once, six model batches, three rejected responses,
three corrective failures, 12,000,000 ms of active execution and eight
tool calls per task. The [earlier Qwen settings](#nightwatch-with-a-reserved-check)
were retained with one 65,536-token slot. The server used `--cache-ram 0`.

Qwen's first plan created three workers in sequence. Nobody supplied
further instructions, edited files or chose the steps. Reported token
counts include repeated inputs.

| Task | Replies | Calls | Input tokens | Output tokens |
| --- | ---: | ---: | ---: | ---: |
| Plan | 1 | 0 | 821 | 632 |
| Inspect | 6 | 5 | 22,651 | 2,723 |
| Write code | 9 | 8 | 87,443 | 4,414 |
| Verify and fix | 3 | 2 | 14,495 | 872 |

The inspection worker recovered from an invalid file search. The coding
worker changed `planner.rs` and created `main.rs`. All 18 supplied tests
passed. The installed checker then refused a leftover executable. The
shell returned zero because its last command printed the checker's exit
code. Qwen read the failure, removed the executable and reran the checker.
The final worker inspected the files and called `run_checks`. The host
published a passing `project_check` receipt for call two. The daemon
recorded completion after 909 seconds of active execution.

A fresh container with the project mounted read-only and no network
repeated the 18 tests, the expected sample output, invalid UTF-8 rejection
and 2,000 comparisons against exhaustive search. Only the two requested
files differed. The same image rejected the unchanged starter and passed
a previously corrected control. This is one unattended success on one
project. The [five direct attempts](#nightwatch-with-a-reserved-check)
tested a different execution path.

The creation receipt and worker check survived a daemon restart. After
the [Control 3.25 change](../reference/versions.md) at `b50339e4`, the CLI
verified the original 3.24 request against its receipt and downloaded the
same check bytes. The workflow, worker definition and result were unchanged.
This checks recovery across the version change. The live model ran on the
earlier revision only.

## Checked project work on Linux

The [benchmark](../../tools/evidence/examples/agent-bench/README.md)
embeds the original tests. All six starter projects failed and six
separately prepared controls passed. For Nightwatch a copy from an earlier
trial passed the 18 supplied tests and sample but failed invalid UTF-8.
The corrected control also passed that case and the 2,000 comparisons
with exhaustive search. The checker ran again in a separate container
with a read-only project, no network and the same CPU, memory, process
and scratch limits. Candidate code runs in the container. This tests
ordinary mistakes and assumes a trusted worker image.

On January 1, 2027 the integrated build at `978b2f2f` passed 33 static
checks against `283a3039` and the [workspace gate](workflow.md#full-local-gate)
on Linux x86-64, Rust 1.95.0. With three build jobs and four test threads
the run and listing took 6 minutes 25 seconds. Of 1,700 listed cases,
1,690 passed and ten manual tests were ignored. This excludes a repeated
child invocation. Six additional example tests passed. Default and
all-feature inventories across six packages showed the
[project check selection and retired exports](../reference/public-api-policy.md#command-results-in-a-model-task).

The production web build, type checks, lint and 376 unit tests passed.
With the connected canvas fixture and two real daemons, 51 Chromium
scenarios passed in `connected-task.spec.ts` and `z-canvas-seeds.spec.ts`.
Those scenarios use controlled capabilities. Component tests covered
choosing a checked task, changed access, a mismatched preview and restricted
results. The interactive browser host was unavailable. The live trials
below used the CLI and the production daemon. A stale project version and
an incompatible executor were refused before creation. The corrected
preview showed the required output and started no workflow.

### Nightwatch with a reserved check

Five fresh copies of the same seven files used the same objective,
the same image and one writable Podman worker. The CLI submitted
one checked task with eight tool calls through `workflow create`.
The workflow allowed 12 tasks, one at once, six model batches and
12,000,000 ms of active time. The tool budget includes automatic checks.
These runs measure direct execution. They do not measure creation of
a task graph. Nobody edited the work or sent further instructions.

Vulkan llama-server used Qwen4 35B A3B AD-Q5_K_M with one 65,536-token
slot, temperature 1, top-p 0.95, top-k 20 and min-p 0. The profile sent
`reasoning_effort` set to `none`. The table sums reported input and
output tokens across the replies, including repeated context. Time is
the daemon's active execution time rounded to seconds.

| Trial | Seconds | Replies | Input | Output | Tool calls | Independent result |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| 1 | 273 | 7 | 35,856 | 2,796 | 7 | Five scheduler tests failed after a repair. |
| 2 | 283 | 7 | 38,973 | 2,808 | 8 | An equal score selected two observations over one. |
| 3 | 255 | 7 | 34,803 | 2,606 | 7 | The repair left two failures in gap handling. |
| 4 | 280 | 8 | 47,913 | 2,163 | 8 | All tests, sample, invalid input and exhaustive comparisons passed. |
| 5 | 302 | 7 | 40,755 | 3,060 | 8 | Four refused edits left the original starter unchanged. |

The host blocked all four failures. Trial 4 failed a check, changed the
scheduler on the seventh call and received the host's automatic eighth
check. Its required receipt points to that worker result. Independent
verification agreed. **One of five** met the target conditions.
The target of four passes remains unmet. The earlier trials used other
instructions, tools and acceptance checks, so these counts cannot
establish a change in model quality.

A separate sixth copy used the same server and limits with the profile's
effort override removed. The adapter marked omitted reasoning on three
responses. One reply stopped at 4,096 generated tokens. The run used
29,931 reported input and 7,485 output tokens in 502 seconds. It created
`main.rs` but left the original scheduler unchanged. Both checks failed.
One comparison cannot establish an effect of reasoning on reliability.

The fifth and sixth copies exposed a specific editing problem. Qwen put
the whole old file in the revision field. The initial error described a
stale revision even when the value had the wrong format. At `4a24db69`
the tool describes the 16 hexadecimal digits, the worker distinguishes
invalid format, stale edits and attempted recreation, and the checker
puts the failing assertion before the list of tests. These changes came
after the five scored trials. The revised image still rejected the
unchanged starter and passed the independent control.

### A delegated Nightwatch plan

The final Rust revision `4a24db69` repeated all 33 static checks and
the full workspace gate. The run and listing took 5 minutes 33 seconds,
with 1,690 passes and the same ten manual cases ignored. The six checker
cases, seven worker tests and five focused host cases also passed.

A separate CLI trial with that daemon restored the original Qwen profile.
The owner supplied the same project and limits and described how to
invoke the installed checker. The planner had no direct file access.
Its first proposal created an implementation step using `project` and a
dependent verifier using `check`. The two workers used eight process calls
each. The implementation worker's final request used 14,020 input tokens.
The verifier started with 2,086. The daemon accepted the plan and all
three tasks completed unattended in 1,148 seconds of active execution.
The 19 replies reported 155,080 input and 11,284 output tokens in total.

The verifier ran the installed check, encountered failures and edited
the scheduler again. A shell invocation could return success even when
an earlier command in it failed. The last task met its
[`successful_command` condition](../reference/control-api.md#command-results).
It had no `project_check` receipt for the final files. A separate read-only
run passed all 18 supplied tests, the sample, invalid UTF-8 and 2,000
schedule comparisons. Only `planner.rs` and `main.rs` changed. This
demonstrates one successful finite plan. Continuous assessment was off.

The intermediate worker image used here included the revised checker
and an older edit helper because the source directory had been copied
into an existing build directory. A further direct trial on that image
was interrupted when swap filled and available memory fell to 1.4 GiB.
The endpoint was stopped. The daemon recorded failure and the independent
build failed. Neither trial counts toward the five direct trials.

### Two fresh checks with the final image

A clean build matched both source directories. The installed helper
gave distinct diagnostics for creation over an existing file, source
text in the revision field and a stale revision. All three refusals
preserved the original directory. The starter and corrected controls
failed and passed respectively. The two comparisons used one model
at a time, the same sampling parameters, one 65,536-token slot and
`--cache-ram 0` to disable the extra server prompt cache. They used
the eight-call checked task and set effort to `none`.

| Model | Seconds | Input | Output | Outcome |
| --- | ---: | ---: | ---: | --- |
| Qwen4 35B A3B AD-Q5_K_M | 230 | 29,253 | 1,918 | Two scheduler tests still failed after repair. The status identified subtraction overflow and the line. |
| Ornith 1.5 35B A3B Q4_K_M | 58 | 7,564 | 224 | The model looked under nonexistent source and test directories. It left the starter unchanged. |

Both workflows blocked and both independent checks failed. These isolated
observations cannot rank the models or establish a safe memory ceiling.
The local model cache had no Mistral weights. No new weights were
installed. All three disposable managed installations reached removed
state and the fixture daemons and inference servers stopped.

## Planning within the grant on Linux

The [project admission cases](../../crates/control/tests/model_admission/projects.rs)
priced workers using the reviewed project even when the planner had no
tools. One format retry reduced capacity from two workers to one. Restart
preserved the saved offer. A typed batch could not bypass the cumulative
limit. The [host case](../../crates/capability-host/tests/registry/selection.rs)
used selected generations and the full tool allowance without entering a
capability. The [runtime cases](../../crates/runtime/src/tasks/planning.rs)
covered nested calls and the [previous Nightwatch grant](#nightwatch-with-named-steps).
It covered one planner and five command workers at their maximum duration.

On December 31, 2026 revision `7a35977c` passed the
[full local gate](workflow.md#full-local-gate) on Linux x86-64 with
Rust 1.95.0. After removing a redundant attribute all 33 static checks
passed against `4a829ba4`. With three build jobs and four test threads
the run and listing took 6 minutes 44 seconds. Of 1,681 listed cases,
1,671 passed and ten manual tests were ignored. This excludes a repeated
child invocation. Default and all-feature comparisons for six packages
showed the [planning interfaces](../reference/public-api-policy.md#estimating-a-delegated-plan)
and the renamed preview flag.

### Nightwatch with a worker limit

The production browser build used Node 26.15.1 and the same scheduler
goal, files, Podman project settings and limits as the previous trial.
Vulkan llama-server reported one 65,536-token slot for Qwen4 35B A3B
AD-Q5_K_M. The profile allowed 59,392 input and 6,144 output tokens.
No one changed a running workflow, supplied a follow-up or edited the
generated files. Independent checks took place after settlement.

On `7a35977c` Qwen chose a single worker with a required command check.
It built the programs, passed five reader tests and failed four of seven
scheduler tests. It changed the gap comparison and preserved chronological
order. It then corrected its use of a moved value. Its eighth command
saved the change. The browser reported two completed tasks and one
unsuccessful command. The worker's answer was a tool call printed as text.
The host had observed a successful write, but the rebuild in the answer
never ran. There was no CLI test or sample result.

Rebuilding the two saved source files against untouched supporting files
passed all 18 tests. The sample printed `score 25` followed by `A D`.
The scheduler also matched exhaustive subset selection on 2,000 generated
cases. An additional invalid UTF-8 input caused a panic and exit 101
instead of the requested exit 2. Passing the supplied tests did not
establish that every invalid input was handled.

### Nightwatch with room to retest

Revision `14ec9f09` showed the per-worker call limit next to the maximum
step count. It asked the planner to leave room for fixes and retesting.
The [provider fixture](../../adapters/model-provider/tests/mock_endpoints/tool_loop.rs)
checked reminders at two, one and zero calls remaining for a required
check. Optional receipts kept the usual instructions. The requests contained
no stale reminders and needed no extra model turn.

The same Linux gate passed all 33 static checks against `4a829ba4`.
The run and separate listing took 6 minutes 22 seconds with the same
parallelism. Of 1,684 listed cases, 1,674 passed and ten were ignored.
The API comparisons showed no further changes.

With the same goal, limits, model and a fresh copy of the seven files,
Qwen proposed three project workers in a chain. It gave them implementation,
verification and a final rerun. None requested a successful command receipt,
so the additional worker reminders were not exercised in this live run.
Both browser plans fit the unchanged grant. Two runs do not establish how
often a model will choose a useful split.

The first worker used all eight calls and left extra copies under `src`.
The verifier ran a shell command that reported a missing Cargo manifest
and then printed the expected sample. The command exited successfully.
The verifier added a manifest and ran the unchanged tests through Cargo.
Five reader tests passed. Two of seven scheduler tests failed. The
greedy algorithm missed a higher score and failed a tie case.

The next reply reached the runtime's [4,096-unit request limit](../../crates/runtime/src/lib.rs).
The server logged 10,721 prompt tokens and 4,096 generated tokens. The
daemon reported `malformed_response`. The length is consistent with a
cut-off reply, though the log cannot establish the exact parsing error.
The browser showed two completed tasks, an uncertain verifier and a queued
final check. The workflow stayed blocked. No one reconciled the effects
or resumed the workflow.

An independent Rust 2024 rebuild using only the two requested files and
the original supporting files passed 15 of 18 tests. It reproduced the
two scheduler failures and failed the CLI's no-gap case. The sample
passed. Both trials preserved the supplied tests, reader, types and data.
The local model servers and temporary worker installation were stopped
after testing and the installation was removed.

## Planning by name on Linux

The [admission tests](../../crates/control/tests/model_admission/plans.rs)
covered a restart, direct dependencies, missing answers and questions for
the owner. Saving a plan as input could not finish the goal. The
[project tests](../../crates/control/tests/model_admission/projects.rs)
checked access against the selected project and refused stale settings
or a command check without a process tool. With a
[controlled provider](../../adapters/model-provider/tests/mock_endpoints/tool_loop.rs),
a task requiring a receipt passed with an observed successful command
and failed when the model claimed the same success without running it.
[Host tests](../../crates/capability-host/src/model_loop/commands.rs)
also checked that an earlier success cannot hide a later failure.

On December 31, 2026 the code committed through `57969ac2` passed
the [full local gate](workflow.md#full-local-gate) on Linux x86-64
with Rust 1.95.0. All 33 static checks passed against `c885629b`.
An earlier listing lost a daemon library during a concurrent rebuild.
The repeated workspace run with six build jobs and four test threads
took 15 minutes. Its separate listing contained 1,673 cases. Of these,
1,663 passed and ten manual tests were ignored. This excludes a repeated
child invocation. Default and all-feature public API comparisons across
the four changed packages showed only the [documented runtime additions](../reference/public-api-policy.md#command-results-in-a-model-task).
The browser used the production build with Node 26.15.1.

### Nightwatch with named steps

Three [browser](../../apps/web/README.md#start-with-a-goal) starts used
the same Rust scheduler goal and seven starter files. A local Vulkan
llama-server ran Qwen4 35B A3B AD-Q5_K_M. The planner had no tools.
Workers could use a writable Podman project. The limits were 12 tasks,
six batches, one active task and eight tool calls per task. The daemon
could retry malformed proposals and finish on settlement. No one edited,
approved or resumed any of these workflows after starting them.

With a 131,072-token context Qwen first asked the owner for files already
in the project. The workflow paused with the starter unchanged. After
the guidance explained that workers could inspect the project, a fresh
start produced six workers in one accepted proposal. Qwen chose no
command checks. The scheduler worker returned an attempted tool call as
text after four failed commands. Its answer satisfied the text requirement.
The next worker built the CLI and left two extra source files. The daemon
refused further work on a clock error during host memory pressure. Linux
later stopped the model server while Rust binaries were linking.

Rebuilding just the two requested files with the original supporting
files passed all five reader and seven scheduler tests. Four of six CLI
tests failed. The first line was `25` where the tests expected `score 25`.

The last start used a clean project and a 65,536-token context with
6,144 tokens reserved for the reply. The planner saw a linked example
of editing and checking, with guidance to preserve the owner's file
restrictions and commands. Qwen proposed eight workers in one batch.
Qwen linked inspection and editing to separate reader tests, scheduler
tests and a build. The plan required all three before the sample run,
then CLI tests and final verification. Qwen chose command checks for
the last six workers.

The five reader tests passed. Across four scheduler test runs Qwen
passed four, six, one and finally all seven tests. The build succeeded.
The browser then showed six of nine tasks completed, including the
planner. The [cumulative execution grant](../../crates/runtime/src/tasks/account.rs)
could not reserve another worker's maximum duration. The sample step
failed before entry and the CLI and final checks stayed queued. The
workflow remained blocked. The 12,000,000 ms active time limit and
the 48,000,000 ms execution grant were separate bounds.

For this configuration the [host](../../crates/capability-host/src/model_loop/reporting.rs)
allowed nine model requests at 360,000 ms each and eight
[attached process calls](../../adapters/managed-linux/src/worker.rs)
at 782,255 ms each, including helper and cleanup time. That amounts
to 9,498,040 ms per worker. Five workers and the initial model request
account for 47,850,200 ms even when commands finish early.

Only `planner.rs` and `main.rs` changed among sources. The other six
starter files matched their original hashes. In an independent copy,
`rustc --edition 2024 --test` on each test file, with `main.rs` built as
`nightwatch` before CLI tests, passed all 18 cases. Running
`./nightwatch 5 < tonight.csv` printed `score 25` then `A D`. The
scheduler also matched exhaustive subset selection on 2,000 generated
small cases. A separate invalid UTF-8 input caused a panic with exit
101 instead of the required exit 2. These checks ran after the stop
and do not count as workflow completion.

This tested ordinary delegation. The model context and guidance changed
between runs. These observations cannot isolate either change or
establish a success rate for ongoing assessment.

## Adaptive context on Linux

The [provider tests](../../adapters/model-provider/tests/mock_endpoints/accounting.rs)
measured the HTTP body after message joining and JSON escaping. Two
independently verified inputs shared one copy when space was tight.
The recorded digest and reservation matched the sent bytes. Reducing
either limit one byte below the compact request stopped it locally.
Removing the second artifact still failed verification.

The [review case](../../adapters/model-provider/tests/mock_endpoints/context.rs)
kept both answers, both request identities and the failed command’s
diagnostic. The [process case](../../adapters/model-provider/tests/mock_endpoints/tool_loop.rs)
ran two commands in three model requests at both limits. With one byte
less space than the full request, the last turn kept the newest output
and replaced the older copy with its reference and omitted byte count.
These controlled cases exercise the space limit without a summarization call.

On December 31, 2026 the code committed as `7ec08325` passed the
[full local gate](workflow.md#full-local-gate) on Linux x86-64 with Rust
1.95.0. All 33 static checks passed using `c6d139f5` as the change base.
With four build jobs and two test threads the workspace suite took 13
minutes. Its list contained 1,662 cases. Of these, 1,652 passed and ten
manual cases were ignored. The count excludes a repeated child invocation.
Default and all-feature public API comparisons across the four changed
packages showed only the [command result media type](../reference/public-api-policy.md#command-results-in-a-model-task).
The browser used the production build with Node 26.15.1.

### Nightwatch with Qwen

Eight independent starts from the [browser](../../apps/web/README.md#start-with-a-goal)
used Qwen4 35B A3B AD-Q5_K_M on a local Vulkan llama-server. Each
delegated a Rust scheduler and CLI to the model. Automatic format retries
and completion on settlement were enabled. The planner could add workers
within 12 tasks and six batches. No one edited, resumed or approved a
workflow after starting it. The proposal guidance, schema and initial
instructions changed between trials, so these are diagnostic observations.
This exercised ordinary delegation. Ongoing assessment still has separate
approval rules.

Early proposals included malformed edits, a plan saved as an input and a
request for access. The input alone let the workflow settle without a
worker. The endpoint refused a planner using both tools and structured
output. An unreadable reply in another run left an uncertain result.
The [planner example](../../crates/runtime/src/tasks/authoring.rs) then
matched the field order offered to the decoder. Qwen corrected an invalid
proposal and created a worker. That worker named executables without an
absolute path, so the container refused the calls before execution.

The last goal included a valid worker command example. Qwen proposed
six workers and repaired two missing titles, then used workflow generation
11 for project generation 2. Admission rejected the batch and waited.
All seven source and data files retained their original hashes. The CLI
was absent. An independent copy of the starter passed four of seven
scheduler tests. No run met the build and test requirements. The highest
recorded input reservation was 42,800 of 65,536 units. Only the controlled
cases above establish what happens when the request exceeds its allowance.

## Delegating one goal on Linux

The [CLI](../../apps/cli/README.md#delegate-a-workflow) and
[browser](../../apps/web/README.md#start-with-a-goal) used independent
daemons with the same controlled Rust provider. Each started one workflow
with a goal and brief. Three proposals led to eight retained tasks.
Two research tasks overlapped. A failed task stayed visible after a
successful correction supplied the final report. The browser issued
one start and no follow-up edits. Repeating the CLI command returned
the same receipt. An unsupported model was refused before submission.
The fixture supplies the decisions, so this checks execution and recovery
without measuring a local model’s planning ability.

[Control tests](../../crates/control/tests/model_admission/authoring.rs)
also exercised a goal without attachments. A second planner read a
worker’s named output without seeing its predecessor’s ID. The last
worker settled the workflow without an explicit finish action. The
[revision tests](../../crates/control/tests/model_admission/assessment/revisions.rs)
checked that a selected result still pointed to the exact frozen artifact.

We compared UTF-8 bytes against `2aa4e740` with the same fixture inputs.
The first two rows include the schema in the serialized invocation inputs.
The other rows isolate different costs and cannot be added to them.

| Controlled measurement | Before | After |
| --- | ---: | ---: |
| Ordinary planner, no attachments | 2,970 | 2,769 |
| Review with one selected source | 9,600 | 8,749 |
| Review instructions with a selected replacement | 3,594 | 1,991 |
| HTTP request body with one text artifact | 1,453 | 1,238 |

These are byte counts. Token use depends on the endpoint. The adapter
still reads and verifies the selected content. A review that cannot
fit required evidence still needs a narrower selection.

The December 31, 2026 run used the code committed as `b838ac7c`,
Rust 1.95.0, Node 26.15.1 and Playwright 1.64.0. All 33 static checks
passed. The default and all-feature public API inventories for runtime
and model-provider matched the base. Frontend type checks, lint, build
and 370 unit tests passed. Chromium passed 44 connected cases and four
ongoing reviews. A first run exposed a race between refresh and live
progress. After the fix, the second editor retained its draft, saw
that the task had started and sent no second edit.

One daemon missed the five-second readiness limit before a peer test
connected during concurrent browser and workspace checks. That case
passed alone. With the browser fixtures stopped and two test threads,
the [workspace gate](workflow.md#full-local-gate) passed 1,638 automatic
cases. Test names matched all 1,648 discovered cases after accounting
for the repeated credential check in a child process. Ten manual cases
remained skipped. The quiet test run took 7 minutes 43 seconds. Allow
separate time for the daemon tests on this host. Private logs are in
`target/delegate-2GZJZfDy/`.

## Review authority and recovery on Linux

On December 27, 2026 we tested clean `b8449ee8` on Arch Linux with
Rust 1.95.0, Node 26.15.1, Chromium 156, rootless Podman 6.2.1 and
systemd 263. This repeats the [earlier qualification](#reopened-review-on-linux)
after a further independent review found gaps. The private directory
`target/sprint4/continuity8/` holds checksums, commands, results and
timings. Office updates used a separate checkout.

### What the independent challenges changed

| Question | Observed on the integrated revision |
| --- | --- |
| Can a reviewer revise the owner's replacement or acquire its publication? | [Control and redb](../../crates/control/tests/model_admission/assessment/revisions.rs) covered uninterrupted and extended grants, stale replies and restart. An unselected replacement left the old scope. Selecting the publication explicitly made it available. An unchanged blocked reader could still be revised. A reservation alone could not prove an older revision was commissioned. |
| Can editing a check restore spent rounds? | [Grant cases](../../crates/control/tests/model_admission/assessment/grants.rs) changed name and verdict together and in either order. The same one-round ceiling refused all three. A further probe spent another round and restored the old verdict. The first implementation refunded that round. The maintained test now keeps both. Adding an independent check separately kept its own balance. |
| What does withdrawal stop? | The [Control test](../../crates/control/tests/model_admission/assessment.rs) compared preview and acceptance for queued, frozen and entered reviewers. The first two requested a stop despite continued direction membership. The third could settle. A separate Rust fixture varied grant ID, revision, digest and revocation one at a time. Every mismatch prevented funding under the old claim. The scoped owner could still withdraw. |
| Can inconsistent comparison records be accepted? | [Storage tests](../../adapters/redb-store/tests/task_workflows/decisions.rs) refused malformed digests, mismatched pending coordinates, unresolved freeze and entries without proof. They accepted enrollment with an open attempt and manual entry. A matched storage envelope with excess comparisons failed offline checking. The count bounds possible attempts. Runtime still compares the effective inputs. |
| Can an access change restore a stale choice? | The [application](../../apps/web/src/App.test.ts), [method](../../apps/web/src/components/Methods.test.ts) and [project](../../apps/web/src/components/Projects.test.ts) tests changed scope during reads, on a first hint without a cursor and on resync. Queued purpose, links and withdrawn folder choices cleared. A pending rename survived an unrelated root change. Rechecking a browser choice did not send a typed path. |

A second reviewer found that renewing a grant dropped a redirect's
dissent. The first repair changed selection but omitted the source from
the bounded read. The new regression checks the actual manifest and
publication binding after renewal. The redirected manual measurement
cases exercised settlement on both sides of redirect. Entry, expiry,
failed publication and blocked readers were checked separately from
future review permission. A frozen verifier was recorded as unentered
until the durable invocation boundary.

The [stopped-store checks](#review-history-and-permission-costs) in
`store/frozen1/` passed eight reader cases with 24 conversions of
22 archived physical 47 and 48 inputs. All 21 growth counters matched
the prior run. With 31 queued tasks the replacement read and changed
zero task rows in all three stores. The 4,096-ID copy retained a
3,003-byte document and a 1,026-byte decision and wrote 131,392 bytes.
Redirect read 90 rows in each store. Original and withdrawal receipts
replayed and changed requests conflicted after restart at 4,095 and
4,096 commands and at byte exhaustion with 1,056 commands. All 1,236
reader, helper and source checksums matched after the runs.

### Gate and clients

All 33 [strict checks](workflow.md#strict-static-gate) passed with
`--secret-base 3b2f0612`. Tool probes passed 13 checks and rejected
three deliberately invalid inputs. The workspace run and separate
listing matched 1,610 cases by suite and name. The 1,600 automatic
passes included 16 doctests. A credential test repeated in its child
process. Ten manual tests were listed separately. The [release stress
suites](workflow.md#storage-boundary-stress) passed 351 cases. The CLI
retained eight tasks from one initial client task and three accepted
model batches. Both external scenarios succeeded only in fixture mode.

Both [API inventories](../reference/public-api-policy.md#review-method)
covered 21 libraries. In `target/public-api/s4-continuity-b8449ee8`,
runtime, persistence and Control protocol differed from `s4-reopen-db569b14`.
The original `s4-base` comparison also includes model, model provider
and evidence changes. Runtime exposes typed review status and binds
authority before returning a preview. The convenience batch call is
absent from defaults. The product feature tree excluded test and
evidence features. A separate local profile exercise checked matching
session choices for ordinary names and for names beginning with
`workflow.` and `controller.`. A scoped observer received neither list.
The Rust documentation build retained the known `ts-rs` attribute warning.

The offline web install, diagnostics, lint and production build
passed. One [draft overflow case](../../apps/web/src/App.test.ts)
exceeded its five-second test limit during concurrent compilation.
It passed in 3.70 s alone and 4.22 s in the unchanged 292-test rerun.
The [two-client comparison](../../apps/web/tests/browser/comparison.spec.ts)
recovered both lost replies. Discovery to answer took 3.43 s and
the browser follow-up 8.78 s. The workflow finished at generation
65 and reopened at 66. Both publications in pair 0, selected before
the run, matched the inputs used for physical recovery.

In Chromium the two paging rehearsals preceded the complete 51-case
canvas suite. The [receipt checks](../../apps/web/tests/browser/z-canvas-seeds.spec.ts)
matched the selected task to its receipt, focused the panel and read
the result with one submission each. The two off-page results at 51
and 152 tasks took 4.34 and 1.23 s respectively. The on-page control
at 52 took 1.86 s. The CLI recovered the lost reply at 51 and revised
a reader to depend on that result. Populated search needed one choice
over five pages in 2.62 s. Five matched comparisons passed. Mixed
and incomplete evidence failed verification as intended.

Four [assessment cases](../../apps/web/tests/browser/assessment.spec.ts)
checked who could approve, the ceiling after exchanged names, a
superseded proposal and current evidence. The browser retrieved the
restarted peer result once. The fixture exited after disconnect.
This makes 57 Chromium cases in addition to the two rehearsals.
The sessions used local controlled identities. No volunteer took part.

### When proof arrives during a pause

A disposable variant of the [two-daemon test](../../apps/daemon/tests/two_daemon_peer/recovery/redirect.rs)
moved peer proof ahead of repair and resume. It omitted the intervening
untrusted input edit. The proof cleared the single uncertain start
and released one of six reservations. The pause remained in place.
This used the local process fixture. The managed runs kept the original
repair-first ordering.

The first unpaired investigation ran alongside workspace, browser
and growth checks. After resume the two report readers entered
45 ms apart. They completed in 6.01 and 6.47 s. The provider saw
the sixth review 13.10 s after the resume marker. The twelve-second
wait for a controlled response expired before polling the workflow.
The stopped copy retained both reader completions and the new review
response awaiting admission. Removal and shutdown succeeded. The
timing establishes a late request. It does not isolate disk delay
from scheduling or establish reliable operation within that deadline.

We repeated the unpaired investigation after the workspace, browser
and growth runs ended. With the original binaries and deadline the
sixth wait took 6.52 s. The workflow stayed blocked at generation 251
without approval. The paired run took 6.58 s at that wait. Both
published digests matched. The owner approved at 255 and finished at
256. Reopening at 257 required another approval at 258 before finish
at 259. Both runs preserved the old references and failed work,
resolved the original peer entry after repair and ended with no
active starts, uncertain waits or pending releases.

We matched the ten manual successes to the ten listed names. They
comprised six [managed Linux cases](#podman-project-attachment),
peer turnover, browser recovery and the two physical investigations.

The deliberate mismatch used the first trace from pair 0 and the second
from pair 1 in the positive test. The verifier failed where the test
expected completion and the process exited 101. This negative control
is excluded from the ten passes. The timeout, quiet repeat, matched
run and mismatch all recorded managed removal and confirmed service
shutdown. Host inspection found no remaining test containers, units,
Quadlet files or project mounts. All 123 earlier volumes remained.
The 18 new labelled volumes were unmounted and matched their owners.
We retained them under the preservation policy. These checks do not
supply missing removal receipts for earlier revisions.

### Growth and competing requests

The [growth harness](../../tools/evidence/README.md) reached 8,192
admissions and restarted in all three modes. The withdrawal control
retained one task, one reservation and a 2,474-byte document. Restart
to readiness took 353 ms. Both active modes refused additional work at
4,096, 6,144 and 8,192. They recorded 27 controlled model calls,
8,129 stops before entry, 8,161 expirations and 31 retained tasks.
Direction eight survived in the steered case. Repeating the final
same-value edit rewrote zero task rows in both runs. The counters
included 34 task reads since the prior commit and a 1,077-byte decision.

| Active mode at 8,192 | Document bytes | Charged receipt bytes | Restart to ready | Reserved output bytes |
| --- | ---: | ---: | ---: | ---: |
| Ordinary | 2,449 | 20,818,557 | 319 ms | 0 |
| Steered | 4,297 | 20,816,150 | 1,831 ms | 0 |

The active runs overlapped other checks. These are individual restart
observations. They do not measure the incremental cost of steering.
Maximum document sizes were 2,537 and 4,440 bytes across 9,340 and
9,318 commits respectively. The largest indexes were 8,360 and
8,822 bytes. Only the surviving report retained its hold after
cancellation. Both it and the waiting neighbor completed. Late stops
preserved completion and charges. Stop replay succeeded and changed
reuse conflicted.

The [72 contention trials](../../tools/evidence/README.md#measure-competing-workflow-requests)
ran separately under the unchanged ten-second HTTP and fifteen-second
trial limits. Neither store recorded a timeout, overload or resync.
We matched request IDs to the corresponding daemon log. The direct read,
stop and new start reached the queue during the first search turn in
all 12 heavy trials with controls. Each heavy search read 100,000,000
bytes across 26 requests. No turn exceeded 4,000,000 bytes. The longest
turn took 321 ms and the longest search took 5.45 s.

With both controls and an active observer, these were the sample maxima
in milliseconds. Observation times include polling.

| Store | Direct read | Stop queue wait | Stop reply | Stopped observed | New start observed | Whole search |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Fresh | 432 | 292 | 319 | 895 | 918 | 5,088 |
| Populated | 193 | 307 | 348 | 1,028 | 1,049 | 5,446 |

The web and daemon tests also exercised empty continuations, dropped
replies, cancellation, late results and renewed access checks on resume.
Cancelling a client read cannot prove a running operation stopped.

### Scheduling and limits

Three workers owned separate runtime, storage and browser changes.
The coordinator handled shared interfaces, Rust builds and integration.
The workers then checked each other's decisions. The new cases above
came from those challenges. We retained the initial failures and the
corrected tests. A withdrawal test originally treated a frozen start
as entered. We moved its observation to the executor's entry callback
and kept both cases. We also separated executor loss from grant change
in the daemon test so each refusal could be observed.

The first timing record was at 21:55 UTC. Implementation, review and
focused checks took about 20 minutes before the freeze at 22:14:56.
During qualification the 3 min 28 s strict run overlapped the
release builds. Collecting debug test paths took 54 s including a
Cargo lock wait. The web gate finished 53 s before the release pins
were ready. Browser fixtures occupied 11 min 56 s and overlapped
the 6 min 24 s workspace run, 69 s API review, conversions and
about ten minutes of active growth. After the failed peer run,
we waited about 5 min 29 s for other work to finish. The remaining
sequence was browser recovery, the three isolated investigations,
then contention. Reserve a quiet period for physical recovery as
well as timing trials. We have no equivalent serial run for a
speed comparison.

From freeze to final hash verification took 21 min 54 s, including
3 min 39 s for contention. The 1,149 tracked file hashes, release and
debug pins, profile helper, browser build and selected publications
matched after the runs. The dependency checks passed with duplicate
version warnings for `getrandom`, `r-efi` and `syn`. These local results
leave live provider interoperability, a physical second device, hosted
CI and unassisted operator acceptance unverified.

## Reopened review on Linux

The [first qualification](#review-continuity-on-linux) missed several
ways to change a review or return to an answer. On December 27, 2026,
we repeated the [full gate](workflow.md#full-local-gate) on clean
`db569b14` with executable changes through `14923c03`. We used the
same Arch Linux host, Rust 1.95.0, Node 26.15.1, Chromium, rootless
Podman 6.2.1 and systemd 263. Private `target/sprint4/reopen/qualified7/`
holds the revision, environment, hashes of tracked files, client build,
profile binaries, helpers and readers. A separate checkout held handoffs
while the tested files stayed fixed.

All 33 strict checks passed with `--secret-base 3b2f0612`. The probes
passed 13 checks and rejected the three deliberate defects. Matching
the all-feature workspace run to a separate list by suite and name
accounted for 1,597 cases. Of these, 1,587 passed automatically,
including 16 doctests. A child process repeated one credential test.
The [release stress suites](workflow.md#storage-boundary-stress)
passed 350 cases. The CLI journey retained eight tasks after one
client task and three model batches. The process and model scenarios
in `external/report.json` succeeded in controlled fixture mode only.

Both [API inventories](../reference/public-api-policy.md#review-method)
covered 21 libraries. Against `target/public-api/s4-base`, the four
package changes from the first qualification remain. Runtime now
reports the requirement's cumulative charge to the daemon. A fifth
package, evidence, passes the original deadline through the CLI,
including edits with standard input, and the comparison executable.
The product feature tree excluded the test and evidence features.
The dependency checks passed. The Rust documentation build still
reported the `ts-rs` attribute warning.

The removed generic file and artifact choices stayed absent from
model and provider exports. The [endpoint cases](../../adapters/model-provider/tests/mock_endpoints/direct.rs)
rejected inline and stored unsupported parts before HTTP entry.
The [peer cases](../../adapters/peer-http/tests/peer_service/artifact_transfer/model.rs)
checked transferred bytes before invocation and replayed the receipts.
Legacy inspection stayed private to conversion. The optional public
index projection and caller-supplied list of released pins stayed
absent. Storage derives releases from the change in protections.

### Keeping a reader through a change

The [Control tests](../../crates/control/tests/model_admission/assessment/revisions.rs)
distinguished a newly proposed reader from one already waiting when
its producer settled without the required output (F4). The former
was refused. Extending an active review or amending its approver kept
the unchanged reader visible for revision. A response based on the
old observations could no longer act. Restart, a superseded definition
and withdrawal tested the limits of that continuity. The owner could
still withdraw after an unused executor disappeared.

The [manual measurements](../../tools/evidence/src/bin/connected-tasks/assessment/manual.rs)
settled on opposite sides of the redirect (F1). In each case the
restarted reviewer spent one round, the renamed attempt was refused
and no task was added. A running verifier changed from frozen to
entered while its report was still outstanding (F3). The
[grant tests](../../crates/control/tests/model_admission/assessment/grants.rs)
and stopped copies rejected the superseded premise even when the
verifier had not yet returned a report.

Independent review also challenged the [writer](../../adapters/redb-store/tests/task_workflows/decisions.rs).
Resubmitting an unchanged task row had let a reservation change.
A second test reproduced a pending comparison surviving freeze.
The corrected writer refused both and required entry to append the
resolved comparison for the same version. Refusals left the charged
storage unchanged. The matching transitions succeeded, with the
store reopened between freeze and entry and again after entry.

Eight archived reader cases in `copies7.log` repeated the stopped
examples from physical 47 and 48, including both sets of physical
48 fixtures. They reproduced the [inherited permission costs](#review-history-and-permission-costs).
At live width 31 the replacement read and rewrote zero task rows in
all three stores. Redirect read 90 in each. The 4,096-ID copy wrote
131,392 bytes on replacement and kept a 3,003-byte document.
`withdraw7.log` confirmed conversion, withdrawal, restart, exact
original and withdrawal replay and changed-request conflict at
4,095 and 4,096 commands and at byte exhaustion with 1,056 commands.
The source hashes matched. The workspace also checked supported
markers, damaged copies, interruption and held writers.

### Returning after an access change

The [client tests](../../apps/web/src/App.test.ts) supplied a rejected
stream cursor and a first hint without a previous cursor. A delayed
response had been able to restore earlier results. An independent
review then found that draft titles could remain visible after the
workflow left the current views. The browser now hides those labels,
rechecks access when opening the draft and removes a denied draft.
Tests also moved a selection off the page during a read and changed
the grant during a download. Ordinary updates still allow the same
answer to finish downloading.

The offline install, checks, lint, 280 unit tests and production build
passed. Two focused Chromium tests ran before the complete suite.
With the release daemon the [receipt cases](../../apps/web/tests/browser/z-canvas-seeds.spec.ts)
recorded one submission and the exact selected ID for every follow-up
(F6). The elapsed times to a readable result were 2.53 s for task 51,
1.86 s for the on-page control at 52 and 1.66 s for task 152 outside
a later page. The CLI verified the lost reply at 51 and revised a
visible reader to refer to the answer before the browser recovered
it. The populated search covered nine pages in 4.12 s with one
**Find next match** action.

All 51 connected and canvas cases passed. In the comparison case,
the browser and CLI each recovered the other's lost reply. The
browser took 3.83 s from discovery to the answer and 3.53 s for
its follow-up. All five pairs passed. Both mixed and incomplete
observations failed comparison. The owner approved separately,
finished at generation 64 and reopened at 65 with fresh approval
required. The CLI, alternate credential and comparison processes
share the visit's 120-second deadline. Two exhausted-budget tests
checked refusal before spawning a child.

All four [assessment cases](../../apps/web/tests/browser/assessment.spec.ts)
passed. After the exchange and restart, the one-round ceiling for
the spent requirement was refused. Two rounds allowed the owner
to fund its second execution (F2). The CLI used the cumulative
charge even when a grant name had been reused. A separate approver
could inspect the clock report without being offered either owner
approval (F5). The [daemon tests](../../apps/daemon/tests/control_plane/direction.rs)
compared the published verdict and its inputs with what each grant
allowed. In the last Chromium case the returning reviewer requested
the original peer result once. We signalled the fixture to stop on
disconnect and checked its exit. This brings the total to 57
Chromium cases, excluding the two rehearsals.

### Interrupted peers and cleanup

The ten manual outcomes matched the ten listed names. They comprised
six [managed Linux cases](#podman-project-attachment), release peer
turnover and restart, the browser recovery and two
[interrupted investigations](../../tools/evidence/README.md#check-an-interrupted-measurement).
All used controlled fixtures. The project worker used the preloaded
Slotbook image and a disposable project.

The two investigations kept the original measurement and its receipt
through restart. The stale proposal admitted nothing. The stale
resume failed and the exact resume replayed. Three lookups
left the original entry uncertain. The reviewer proposed a repair
and the owner adopted it before the fourth lookup resolved that
entry. We checked one physical measurement per investigation, independent
executor release and no remaining uncertain wait. The old report
remained held. With unrelated intervals the workflow stayed
blocked at generation 250. With pair 0, selected before the run,
the owner approved at 255 and finished at 256.
Reopening at 257 left the workflow waiting until another approval
at 258 allowed finish at 259. The round-six waits were 6.31 and
6.18 s respectively. The reverse order of peer proof and repair
was examined in source only.

For a separate negative control we supplied the first trace from
pair 0 and the second from pair 1 to the positive test. Both
`mixture5` and `mixture7` exited 101. The [verifier assertion](../../apps/daemon/tests/two_daemon_peer/recovery/redirect.rs)
expected completion and observed failure. This was the intended
mismatch. We excluded it from the ten manual passes. The failure
path reported successful shutdown.

Each final investigation, including the mismatch, recorded managed
removal and confirmed exit of the origin, relay, serving daemon,
measurement daemon and provider. Inspection found no remaining
test container, loaded unit, Quadlet file or project mount. All
108 earlier volumes were still present. We matched 15 new labelled,
unmounted volumes to the three investigations, the public project
worker and the reapplication case. We preserved them all. These
checks do not supply missing removal receipts for earlier timeouts.

### Growth after two renewals

The [withdrawal control](#admission-and-restart-costs) again reached
8,192 admissions with one live task, one reservation and a 2,474-byte
document. Restart took 354 ms. The two active runs overlapped each
other and other fixtures. Both refused more work at 4,096, 6,144
and 8,192. Each recorded 27 controlled model calls, 8,129 stops
before entry, 8,161 expirations and 31 retained tasks. Direction
eight survived in the steered run. The same-value edit at 8,192
rewrote zero task rows in both runs. The counters included 34 reads
since the preceding commit and a 1,077-byte decision.

| At 8,192 | Document bytes | Charged receipt bytes | Restart to ready | Output reservations |
| --- | ---: | ---: | ---: | ---: |
| Ordinary | 2,449 | 20,833,421 | 407 ms | 0 |
| Steered | 4,297 | 20,826,537 | 320 ms | 0 |

Across 9,340 and 9,338 commits respectively, the largest documents
were 2,537 and 4,440 bytes. Indexes peaked at 8,360 and 8,822 bytes
and decisions at 1,360 and 1,407 bytes. Neither run exceeded 32
changed rows or 328 task reads between commits. These checks cover
bounded edits, while the receipts continue to grow. Separate tests
exhausted history bytes before the live limit and filled all live
slots with entered work and reservations.

The [process exercise](../../tools/evidence/src/bin/connected-tasks/growth/active/fairness.rs)
held both real reports at entry. It stopped one and verified only
the other remained held before releasing it. The waiting report
completed. A late stop preserved its result and charge. Both stops
had zero pending releases, replayed exactly and refused changed
requests. The reserved stop remained available under receipt
pressure. The private analysis first looked for the ordinary
filename in both directories. `costs_both.log` matches `plain/active.json`
and `steer/steered.json` against their respective checkpoints and
commit traces.

### Discovery during a stop and a new start

The [same 72 trials](../../tools/evidence/README.md#measure-competing-workflow-requests)
ran under the ten-second HTTP and fifteen-second trial deadlines.
There were no timeouts, overloads or resyncs. Matching each request ID
to its own daemon's delivery log placed the direct read, stop and new
task inside the first search turn in all 12 heavy trials with controls.
With both controls and an active observer, the sample maxima were
as follows in milliseconds. Observation times include polling.

| Store | Direct read | Stop queue wait | Stop reply | Stopped observed | New start observed | Whole search |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Fresh | 361 | 368 | 404 | 988 | 1,009 | 5,200 |
| Populated | 301 | 382 | 409 | 1,120 | 1,143 | 5,718 |

Each heavy search read 100,000,000 bytes across 26 requests with a
maximum of 4,000,000 bytes in a turn. Across all heavy trials the
longest turn took 405 ms and the longest search took 5.72 s.
Separate browser unit cases stopped after eight empty continuations,
cancelled a read, retried its cursor and ignored a late result.
Daemon tests rechecked result access on resume and released queue
occupancy for a dropped reply. Client cancellation cannot establish
that a daemon operation already in progress stopped.

### What the earlier failures established

The logs in `target/sprint4/reopen/` retain the failures alongside the
reruns. In `qualification1` the external scenario compared snapshots
while executor cleanup could still change them. A separate sample
exposed the same race for the queued reader. The fixture now checks
the expected state and release before restarting. In `qualification2`
busy preparation overtook a pause. The peer fixture rechecks the
frozen measurement before retrying. An advisory database fetch also
failed to resolve the host. A later full audit succeeded.

In `qualification4` the automatic peer observation expired at 12 s
with shutdown confirmed. The peer observation shares one deadline
across the response wait and the workflow read. Earlier paired trials
in `quiet-peer2`, `cadence` and `confirm-cadence` recorded waits of
9.53 and 10.27 s at the accelerated maintenance interval and 6.62
and 6.21 s at the ordinary interval. The test uses the ordinary
interval on all three hosts. In the placement exercise `storage-places`,
three hundred redb commits took 1.76 and 2.03 s on the build filesystem
and about 24 ms each time on system temporary storage. Reversing the
order of the workflow runs gave waits of 2.25 and 2.21 s on temporary
storage and 8.64 and 8.51 s under the build directory. The automatic
restart test uses a disposable system directory. The physical checks
still use the build filesystem. These samples do not establish a
general latency bound or explain every earlier timeout.

The next candidate, `98744ef8`, passed the workspace and physical
checks. One adoption run looked for the additional split-charge
fixtures under the wrong root. The corrected run used both archives.
A delayed page response and the first cursorless hint still needed
client changes. After the first repeat of the strict and web checks
at `7e9654c2`, the hidden draft title regression required another
freeze. We kept both sets of results and repeated qualification.

### Verification schedule

The private `reopen/clock` records UTC start and finish times. The
first corrections ran from 17:51:51 to the 19:20:42 inventory.
Verification resumed at 20:05:53 after checking the eight inherited
files against their saved hashes. Browser work and independent
runtime and timing review began at 20:06:20. A separate integrated
review ran from 20:14:08 to 20:17:58 and checked the draft repair
through `db569b14`. The runtime reviewer considered reauthorization
before the producer failed. The timing reviewer traced the earlier
mismatch and then took over the fixture shutdown changes. A final
read-only check matched the approval sequence, manual names, timings,
growth and cleanup to the logs. The coordinator ran the shared
Cargo jobs. The store lint job waited
for the build directory during its 14 s run. The workspace run
reported a package cache wait. Neither log measures the wait alone.

The candidate was frozen at 20:17:25. The 26 s client check ran
inside the 35 s strict check. The workspace run and list took
6 min 12 s, overlapping the 2 min 30 s release build, the receipt
rehearsal and the reader builds. We kept the preview port exclusive.
The canvas suite and fixture took 7 min 49 s. Ordinary and steered
growth overlapped for 9 min 9 s. Both finished by the end of the
comparison run. The longest sequence ran through the browser returns,
then the three physical investigations and finally the quiet discovery
comparison. That last run took 3 min 44 s and ended at 20:41:02,
23 min 37 s after the freeze. Client, source, helper and stopped-store
hashes still matched after the run.
These are elapsed intervals on one host. No comparable serial
run establishes a speedup.

These are local scripted observations with disposable identities.
Human acceptance, a physical second device, deployed HTTPS, real
provider or agent behavior, hosted CI and other platforms remain
outside this evidence.

## Review continuity on Linux

On December 27, 2026, the clean candidate `e480e921` ran on one x86-64
Arch Linux host with kernel 7.3.11, Rust 1.95.0, Node 26.15.1, Chromium,
systemd 263 and rootless Podman 6.2.1. The last executable change was
`bef7d1e0`. Under private `target/sprint4/resumed/`, `freeze`, `inputs.sha`,
`final1.sha` and `debug1.sha` identify the checkout, tools, helpers and peer
executables. Release tests were compiled before copying the tools. The
profile daemon used directly by the peer tests also matched the copy.

The [strict gate](workflow.md#strict-static-gate) used `--secret-base 3b2f0612`.
All 33 checks passed. The tool probes passed 13 checks and rejected the
three deliberate faults. The separate dependency audit found no unused
dependencies or forbidden product helper features. Both [Rust API inventories](../reference/public-api-policy.md#review-method)
for 21 libraries matched the reviewed changes in `target/public-api/s4-b`.
Against `s4-base`, eight files changed. Model and provider lost the
unmapped artifact and file choices. Runtime removed public legacy inspection
and the optional index projection. Persistence now owns the shared review
bounds, actions and pin extraction. Storage derives releases from changed
protections and conversion carries the operation evidence.
While building Rust documentation, `ts-rs` still warned that it ignores
`deny_unknown_fields`. These comparisons cover Rust exports.

The [inline and artifact tests](../../adapters/model-provider/tests/mock_endpoints/direct.rs)
refused unsupported parts before HTTP entry. When a peer had already
accepted a transfer, [validation on arrival](../../adapters/peer-http/tests/peer_service/artifact_transfer/model.rs)
kept the receipt and prevented invocation. Supported text, native file
tools and named follow-ups remained available.

### What can resume

* **F1** · In the [manual cases](../../tools/evidence/src/bin/connected-tasks/assessment/manual.rs)
  the owner withdrew automation, measured refresh and redirected without
  carrying the measurement. One redirect followed settlement. The other
  happened while the endpoint held the response. After restart each
  reviewer proposed the same work with another name. Each case made
  three calls for the challenge, owner measurement and review. The refusal
  spent one round and assigned no alias. The [operation tests](../../crates/control/tests/model_admission/assessment/operations.rs)
  also covered enrollment on either side of entry. Carrying an uncertain
  preparation had failed at commit. Both carrying and holding it now
  survive restart with the original receipt.
* **F2** · After an exchange and restart, the old grant still showed one
  of two rounds as historical spending. Preview allowed one for the replacement,
  refused one for the original under its new name, then allowed two.
  Confirming the higher ceiling started round two on the original.
  A grant recorded under a name cannot establish who owns a balance.
  Four additional physical 48 stores held two separate charges for one
  criterion. We disabled neither grant, each in turn or both. The earlier reader
  allowed all eight unsafe previews. The final reader preserved the
  charges and refused all eight.
  Separate Control tests freed a slot after overflow and amended again.
  Restart kept the unknown balance blocked while a known balance could
  fund its next round.
* **F3** · The [grant tests](../../crates/control/tests/model_admission/assessment/grants.rs)
  held a running verifier before invocation. The reviewer saw entry change
  from false to true while the state stayed running. A response based on
  the earlier observation could no longer add work, including one already
  returned but awaiting processing. Independent stopped copies exercised
  the same boundary. This checks durable intent and the controlled adapter.
* **F4** · After either a failed producer or a successful producer missing
  its optional publication, the queued reader could switch to a distinct
  report. The restarted adapter read and decoded the selected bytes.
  The original settlement and admission were unchanged. A genuine repeat
  remained blocked. The omitted-output case also converted and ran on a
  physical 48 copy that the intermediate reader had refused.

The [earlier conversion matrix](#review-history-and-permission-costs) and
the five additional copies passed with the final daemon. `adopt` repeated
the inherited permission comparison and reproduced the linked table,
including zero task reads on replacement for all three permission sets.
`withdraw47` converted the 4,095 and 4,096 command stores and the store
that reached its byte limit at 1,056 commands. Each pending withdrawal
succeeded. Reopening kept the original and withdrawal receipts and
refused changed requests. Source hashes matched. The workspace covered
damaged and interrupted activation, conflicting writers and old-root
refusal. All stores were disposable.

### Returning to a decision

* **F5** · The [daemon and CLI cases](../../apps/daemon/tests/control_plane/direction.rs)
  compared the owner, a delegate, an inspector and a revoked grant.
  A completed answer could contradict the named verifier output in
  either direction. The CLI test downloaded that publication and compared
  the bytes. Preview and commit used the named verdict and actual inputs.
  In Chromium a separate approver read the same clock report with neither
  owner-only approval available. The owner could start both drafts.
  Queued work and mismatched evidence still blocked approval.
* **F6** · The early browser probe recorded no selection with 51 or
  152 tasks. The 52-task control passed. In the resumed checkout, a link
  from a reader on the page allowed the point read. Escape returned to the wrong
  control. In the [final case](../../apps/web/tests/browser/z-canvas-seeds.spec.ts)
  a wrong search result led back to the same query. The unsent draft
  survived navigation. The browser lost a successful response and the
  CLI verified the original request, then revised a queued reader on
  page one to depend on the accepted task. The browser recovered the
  receipt and fetched task 51 despite the visible link. Escape focused
  **View selected task** and Enter reopened the same answer.

On the final populated fixture each receipt matched the selected ID
and one submission. From submission to readable result the browser
observed 3.23 s for task 51, 2.90 s for the on-page control at 52 and
3.00 s for the off-page answer at 152 from a later cursor. Two **Find next match**
actions covered ten pages in 4.91 s. The first rehearsal assumed
two titles would share a search page. Finding each through the same
query passed on that store and in the full fresh run. Other regressions
preserve a later selection through a delayed session check and prevent a
partial correction when a selected recipient leaves the detail cache.

Offline npm installation, checks, lint, 244 unit tests and the production
build passed. Chromium passed 51 connected and canvas cases, four
assessment cases and the comparison return. In `visits1` the two clients
recovered each other's lost replies. The browser took 3.84 s from discovery
to the answer and 7.26 s for its follow-up. All five matched pairs passed.
The owner approved separately, finished at generation 64 and reopened
at 65 with fresh approval required. The connected CLI check also kept eight
tasks from one client task and three accepted model batches. The process
and model scenarios in `external1/report.json` succeeded in explicitly
nonqualifying fixture mode.

### Local gate and physical recovery

The full workspace run and the separate list used all features. Matching
by suite and name in `outcomes` accounted for 1,565 cases. The 1,555
automatic passes included 16 doctests. A child process repeated one
case. The [release storage suites](workflow.md#storage-boundary-stress)
passed 349 cases. The first workspace run alongside the browser and
growth fixtures timed out in peer recovery. The isolated test and
a complete workspace repeat passed with the same code and deadlines.

The [interrupted investigation](../../tools/evidence/README.md#check-an-interrupted-measurement)
used the approved local Slotbook image. A second client redirected
while a proposal was outstanding. Conflict and refusal both admitted
zero tasks. A stale resume failed, exact resume replayed and the repair
needed explicit adoption. After three inconclusive lookups, the fourth
resolved the original entry. The test checked executor release separately
and counted one physical measurement. Two readers checked different
published digests. Both runs retained the dissent and failed trace.

With unmatched intervals `unpaired2` remained blocked. With the first
preselected browser pair from `visits1`, `paired2` recorded owner
approval at generation 252, finish at 253 and reopen at 254. Approval
at 255 allowed finish at 256. Both successful runs recorded removal.
The first attempt in each condition hit the 12-second deadline
after resume with both readers complete and the review still pending.
The slower readers ran for 5.98 and 4.59 seconds respectively.
The repeats recorded 1.38 and 1.30 seconds under the same limits.
The interrupted stores have no removal receipt.
These observations do not establish reliable timing.

The ten manual cases matched the workspace list by name. They covered
both physical investigations, peer turnover and restart, a browser
recovering the same peer result after restart, and all six
[Linux worker cases](#podman-project-attachment). The verifier needed the
same preloaded image set explicitly before the test could start.
Host inspection found no remaining test container, loaded unit, Quadlet
file or project mount. `managed-inventory` records 18 unmounted volumes
with owner labels under the preserve policy. Six date from the two
timed-out attempts. The other sets cover both successful investigations,
the daemon project worker and the reapplication case.

### Discovery with competing controls

The [same matrix](#contending-with-discovery) ran alone in `pressure1`
with ten-second request and fifteen-second trial limits. All 72 trials
completed without timeout, overload or resync. Matching each control
and direct read in the trial files to the same daemon's delivery log
put all three arrivals inside the first search turn in all 12 heavy
trials with controls. These are sample maxima in milliseconds with an
active observer and both controls. Polling is part of observing a stop
or a new start.

| Store | Direct read | Stop queue wait | Stop reply | Stopped observed | New start observed | Whole search |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Fresh | 384 | 535 | 589 | 1,159 | 1,130 | 5,605 |
| Populated | 430 | 402 | 433 | 1,152 | 1,175 | 5,826 |

Reading 100,000,000 bytes still took 26 requests, at most 4,000,000
bytes per turn. Across all heavy trials the longest turn took 3.16 s
and the longest search took 9.44 s. Separate [client tests](../../apps/web/src/App.test.ts)
stopped after eight empty continuations, cancelled an outstanding read,
retried its cursor and ignored a late match. A lost grant or expired
cursor stopped the search. The daemon tests checked access again on
resume and released queue occupancy after an abandoned reply. Cancelling
a client read does not prove that work already inside the daemon stopped.

### Admission and restart costs

The [growth exercises](../../tools/evidence/README.md) used the same
release binaries. The withdrawal control in `withdraw1` ended with one
live task and one reservation after 8,192 admissions. Its workflow
document occupied 2,474 bytes and restart took 363 ms. A lifetime count
does not measure simultaneous capacity. In the [runtime test](../../crates/runtime/tests/durable_runtime/direction_continuation.rs)
the history allowance ran out before the live slots did. A stop made
room. The [store test](../../adapters/redb-store/src/task/workspace/tests.rs)
filled the live count with two entered producers and the remaining
slots reserved, then refused one more.

The first concurrent attempts reached 8,192 but the five-second report
finished before cancellation could be demonstrated. The ordinary run
in `plain2` and the steered run in `steer2` then ran separately. Each
refused at 4,096 and 6,144 before renewal, and again at 8,192. Each
recorded 27 controlled model calls, 8,129 stops before entry and 8,161
expirations. The second kept direction eight. Both stopped an entered
process with no pending releases, preserved the pinned input and passed
the reserved stop, replay and changed-request checks under receipt
pressure.

The table reports logical document and charged receipt bytes. Restart
times in milliseconds include the readiness poll. At every listed
checkpoint both workflows had zero output reservations.

| Admissions | Retained | Ordinary document | Steered document | Ordinary receipts | Steered receipts | Ordinary restart | Steered restart |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 1 | 2,026 | 2,824 | 15,654 | 18,844 | 220 | 218 |
| 257 | 15 | 2,429 | 4,277 | 691,427 | 694,112 | 229 | 233 |
| 481 | 20 | 2,430 | 4,278 | 1,271,913 | 1,275,474 | 239 | 220 |
| 4,096 | 25 | 2,448 | 4,296 | 10,432,724 | 10,418,205 | 265 | 283 |
| 4,097 | 26 | 2,457 | 4,305 | 10,440,437 | 10,425,915 | 295 | 293 |
| 8,192 | 31 | 2,449 | 4,297 | 20,808,906 | 20,804,651 | 282 | 281 |

Across 9,280 and 9,281 commits, the largest documents were 2,537 and
4,440 bytes. Work indexes peaked at 8,360 and 8,822 bytes, decisions
at 1,360 and 1,407 bytes. Neither run exceeded 32 changed rows or 328
task reads between commits. Matching the same-value edit at 8,192 to
each `workflow-cost.json` showed zero task rewrites, 34 reads including
intervening reads and a 1,077-byte decision. This rules out reading all
8,192 task records on those edits. The [inherited cases](#review-history-and-permission-costs)
held live width fixed and changed permission history instead. Receipts
continue to grow in both active runs.

These are scripted observations on one machine with disposable identities
and controlled endpoints. No volunteer, physical second device, deployed
HTTPS service, paid provider or hosted CI run was part of this verification.

## Assessment review at 3b2f0612

On December 27, 2026, a Linux review used the executable sources of
`0a8ac1d8` at `3b2f0612`. Four disposable Rust tests extended the
[Control fixtures](../../crates/control/tests/model_admission/assessment.rs).
They exercised Control, runtime and temporary redb stores with controlled
replies. The local manifest and output were under `target/review-s3-YfX7ze/`
in `probes/` and `repro2.log`. The filtered `model_admission` run included
three passing controls. Two probes asserted the observed defect and two
failed their expected-behavior assertions.

* With review disabled, a manual measurement settled just before the
  [redirect](../../crates/control/tests/model_admission/assessment/scope.rs).
  After restart and reauthorization the reviewer repeated the measurement.
  Two distinct tasks with identical definitions entered execution. Redirecting
  during execution of the first measurement prevented the repeat.
* After one review round on one of two protected checks, the owner exchanged
  their names. The original requirement started at zero rounds under its new
  name. Both reviews launched, including one with a one-round ceiling.
* While a frozen verifier awaited dispatch, the generated reviewer instructions
  reported entry. The durable entry flag was false.
* A measurement failed without its required named output. When the reviewer
  revised the unstarted reader to use a different available named publication,
  runtime refused the change pending settlement. Revising the reader to use
  the failed settlement itself succeeded.

These are local decisions and controlled entries. They establish neither a
paid external effect nor a browser result. The [earlier integrated checks](#workflow-repair-on-linux)
exercised different event orders.

### Review history and permission costs

The [Control cases](../../crates/control/tests/model_admission/assessment.rs)
failed on all four expectations above against the original executable
sources. Redirect before settlement passed there. After the repair the
two orders both refused the repeated measurement. Independent review
also changed the order of enrollment and entry, and removed a requirement
immediately after exchanging names. The surviving requirement had never
spent a round. A further rename and change of the original criterion kept
its charge, with or without a grant between edits.

Under `target/sprint4/`, disposable Rust probes used the writers at
`008bc523` and `3b2f0612` to stop six workflows per format. The cases
covered a manual attempt, a blocked reader, a pending reply, a refusal,
an accepted proposal and a disabled grant. Each used a fresh copy for
preparation and activation. Control checked the original receipt, rejected
a changed request, processed the next decision and reopened the same
workflow. Physical 47's opaque operations kept automation waiting.
Physical 48's failed producer stayed unchanged while its revised reader
ran on a distinct publication. Three further physical 48 sources covered
entry and swaps. In one, removing both checks after the swap let an
intermediate reader grant a spent round again. The old retirement digest
identified the last occupant of the name. The repaired reader preserves
it separately and refuses the unprovable grant.

The same physical 47 writer accumulated 32 and 4,096 permitted IDs.
Each stopped copy and a fresh direction had 31 queued tasks plus the
workflow's active row. A Control probe recorded the [growth counters](../../tools/evidence/README.md)
at each commit, including redb traffic since the preceding commit.
On the earlier reader a supplied-value replacement in the large store
copied a 96,037-byte workflow and wrote 246,080 bytes. The table shows
the new reader. The decision column counts appended bytes. Reads and
writes are traffic in bytes, excluding cache hits. Task reads and changed
rows count task records. A zero-byte decision at expiry adds no decision.

| Source and change | Document | Decision | Task reads | Changed rows | Read | Written |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Fresh, replace | 2,763 | 827 | 0 | 0 | 0 | 90,432 |
| 32, replace | 2,801 | 828 | 0 | 0 | 0 | 90,432 |
| 4,096, replace | 3,003 | 1,026 | 0 | 0 | 8,192 | 131,392 |
| 4,096, revise | 3,002 | 1,024 | 1 | 1 | 24,576 | 172,352 |
| 4,096, expire | 3,002 | 0 | 0 | 1 | 0 | 168,256 |
| 4,096, redirect | 3,129 | 1,370 | 90 | 0 | 57,344 | 135,488 |

Redirect read 90 tasks in all three cases. After restart each kept 30
queued tasks, collection had removed the stopped task's detail and only
the carried revision had permission. These measurements justify moving
the list to exact task versions during adoption. They measure neither
equal physical I/O nor a full live queue. See `logs/basis-growth2`,
`logs/growthaf` and `logs/adoptag` under the private evidence root.

## Architecture review checks

On December 26, 2026, the review used `008bc523` on x86-64 Linux with Rust 1.95.0.
Only documentation changed since the [integrated run](#integrated-linux-verification).
The [public API comparisons](../reference/public-api-policy.md#review-method) used
`cargo-public-api` 0.52.0 and nightly rustdoc for all 21 workspace libraries.
`ts-rs` warned that it ignored `deny_unknown_fields` during protocol documentation.
This comparison covers Rust exports only. In
`target/public-api/review-008bc523/`, all 30 inventories with a counterpart under
`target/public-api/final/` matched byte for byte. Feature selection changed the surfaces of
capability-host, model-provider, redb-store and runtime. The production tree from
`cargo tree --locked -p milkdrift-daemon -p milkdrift-cli -e normal,build,features`
showed no `test-support`, `test-admin` or `operational-evidence`. Consumer tracing was selective.

The focused runs used `cargo test --locked --offline` with `--all-features`. They passed
188 runtime `durable_runtime`, 135 redb-store `task_workflows`, 39 Control `model_admission`,
10 Control `steering` and eight model tests including the doctest. The log is
`target/architecture-review-008bc523/focused.log`.

Five disposable Rust tests in that directory used the same libraries and adapted fixture
helpers from those suites. The review ran `cargo test --offline --locked --test steering
--test assessment --test storage --no-fail-fast -- --test-threads=1 --nocapture` against
the scratch manifest. `recheck.log` records assertions of **observed** behavior, including
the refusals below. These were local debug runs with temporary redb stores, controlled
authority and replies, without public HTTP, real effects or a repeat of the full gate.

* Control accepted identical batches of up to 32 additions followed by stops before entry.
  Named collection expired the first task after a 31-day clock advance. At 4,096 admissions both runs
  had zero active rows. The unenrolled workflow document encoded to 2,448 JSON bytes and the
  enrolled one to 96,037 with 4,096 permitted IDs. These sizes measure the documents alone.
  Both accepted a separate actor's renewal to 8,192. Only the unenrolled run accepted task
  4,097. The other requested a new direction.
* Automatic expiry skipped a carried, stopped task at 31 days. A redirect released the carry.
  No expiry was due then or after reopening and runtime recovery. Collecting that task by ID
  succeeded at the redirect generation.
* A controlled reviewer proposed two readers of completed measurements with different
  `model_response` digests. Two `settled_outcome` bindings drew the same duplicate refusal as
  using one outcome twice. Selecting both publications by name admitted two readers.
* A store fixture queued one manual method use and filled command history with template
  saves. After reopening at 4,095 commands withdrawal succeeded. At 4,096 it exhausted
  receipt slots and left one use. Both stores replayed the first save. This isolated the
  count ceiling. The separate history byte ceiling was not exercised.

### Rechecking the review cases

The focused Linux run through `9d6738e1` used the same five starting
failures, then the maintained runtime, control, store and client cases.
The [growth harness](../../tools/evidence/README.md) ran in release mode
with `--active`, once with `--steered` and once without it. Each used a
fresh memory-backed directory and private copies of the daemon, CLI and
harness. These runs check accounting and recovery. Their filesystem times
do not estimate disk performance.

Both runs accepted task 4,097, renewed a second time and reached 8,192
admissions. Both expired 8,161 tasks and kept 31. Across the entire runs,
including batches of 32 and pressure after restart, maximum workflow
document sizes were 2,537 bytes for ordinary work and 3,325 for steered
work. The largest index sizes were 8,360 and 8,822 bytes. No commit
changed more than 32 task rows. See `target/sprint3/plain3/` and
`target/sprint3/steered3/`. The automatic collection regression separately
releases a previously parked settlement. The assessment cases distinguish
different publications with the same outcome state and refuse a renamed
repeat, including after restart.

Three private stores made with the original format 47 writer reached
4,095 receipts, 4,096 receipts or the byte ceiling at 1,056 receipts.
The stopped-copy probe converted and activated a new copy of each,
withdrew the pending use, restarted and checked both the original save
and withdrawal against exact and changed requests. Repeating the probe
after removal of the old readers gave the same results. Source bytes
matched in both runs. The logs are `target/sprint3/logs/a-cut3.log` and
`b-cut.log`. These local files supplement the maintained
[method conversion tests](../../adapters/redb-store/src/task/addressed/with_inputs/tests/resume/methods.rs).
Separate [managed](../../adapters/redb-store/tests/contracts/managed/adoption.rs)
and [format](../../adapters/redb-store/tests/daemon_schema_adoption.rs)
cases check an entered writer through activation and reject mismatched
markers without touching the source. These are storage fixtures. A live
container and a peer each require their own physical evidence.

## Workflow delivery under load

The Linux comparison used release builds on the same host and filesystem,
the [controlled workloads](../../tools/evidence/README.md#measure-competing-workflow-requests)
and fresh private stores. `dd79574d` includes the diagnostic probes. It
keeps the previous search and client behavior. `2693387a` changed search
and `b4b690d1` changed the CLI. The web measurements below use their
combined build with the return changes before the later pagination fix. No compiler, managed case
or second browser suite ran during measurement. Raw trials are under
`target/sprint3/`.

Keep the early failures separate. The first pressure setup hit the
example actor's 64 MiB allowance. Only the pressure fixture uses 128 MiB.
A one-millisecond start offset sometimes queued the stop before search
began serving. Both measured builds use 50 ms and check actual overlap
on the daemon clock. The first browser comparison lost its correlation
header at the allowed origin. The [origin regression](../../apps/daemon/src/http/browser.rs)
checks exposure only on instrumented responses. See `logs/c-pressure1.log`,
`logs/c-pressure2.log` and `logs/c-visits1.log`.

### Contending with discovery

Each store has 36 trials. Three trials in each cell use the same search,
second observer activity and control load. Each heavy search must read
50 nonmatching results totalling 100,000,000 bytes before reaching the
selected title. Each competing stop targets a running, entered process.
Start and stop observations include polling, the read and its own queue
wait. The time a request spends in the owner queue is measured separately.

In `pressure3` and `pressure5`, all 12 competing stops in each run
arrived during actual search service. All 12 additions also reached the
queue during discovery. No case timed out, overloaded or resynchronized.
The table reports median and maximum milliseconds in the heavy cells
with both controls and an actively refreshing observer.

| Store and build | Direct read | Stop queue wait | Stop reply | Stopped observed | New start observed | Whole search |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Fresh before | 5,995 / 6,257 | 6,129 / 6,256 | 6,154 / 6,285 | 6,471 / 6,667 | 6,574 / 6,714 | 6,406 / 6,539 |
| Fresh after | 219 / 228 | 217 / 302 | 247 / 367 | 949 / 989 | 969 / 1,048 | 5,119 / 5,135 |
| Populated before | 5,803 / 6,310 | 5,953 / 6,309 | 5,979 / 6,336 | 6,491 / 6,916 | 6,516 / 6,941 | 6,262 / 6,610 |
| Populated after | 197 / 247 | 373 / 416 | 408 / 448 | 1,123 / 1,168 | 1,151 / 1,192 | 5,562 / 5,643 |

With the second observer idle the worst stop wait on either store
fell from 6,116 to 239 ms. With active refresh and no search the worst
stop wait was 300 ms before and 198 ms after. With a title match those
figures were 237 and 222 ms. The queue delay came from reading and
checking retained results in a single turn.

[Discovery](../../apps/daemon/src/host/tasks/reads/search.rs) now yields
after a complete result. Each heavy search took 26 requests instead of
two. The largest turn read 4,000,000 text bytes instead of 100,000,000.
Elapsed time can still vary. With active refresh and no competing edits
one repaired turn still took 2.19 seconds and one full search took
9.46 seconds. The extra pages matter for manual search. Continue from
the cursor even on a page without matches.

### Returning from another client

The [return exercise](../../tools/evidence/README.md#return-from-another-client)
used two Chromium sessions and five accepted edits per store. Each browser
brackets submission on its own clock. Each daemon records wait, service and
response on its own clock. The final browser observation requires the same
notice through two frame callbacks. It cannot establish physical display
time. These are separate stores from the pressure trials.

For each column below the two numbers are the median and maximum in
milliseconds, rounded across ten browser observations. Each direct read
was made once per edit. Setup is outside these intervals. The largest
clock alignment uncertainty was 60 ms before and 76 ms after. No pair
needed a retry, resynchronization or overload response.

| Store and build | Direct read | Wait for hint | Session and workflow refresh | Selection to frame | Acceptance to visible |
| --- | ---: | ---: | ---: | ---: | ---: |
| Fresh before | 23 / 56 | 1,343 / 1,829 | 173 / 207 | 24 / 30 | 1,517 / 1,978 |
| Fresh after | 35 / 65 | 1,331 / 1,747 | 143 / 161 | 24 / 31 | 1,502 / 1,928 |
| Populated before | 24 / 31 | 1,231 / 1,734 | 146 / 190 | 27 / 32 | 1,416 / 1,911 |
| Populated after | 25 / 38 | 1,268 / 1,738 | 148 / 163 | 25 / 33 | 1,441 / 1,918 |

In `visitsc3` and `visitsc5`, the longest selected browser read waited
less than 28 ms in the daemon queue. Service took at most 34 ms and
response construction less than a millisecond. Selection took at most
1.4 ms after decoding. The two-second [stream hint](../../apps/daemon/src/http/tasks.rs)
explains most of the quiet wait. Keep the existing coalesced refresh.
These observations do not establish the cause of the earlier 40.7 seconds
including setup. The pressure trials isolate a separate control delay.

Using the issue and the two designated files from `visitsc3/pair-0/`
took one agent read and about four seconds to identify matching edits,
compare the intervals and leave the cause open. Each edit reached generation
seven. The two clients saw it after about 1.85 and 1.98 seconds on B and
1.33 and 1.91 seconds on C. The files do not say who can approve, what
is held or how much the workflow can still spend. Those answers required
the workflow review. The pause was at 28, the current direction at 30 and
the criterion changed at 32. The terminal showed eight admissions used out
of 256 and no active starts. Its approval prompt preceded the verdict.

On `directc3`, an agent lost the CLI create reply through the relay.
A search during settlement returned a generic conflict. Repeating the
mistyped search, correcting it, checking the receipt, reading the answer
and asking once took about nine seconds. Choosing the follow-up after
an ambiguous result required a separate workflow read and a second task
selection, about nine more seconds. Agent times include command and tool
overhead. The automated browser times below include script waits. Neither
is a usability measurement from a volunteer.

On `directc5` the same initial read conflict explained how to restart
the search. The corrected search, receipt, answer, one follow-up and
selection of its result took about 12 seconds in all. The ambiguous
command displayed both results so the agent skipped the separate lookup.
On the interrupted investigation, the terminal showed the queued
verifier, lack of approval, 248 remaining admissions, 32 model batches, remaining execution
time and zero uncertain outcomes. Both browser runs chose the wrong match
deliberately, returned to the list a second time with an unsent question
and submitted exactly once. The second needed 15 Enter actions instead of
16. The last action came after 4.64 seconds versus 4.59 before. The client
kept the query, returned focus to the chosen card and selected the accepted
follow-up. All three evidence inspections returned focus to their source,
up from zero. The card still shows a summary. Search explains that a
retained answer can match without exposing its contents in the list.

An agent also operated the production client in a fresh in-app browser
against `agentbrowser5`. After a CLI submission lost its reply, a search
for “slow committee” failed. “Slow commit” found the workflow by its answer.
From connection, it took 25 seconds to read the original, 50 to read the
one follow-up and 61 to confirm the generation-one receipt. The first
uncertainty was which model the browser would use. The selector identified
the sole model. Returning to the list kept focus as the card refreshed
from one task to two. The agent disconnected and forgot the temporary
address. This used one machine and no human participant.

The first complete browser run on the repaired server failed nine
of 49 cases. Eight stopped at a helper's eighth page. One expected
two cards on the same page. The [browser checks](../../apps/web/tests/browser/discovery.ts)
now follow the client's actual search and cursor, compare each rendered
page with its response and reject repeated cursors. The separate
[canvas case](../../apps/web/tests/browser/connected-task.spec.ts) checks
both titles exactly once across all pages. No deadlines changed.

The longer search exposed a keyboard problem. Replacing the page controls
moved focus to the body. The [component regression](../../apps/web/src/App.test.ts)
failed before repair and passed afterward. The browser now returns focus
to the continuation on an empty page or to the first match, unless the
user has already moved elsewhere. Searching through retained text can
still take many explicit page turns. On `c71455d0` all 228 web unit tests,
49 connected and canvas cases, two assessment returns and the paired
return passed. See `logs/c-web6.log`
and `logs/c-revisit6.log`. The failed set is in `logs/c-webboth.log`.

## Workflow repair on Linux

On December 27, 2026, `0a8ac1d8` ran on x86-64 Arch Linux with kernel
7.3.11, rootless Podman 6.2.1 and Rust 1.95.0. All daemons, actors,
projects, peers and endpoints were local disposable fixtures. Logs below
are under `target/sprint3/logs/` and raw reports under `target/sprint3/`
unless otherwise stated.

The [local gate](workflow.md#full-local-gate) started on a clean tree.
The [scanner probes](workflow.md#strict-static-gate) detected the invalid workflow expression, unsafe
workflow and synthetic secret. All 33 strict checks passed in 117 seconds,
including 30 repository contracts. The secret scan used
`--secret-base 008bc523`. See `final1-probes/checks.json` and
`final1-strict/checks.json`.

The workspace run and discovery agreed on 1,523 distinct cases across
104 test groups. `final1-test.log` records 1,513 automatic passes in 330
seconds and ten manual cases. `final1-list.log` accounts for each by
name and target. The environment test runs itself in a child, explaining
one extra pass in the raw totals. The dependency checks also ran separately.
The production tree contained
none of the helper-only features.

The 42 inventories in `target/public-api/s3-final1/` cover all 21 libraries
with default and all features. Relative to `review-008bc523`, seven
libraries changed. Capability, model and model-provider removed the
retired request forms. Control, runtime, persistence and redb-store changed
receipt checks, direction membership, method capacity and release tracking.
Both feature selections matched the reviewed `s3-b` inventories. The
existing ts-rs warning about `deny_unknown_fields` still appears. The
inventories measure Rust exports.

### One investigation through interruption

Use the [interrupted measurement](../../tools/evidence/README.md#check-an-interrupted-measurement)
to distinguish three independent facts. A late peer result resolves that
invocation. The comparison checks whether both clients observed the
same accepted edit in each store. The owner decides whether to approve
those observations and finish. Removing the project worker establishes
none of those facts.

The rehearsal used `visitsd1`. Rebuilding with the test dependencies and
then with a changed checkout replaced the daemon binary. The byte check
stopped the first launch. The two rehearsal cases used the saved daemon
and byte-checked tools. Both passed. The final run compiled the test first
and compared the release executables with the private copies before use.
The regular unpaired case returns a report in place of a verdict.
The physical unpaired case runs the real verifier against two unrelated
intervals. Both refuse approval.

The [browser comparison](#returning-from-another-client) in `visitsfinal1`
measured five edits on fresh store B and five on populated store C.
Both sessions identified the same
receipt within each condition. All five pairs passed. Mixing trials zero
and one failed. Median and maximum acceptance to visible notice were
1,518 and 1,891 ms on B and 1,440 and 1,894 ms on C. The largest clock
bracket uncertainty was 62.2 ms. The return took 15 Enter actions. One
submission selected the accepted task and each evidence view returned
focus to its source.

In `final1-paired`, a loopback relay saw each successful response but
closed the submitting socket before forwarding any bytes. The other
connection recovered the original question and method activation. Each
key replayed the same receipt and refused a changed request. The named
answer fed one follow-up. Enrolling before queueing held the same
direction through activation. The local edit preserved generation two
of the calibration and generation one of the comparison. The actual
project worker read the private brief from `/project` with read access.

The daemon rejected a stale proposal and refused a renamed repeat.
The owner could keep the independent calibration but could not carry the writer.
The final assessment history has seven rounds. Its two identically
worded readers used different settled publications. Correction redirected
a future reader, leaving the failed measurement and the dissent intact.
The peer entered once. The cancellation response did not settle the
uncertain task. A separate reviewer supplied the late proof. The
remaining executor release was checked independently.

The workflow on A used the predetermined pair from trial zero. The test
retrieved each publication, checked the frozen inputs to the pinned
verifier and reviewed the evidence in the approval preview. After
shutdown a second byte comparison of the stored artifacts matched
`first.json`, `second.json` and `verdict.txt`. A successful comparison
did not grant approval to the reconciler. The owner ended assessment
and withdrew two tasks that had never entered. Approval at generation
252 and finish at 253 left 22 completed tasks, two failures and two
withdrawals. Reopening at 254 invalidated the approval. Exact replay
recovered the old receipt without reapproving. A different request with
the old preview failed. The new approval and finish at 255 and 256
left no active starts, pending releases, open proposals, uncertain
effects or reserved outputs. See `paired-evidence.json`, `completion.json`,
`reopened.json` and `redirect.json` in the private investigation.

With unrelated intervals in `final1-unpaired`, the peer again
resolved and the installation was removed. The workflow stayed blocked
at generation 246 with no approval, two queued tasks and their two
reserved outputs. Neither case had a pending executor release. See the
separate `removal.json` reports. The owner decisions used scripted
clients and disposable data. They establish no conclusion about the original
delay or a real person's approval.

### Responsiveness and recovery

The [same pressure matrix](#contending-with-discovery) on the final
build completed all 72 trials. During the large searches all 12 stop
requests arrived during a search turn and all 12 competing additions
arrived during discovery.
No trial timed out, overloaded or required a resync. For the fresh and
populated stores respectively, the largest stop queue waits with an
active observer were 368 and 375 ms. The longest stop reply took
398 ms. A stopped state was visible within 1,119 ms and the competing
start within 1,140 ms in those trials. The 100 MB search took 26
requests. The largest turn read four million bytes. One search took
10.23 seconds, including a 1.63-second turn. These sample maxima
apply only to the trials under `pressurefinal1`.

### Actual clients, storage and worker checks

The [web build](../../apps/web/README.md#maintain-and-verify) used
`npm ci`, type checking, lint and all 228 unit tests. Chromium passed
49 connected and canvas cases, two assessment returns, the matched
comparison and a browser peer return on separate fixtures. The reviewer
saw three automatic checks, submitted a single request to check the
original operation and inspected its digest after reconciliation.
See `final1-web.log`, `final1-canvas.log`, `final1-assessment.log`,
`d-final1-visits.log` and `final1-peer-web.log`.

The [actual binaries](#actual-binary-scenarios) used the same release
tools. `cli-final1/check.json` confirms two isolated daemons, a captured
Cargo input retained after a local edit, exact replay after restart,
changed-request conflict and successful shutdown. The correction journey
kept eight tasks and three accepted model batches. The client supplied
no continuation batch. Both process and model scenarios in
`external-final1/report.json` passed on the clean revision in explicitly
nonqualifying fixture mode.

The ten manual cases matched the workspace list by name. Two physical
investigations ran with the release test executable and the browser peer
case ran with the debug fixture. The [six managed tests](#podman-project-attachment)
used the same approved local Slotbook image and host setup. All six
passed, including the collision and protected verification cases.
Inspection found no remaining test container, service, Quadlet file or
project pin. The three volumes designated for preservation remained.
The final manual case checked peer turnover and restart in release mode.
The [storage stress suites](workflow.md#storage-boundary-stress) also passed
all 346 cases. See `final1-managed.log`, `final1-long.log` and
`final1-storage.log`.

The workspace exercised interrupted activation, damaged guards, host
identity and the refusal to reactivate an old source. The earlier
[archived format 47 probe](#rechecking-the-review-cases) ran again
against the final binaries. All three stopped copies converted, withdrew
the pending use and retained exact replay and conflict across restart.
The source bytes matched. See `final1-cut.log`. No live store changed.

These checks used controlled providers and one Linux machine. A
phone-sized viewport cannot establish physical phone or deployed HTTPS
behavior. No volunteer, second physical device or hosted CI run was
part of this verification.

### Continuing through two renewals

The [growth exercises](../../tools/evidence/README.md) ran separately
on disk with the release tools. The withdrawal control kept one live
task, replayed the original creation and refused a changed request.
Its workflow document was 2,474 bytes at both 4,096 and 8,192 admissions.
See `withdrawfinal1/baseline.json`.

Each active workflow accepted renewals at 4,096 and 6,144 after refusing
the next admission. Both refused again at 8,192. The steered workflow
kept direction eight. Each run recorded 27 model calls, 8,129 stops
before entry, 8,161 expirations and 31 retained tasks. The table shows
logical bytes at each stopped checkpoint from `plainfinal1/active.json`
and `steerfinal1/steered.json`. Restart time in milliseconds includes
the session readiness poll.

| Admissions | Retained | Ordinary document | Steered document | Ordinary receipts | Steered receipts | Ordinary restart | Steered restart |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 1 | 2,026 | 2,824 | 15,654 | 18,846 | 232 | 220 |
| 257 | 15 | 2,429 | 3,162 | 692,093 | 693,901 | 193 | 213 |
| 481 | 20 | 2,430 | 3,163 | 1,272,774 | 1,275,056 | 225 | 224 |
| 4,096 | 25 | 2,448 | 3,181 | 10,429,960 | 10,439,492 | 270 | 265 |
| 4,097 | 26 | 2,457 | 3,190 | 10,437,670 | 10,447,208 | 274 | 279 |
| 8,192 | 31 | 2,449 | 3,182 | 20,810,247 | 20,821,837 | 266 | 324 |

The two `workflow-cost.json` reports cover 9,282 and 9,279 commits
respectively. An ordinary edit did not scan all earlier task identities.
Across all commits, including batches and expiry, the maximum was 32
changed rows and 328 task reads between commits. The ordinary and steered
document maxima were 2,537 and 3,325 bytes. The work index peaked at
8,360 and 8,822 bytes and an appended decision at 1,360 and 1,407 bytes.
Both runs recorded peaks of 8,515,584 bytes read and 5,687,552 written
between commits. These include other redb activity and exclude cache
hits. Receipts continue to grow. Both pressure exercises still permitted
a reserved stop, exact replay and a changed-request conflict after restart.

## Integrated Linux verification

On December 26, 2026, `c50eaeda` ran on the [qualified Linux host](#podman-project-attachment)
with a Ryzen 9 7940HS, 16 logical processors, about 61 GiB RAM, Btrfs on
NVMe and Rust 1.95.0 for x86-64 GNU/Linux. Disposable fixtures used
loopback endpoints, separate daemon stores and controlled replies.
The [full gate](workflow.md#full-local-gate) and [tool probes](workflow.md#strict-static-gate)
ran with the product toolchain. The build hashes and raw results below
are under ignored `target/sprint10/` unless otherwise indicated.

| Check | Result and location |
| --- | --- |
| Prerequisites and strict checks | `prereq-final4.log`, `strict-final4.log` and `target/strict-gate/` include compilation, formatting, Clippy, rustdoc, 30 repository contracts, dependency and workflow checks and a clean changed-content scan. Scanner probes in `target/strict-probes/` detected their negative samples. |
| Workspace and discovery | `suite-final4.log` and `list-final4.log` agree on 1,459 cases. The regular run passed 1,450. Nine manual cases ran separately. The [environment test](../../adapters/local-secret/src/lib.rs) also prints its child run. Count it once. |
| Public interfaces | Nightly rustdoc inventories in `target/public-api/final/` cover both feature selections of 15 packages. Relative to the Podman checkpoint, the runtime and capability host report a stop during execution separately from an adapter failure. No new protocol or storage version was needed for that distinction. |
| Web | `web-c50.log` covers type checks, lint, 223 unit tests and the production build. `browser-canvas-c50.log` covers 49 Chromium cases on fresh daemons. Separate fixtures cover the two assessment returns, manual steering, paired comparison and peer recovery. |
| Actual clients | `cli-c50/check.json` records eight retained tasks, three accepted model batches, no client continuation batches, parallel work, correction, receipt replay after restart and confirmed shutdown. Both scenarios in `external-c50/report.json` succeeded in explicitly nonqualifying fixture mode. |
| Storage and interruption | `storage-stress.log` covers 334 checks of runtime durability, task workflows, application state and task authority. The [stopped copies](#resumable-conversion-and-activation) exercise active work, interrupted conversion, damaged records, preserved host identity, cutover and refusal to reactivate the old root. |

The manual cases comprise [peer turnover](workflow.md#focused-suites),
[peer review in Chromium](../../apps/web/tests/browser/peer-return.spec.ts),
the [six managed cases](#podman-project-attachment) and the [combined
project and peer run](../../apps/daemon/tests/two_daemon_peer/recovery/redirect.rs).
Both turnover and the combined run used release builds. The logs are
`turnover.log`, `peer-final.log`, `pw-final10-1.log`, `physical-06.log`
and `physical-peer-final.log`. The review-only actor could
check the original invocation after restart. Displaying the returned proof
made no additional submission. A further deliberate check remained
available. The final inspection found no test container, active test
service or project pin. Preserved volumes remain in the rootless store.

### What the runs caught

* A controlled process first went uncertain when a stop reached a progress
  report during the release exercise at `5d35bd01`. The [regression](../../adapters/local-process/tests/process_execution/reporting_cleanup.rs)
  distinguishes that stop from a reporting error. A stopped outcome still
  needs termination, closed streams and a gone process group in time.
* A duplicated handle could retain the [staging lock](../../adapters/managed-linux/src/worker/project/pin.rs)
  after allocation. Two reproductions failed before explicit unlock and
  passed afterward, including a full directory. A genuinely busy lock still refuses.
* A live session update overtook a manual capacity read. A new task detail
  also arrived after the canvas had offered to replace a shared input.
  The client now waits for current totals and for the complete consumer
  list respectively. Loading method inputs in reverse order reproduced
  two cards at the same position. New cards now leave existing cards in place.
* One populated search exceeded the browser's 15-second assertion during
  other builds. Two CLI requests for that search took 10.3 and 2.4 seconds
  on the changing fixture. The original browser case passed on that store
  and a fresh one. The cause remains open. Timeouts were unchanged.
* A concurrent rebuild changed an external helper after pinning. That run
  refused. The completed checks used private copies of the built tools.
  An earlier timing trial with a refresh already in flight was rejected.
  The sender now waits until both observers are ready.

### Interrupted investigation

The [assessment fixture](../../tools/evidence/README.md#leave-an-assessment-unattended)
left the clients disconnected. The first reviewer obtained a direct
read alongside setup. An agent returning to the second investigation
tried the wrong address and got no workflow. Listing on the correct daemon
and opening the question showed the redirect at generation 15, conflict
at 21, one admitted trace at 30 and a question at 45. The receipt and
named result commands confirmed the decision and two terminal intervals
of 109,367 and 137,049 µs. No open starts remained. The browser reviewer
tried a limit already spent, corrected it and left the preview unsent.
Only a browser observation of that same edit could fill the stated gap.

The [Linux investigation](../../apps/daemon/tests/two_daemon_peer/recovery/investigation.rs)
started with a plain question, recovered its missing reply and asked a
follow-up in the same workflow. The owner attached a read-only project,
queued **Compare delivery**, revised its nested calibration, recovered
the activation receipt and edited one local copy. The origin still named
generation 2 of calibration. A real Slotbook worker read the local fixture
at `/project`. The peer had a separate execution profile and an observer
credential for a different daemon with 16 completed workflows. It measured
164,303 µs for setup and 36,339 µs for the first workflow read.
The origin compared the returned bytes after recovery. The worker's separate
local fixture recorded a 130,634 µs round trip. No local project
path was required on the serving host.

The [redirect exercise](../../apps/daemon/tests/two_daemon_peer/recovery/redirect.rs)
withheld the serving reply and an assessment proposal. After a challenge
to the setup time, a fresh client changed direction to browser refresh
and retained the independent clock check. The delayed proposal conflicted.
The renamed repeat, conflicting writer and attempt to remove the check
and finish failed. One fresh trace froze before entry. The pause also
won against the next tool call. Neither unrelated input nor restart
resumed execution. Naming the exact pause allowed one entry. Calibration
progressed while the remote invocation was still uncertain.

The controlled trace failed. A reviewer could read the failure while the
success consumer waited. Adoption redirected the named future binding
to the correction and left the failure readable. Separate cases required
a question and new authority or spending approval before resumption.
Reporting an untrusted 11 ms and the peer's late cancellation acknowledgement
left one uncertain start and three reservations. Only a scoped reviewer
could retrieve matching terminal proof. Its receipt replayed and changed
reuse conflicted. One serving entry remained, the active start closed and
two reservations for held work remained. The old report stayed queued.
The ordinary case also observed an overlapping writer wait for release.
Removal of the managed installation preserved the project.

The interrupted run deliberately lacked a valid pair. The final read at
generation 217 showed no uncertainty and one unmet check. See the saved
comparison, late read, redirect and removal in `physical/redirect-D2Kaua/`.
The failed verifier could not support an approval. A separate
[browser exercise](../../tools/evidence/README.md#return-from-another-client)
provided the positive pair through the public clients. Those observations
belong to their own edits and cannot resolve the earlier timing question.

### Return visits and paired observations

In `return-c50/`, the redacted example described a 40.7-second delay
including setup. The CLI and Chromium each submitted a plain task, lost
the accepted reply and disconnected. The other client found the original
answer, checked its receipt and asked which timestamps would distinguish
the explanations. The named answer supplied one follow-up per workflow
without inheriting tools or automatic continuation. Changed reuse and
a revoked visitor were refused. Using the keyboard, the returning client
could select **List**, **Workflow**, the receipt, **Read result** and
**Follow up** without drawing a connection. Browser submission through
disconnection took 1.85 s, discovery through reading the other answer
1.95 s and follow-up through its result 1.85 s.

Two Chromium sessions observed five pauses on a fresh fixture and five
on a fixture with 16 completed workflows. Each intervening resume named
the pause. Each pair matched daemon, fixture, workflow, actor, request
and generation. [Rust verification](../../tools/evidence/README.md#compare-delivery-traces)
accepted all five pairs across the two conditions. Mixed or incomplete
pairs failed. There were no timeouts or resyncs in the completed run.

The tables show median / maximum milliseconds from `distribution.json`.
Setup through a visible pause action ran once per session and store.
Submit estimates half the sender's HTTP interval. Each observer estimated
acceptance halfway through its own monotonic bracket around that sender.
The error allowance is half the bracket plus 1 ms. Direct is the sender's
separate workflow read. Hint runs from estimated acceptance to notification.
Dispatch ends when the session refresh starts.

| Client and store | Setup | Submit estimate | ± error | Direct | Hint | Dispatch |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| first fresh | 1524.9 / 1524.9 | 19.3 / 20.8 | 80.4 / 110.8 | 39.9 / 77.6 | 1022.5 / 1046.3 | 0.1 / 0.1 |
| first populated | 5024.6 / 5024.6 | 22 / 32.8 | 76.5 / 99.1 | 41.5 / 72.5 | 946.8 / 1418.2 | 0.1 / 0.3 |
| second fresh | 1633.3 / 1633.3 | 19.3 / 20.8 | 80.3 / 110.7 | 39.9 / 77.6 | 1228.7 / 1251.6 | 0.2 / 0.2 |
| second populated | 5225.1 / 5225.1 | 22 / 32.8 | 76.5 / 99 | 41.5 / 72.5 | 946.7 / 1418.1 | 0.1 / 0.2 |

| Client and store | Queue | Read | Refresh | Selection | Frames | Total |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| first fresh | 0.3 / 0.5 | 60.6 / 64.3 | 223.8 / 232.9 | 0.6 / 1 | 23.5 / 30.4 | 1270.4 / 1296.6 |
| first populated | 0.3 / 0.4 | 213.4 / 238.9 | 474.5 / 662.7 | 0.5 / 0.6 | 24.9 / 32.7 | 1517.9 / 2004.7 |
| second fresh | 0.3 / 0.3 | 60 / 65.6 | 250.4 / 253.8 | 0.6 / 1 | 31.9 / 32.6 | 1503.6 / 1515.8 |
| second populated | 0.4 / 0.5 | 245.2 / 275.3 | 506 / 559.9 | 0.5 / 0.8 | 20.5 / 28.3 | 1377.5 / 1963.2 |

Queue measures the browser wait from decoded session to workflow request.
Read ends at workflow decode. Both are inside refresh. Selection ends
at the corresponding visible notice. Frames covers two animation frames
with that notice visible and hit-tested. Total starts at estimated
acceptance. The instruments cannot separate daemon queue time from HTTP
or show physical display paint. Other checks ran on this host. Setup was
longer on the populated fixture and the direct read was much shorter than
either client's total. The original cause remains open.

The preselected first pair went through a protected check. The daemon
refused approval before the evidence arrived, a substituted verdict
and finish without approval. The [browser reviewer](../../apps/web/tests/browser/review-delivery.ts)
downloaded and compared both named traces and the verdict byte for byte.
Approval at generation 61 and deliberate finish at 62 were separate.
A new direction at 63 reopened work without carrying approval forward.

For comparison, an agent read a local issue stand-in and two traces
from an earlier trial (`visit4/`) in about six seconds at one-second
resolution. The first ambiguity was how both clients could describe
generation 7 with different acceptance timestamps. The edit identities
matched within each store. The clocks had different origins. A reader
still had to choose a pair and check receipt, source and authority.
Starting at the already selected approval action, the automated check
took 1.28 s to preview and inspect the three publications and 1.24 s to
approve and finish. These intervals omit instrument setup and measure
different decisions. They cannot establish a usability advantage.

All roles were agent-operated test identities on one Linux machine.
Separate sessions simulated another device. The small viewport was
390 × 844. No volunteer, physical second device, deployed network or
paid provider participated. No fixture decision approves real work.

### Growth in one workflow

The two [release exercises](../../tools/evidence/README.md) used the
binaries identified in `c50-build.txt` and 32-task withdrawal batches.
Each refused another admission at 4,096, 6,144 and 8,192. The first
two refusals preceded separate renewals. The final refusal preserved
the original receipt and changed reuse conflicted.

In `paused-c50/baseline.json`, one live task kept one 2 MiB output
reservation. Its active load stayed at two rows and 4,149,253 bytes.
The workflow document grew from 2,457 to 2,474 bytes and the work
index from 467 to 490. At 481 admissions the document was 2,462 bytes.
The [earlier snapshot](#snapshot-growth-with-one-outstanding-obligation)
was 459,723 bytes at 481 and refused 513. Task rows now live separately.
At 8,192, the current store still charged 17,141,487 history bytes and
16,440,716 bytes for 593 receipts. The redb file was 102,510,592 bytes.
The raw 11-request repetitions ran alongside other checks. Differences in
machine, workload and storage format preclude a speed comparison.

In `active-c50/active.json` the starting allowance was 4,096 tasks,
four concurrent tasks and 3,600,000 ms of execution. A probe used 501
input bytes and a 450-byte answer. The next probe read the preceding
publication. The other test loads started after the growth checkpoints.
The first row has one ready start and each later row has four. Ready is
median / p95 milliseconds from admission to start on the daemon clock.
With so few samples p95 equals the maximum. Input waits are separate.
Restart includes polling until the session responds.

| Admissions | Ready ms | Restart ms | Selection | Read bytes | Written bytes | Task bytes | Index bytes |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 32 / 32 | 200 | 4 / 8,841 | 0 | 1,501,376 | 15,678 | 165 |
| 5 | 50 / 58 | 219 | 5 / 41,929 | 237,568 | 1,762,624 | 77,838 | 165 |
| 257 | 50 / 117 | 212 | 5 / 42,273 | 491,520 | 2,524,416 | 228,108 | 202 |
| 481 | 52 / 57 | 228 | 5 / 42,277 | 716,800 | 2,647,296 | 305,818 | 202 |
| 4,096 | 54 / 59 | 278 | 5 / 42,301 | 950,272 | 2,705,600 | 383,538 | 204 |
| 8,192 | 48 / 57 | 286 | 5 / 42,311 | 1,150,976 | 2,671,872 | 461,258 | 204 |

Selection gives the peak rows / bytes in each probe interval against
200 rows and 516 MiB per turn. Read and written bytes are peak redb
file transfers between workflow commits, including unrelated store
traffic. They exclude cache hits, resizing, sync and separate files.
Task bytes and index bytes measure logical totals on the stopped copy.
The [cost checks](../../tools/evidence/src/bin/connected-tasks/growth/cost.rs)
require contiguous generations, at most five selected rows and at most
one changed task per ordinary probe commit. The final identical input
edit wrote no task. The raw `workflow-cost.json` also covers withdrawals,
expiry, repairs and contention. Across all intervals the largest selection
was seven rows and 45,843 bytes. A withdrawal batch changed up to 32 tasks.
Aggregate file traffic increased even with bounded task reads.

| Admissions | Retained | Document | History | Receipts | Receipt bytes | Output bytes | redb file |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 1 | 2,026 | 28,002 | 2 | 7,462 | 3,202 | 3,686,400 |
| 5 | 5 | 2,340 | 110,003 | 7 | 24,827 | 14,210 | 4,214,784 |
| 257 | 15 | 2,429 | 533,917 | 37 | 699,075 | 32,385 | 5,541,888 |
| 481 | 20 | 2,430 | 847,808 | 61 | 1,297,780 | 46,155 | 10,547,200 |
| 4,096 | 25 | 2,448 | 4,373,975 | 297 | 10,743,793 | 59,925 | 60,600,320 |
| 8,192 | 30 | 2,449 | 8,361,136 | 565 | 21,462,631 | 73,695 | 120,664,064 |

Retained counts task rows. Document and history are logical bytes. Output
is published artifact content. The redb file includes allocated space.
The settled checkpoints had no active rows or reserved outputs. One
receipt slot and 8,192 receipt bytes remained protected. The stopped
inventory matched all 30 entered intervals, including two failures and
5,203 ms of overlap. Total execution charged was 22,025 ms. The 26 model
calls used a controlled endpoint. The remaining entries were processes.
The first attempted correction failed. Adoption of the later success
preserved the failure and changed only the future binding.

| Expired this round | Eligible detail | Net history credit | Protected history | Active bytes | Collection ms | Idle ms | Wakes / turns |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 242 | 348,964 | 314,437 | 4,780,027 | 4,154,161 | 5,442 | 2,001 | 68 / 0 |
| 219 | 315,798 | 284,701 | 4,779,986 | 4,154,161 | 4,715 | 2,001 | 44 / 0 |
| 3,610 | 5,205,620 | 4,689,430 | 4,779,982 | 4,154,161 | 84,841 | 2,001 | 58 / 0 |
| 4,091 | 5,903,313 | 5,318,302 | 4,779,974 | 4,154,161 | 96,450 | 2,002 | 49 / 0 |

Each collection used a separately approved one-second retention period
and restored 30 days. Eligible detail and net credit are bytes before and
after allowing for compact evidence. Protected history and active load
are bytes before collection. Each waiting consumer pinned a publication.
It accounted for two active rows, one reservation and a 2 MiB output
allowance. The configured active ceiling was 65,536 rows and 32 GiB.
The first interruption after seven expirations recovered in 279 ms.
Each expiration changed one task in its own generation. Across the four
client-idle intervals host wakes included 57 timer expirations. There
were no workflow turns, selections or commits during those intervals.

A busy task waited between 2,060 and 2,744 ms after becoming ready.
An independent neighbor started after 116 ms. The stopped process had
no pending release. With 124 accepted fill edits the daemon charged
268,434,585 of 268,435,456 receipt bytes across 699 entries. Three
slots and 24,576 bytes remained protected. Ordinary edits refused.
A reserved stop succeeded. An insufficient increase failed, then an
authorized increase let the original edit proceed. Create and expired
withdrawal receipts still replayed and changed requests conflicted
after pressure and restart. These local samples establish the observed
bounds and recovery behavior on this fixture.

## Podman project attachment

The focused all-feature run on Rust 1.95 passed 1,285 tests including
the [native project suites](#native-project-selection), managed Linux
and 30 repository checks. Six physical cases ran separately. The two
manual peer exercises remain outside that count. Both Slotbook initializer
tests passed. The formatting, all-target workspace, Clippy, production
dependency and warning-denying rustdoc checks passed. The 30 default and
all-feature public API inventories cover the [method
packages](#shared-method-activation) plus managed Linux. The new surfaces
carry the environment, selected result, managed tool invocation and
project pin across their owning crate boundaries.

Windows GNU cross-target Clippy checked the daemon, CLI, capability host,
redb and managed Linux with all targets and features. This checks compilation
only. Managed Linux still refuses execution there.

The [physical cases](../operations/managed-linux.md#platform-qualification)
used an x86-64 Arch Linux user session on kernel 7.3.11-arch1-2, Podman
6.2.1, runc 1.6.1 and systemd 263. The account had two disjoint ranges
of 65,536 subordinate UIDs and GIDs and user lingering. The [Slotbook
build](../../examples/managed-linux/Containerfile) used the official Rust
1.95.0 Bookworm base at
`sha256:4c2fd73ef19c5ef9d54bee03b06b2839a392604fbfcd578ed948b71b37c1d7fb`.
The local image was
`sha256:a94326942a13dd7f081188c9eb4fc42d8683801ea92b65e0aa0ca421c105483f`.
No model service ran in that image.

The owned-volume exercise reapplied and reopened the same installation,
then verified the preserved volumes. A colliding container survived the
failed unit start. The protected verifier exercised renewal, timeout,
recovery and refusal before entry. Its first preparation refused a host
with only one subordinate range. The successful run used the second
range and lingering described above.

The [mount checks](../../adapters/managed-linux/src/worker/project/tests.rs)
observed `/project` as the working directory. Copying to an existing file
returned a read-only filesystem error. The writable copy changed its bytes
and preserved the UID, GID and mode. Real containers with a different
source or user mapping and a replaced project root failed before the
requested program could run.

The [runtime exercise](../../adapters/managed-linux/tests/support/project.rs)
observed a host writer wait for the worker and then write. A controlled
model made one worker call in two rounds. Terminating a separate owner
left an uncertain result and a blocked writer after reopen. Physical
fencing closed the installation use. The task remained uncertain and
the native directory stayed protected.
Generation replacement, removal and collection of an eligible withdrawn
task preserved the original and edited files. The managed start remained
protected. Raw inspection, execution and recovery records are under the
ignored `target/sprint09/physical` on the test machine.

The [public daemon case](../../apps/daemon/tests/control_plane/binary/project_worker.rs)
used separate installation and project actors. It checked the direct
result, activated a saved method, replayed the activation, read the
named output and removed the installation. In a separate CLI visit a
read grant refused a writable selection. Correcting the mode accepted
the worker at generation 1. The first result display hid the download
behind an empty text message. The revised display gave the artifact
command directly. The 147-byte result contained `paired measurement`.
After removal and restart the original receipt and result remained
readable. A new request for the removed worker failed.

Web checking, lint, 218 unit tests and the production build passed.
Two connected Chromium cases covered project and method return on
a daemon without an offered worker. The worker controls used component
fixtures. Physical execution was checked through the daemon and CLI.
These observations establish neither physical-device usability nor
compatibility with other OCI runtimes.

## Shared method activation

The focused all-feature run passed 1,190 tests across the same packages as
[native projects](#native-project-selection). The two manual peer cases remain
separate. Formatting, workspace all-target checking, warning-denying Clippy
on the changed backend and 30 repository checks passed. Public API review
compares both feature selections under `target/public-api/08/` with the project
checkpoint, including the new workflow commit field and matching client contracts.

On Linux with Rust 1.95, [blueprint tests](../../crates/blueprint/tests/methods.rs)
exercised recursion, repeated empty references, qualified aliases, export
rewrites, expansion size including the last usable byte and the task limit.
The [store cases](../../adapters/redb-store/tests/task_workflows/methods.rs)
raced an edit with activation and injected failures before and after commit.
Reopening found either the waiting use or one acceptance. Refused changes
left no partial copy. Collection released the last snapshot while the
receipt still replayed. A stopped physical 45 copy retained the existing
workflow and project receipts without adding origins.

The [daemon cases](../../apps/daemon/tests/control_plane/methods.rs) used
a controlled loopback endpoint. They covered two actors, a changed grant
after restart, direction and account changes, a failed child and a lost
reply. While another workflow held the last permit, preview reported a busy
executor and the daemon accepted a queued reference. The use waited even
after its missing input arrived. After release it advanced without a client
editing the target. An unauthorized consumer
could not borrow the execution owner's capability grant.

In Chromium, **Compare delivery** selected calibration generation 2 before
the library reached generation 3. A fresh client edited the queued local
clock check, supplied its missing fixture and passed the review's named
publication to later work. From a separate CLI invocation the workflow
read led to the activation receipt, its four task IDs and the selected
generations. Changed reuse conflicted. In another disposable workflow a
stale binding edit was refused. Reading the current generation and resubmitting
the binding let the clock task run with the captured text. The web checks
included static analysis, lint, 212 unit tests, a production build and the
project and method cases on one fresh fixture. These were agent observations
on one machine. They establish neither model quality nor a physical device test.

## Native project selection

On Linux with Rust 1.95, the focused all-feature suites for blueprint, authority,
control, runtime, persistence, capability host, the control protocol and client,
daemon, CLI and the local process, model provider, HTTP peer and redb adapters
passed together with the repository contracts. The 1,184 passes include the
30 repository checks. The two manual peer lanes were outside this run.
Formatting, the all-target workspace check and warning-denying Clippy for
the daemon, CLI, evidence, capability host and redb also passed. Windows GNU
cross-target Clippy covered local process compilation only.

The [daemon cases](../../apps/daemon/tests/control_plane/projects.rs) observed
the process marker in the selected folder and denied a new submission after a
grant change. A second actor saw the task without the folder. CLI association
preserved queued explicit paths and a restart recovered the same receipt.
Removing a spare registration left an external edit intact. The model tests
checked that an automatic proposal cannot supply its own accepted binding or
increase file rights using a process claim. Reopening kept the uncertain writer.
The stopped-copy checks compared physical 44 records without rebuilding planners.

With the private Rust fixture, the CLI read the workshop brief and received
“Measured browser refresh”. A new invocation found the completed follow-up
with empty tools and paths. Two Chromium sessions recovered an interrupted
registration by receipt, changed settings after preview and kept a deliberate
read-only selection. Four connected cases covered that path, uploaded content
after closing the browser, lost acceptance and an ordinary tool-free follow-up.
The web checks included static analysis, lint, 203 unit tests and a production
build. These were agent observations on one Linux host with controlled responses.

Default and all-feature public API inventories covered the libraries above and
the evidence library. Review followed the selection, serving claim and receipt
contracts through their production clients. Repository contracts checked
product dependency resolution separately from helper features.

## Baseline before continuous workflows

On Windows with Rust 1.95.0 at `fdee7a66`, disposable runtime and redb cases reproduced
three failures. Binding unrelated text cleared Wait. A paused dispatch failed without entering.
Reopening a paused frozen start stranded it after Continue. Ordinary reopen entered once with
the identical dispatch. Exact creation replay and changed-request conflict survived both reopens.
An opt-in proposal could remove a required comparison and request finish. A fixed-width
diagnostic reached 481 admissions. The next batch of 32 exceeded the default output reservation
despite removals. The connected fixture failed to construct its Windows grant. See the controlled
cases and limitations in `fd290c0a:docs/development/virtual-office/revival-planning/evidence.md`.
These observations describe the earlier revision only.

## Durable pause and one-off return

On December 18–19, 2026 the Windows checkout through `84747d49` exercised a fresh client
against a controlled endpoint. The owner first needed help after selecting automatic proposals
for an answer-only model. Preparation refused before the provider received the request.
The model profile now determines which controls appear. A separate daemon case rejects the
same unsupported choice even if a client supplies the request directly.

Codex inspected the failure in the connected UI and submitted a redacted delay report.
In a separate Chromium run a fresh browser found the same answer after the first page closed.
Asking which timestamps would distinguish causes sent just the first task's `final_text` as
context. The second definition had no tools, paths or proposal policy. The returned screen
identified both the configured executor and the source. Scripted answers verify which input reached the model.
They do not measure delay, establish reasoning quality or show whether a returning person
understood the executor and preferred this to a shared issue.

The following all-feature suites passed on this host. Logs are local under
`target/revival-01/`. The [focused checks](workflow.md#focused-suites) give build prerequisites.

| Boundary | Executed cases | Observation |
| --- | ---: | --- |
| `durable_runtime`, `effect_worker`, `native_path_claims`, `model_admission` | 63, 9, 1, 8 | No entry while paused, exact frozen start after resume and restart, refusal of stale resume, unresolved cleanup retained, lost commit replies on either side of entry. |
| Blueprint tasks, host registry, provider mock endpoints | 4, 19, 34 | Authority loss after the model response prevented the requested tool. The positive process case checked stdout. Windows refused unqualified file access before entry. |
| Protocol and Rust client, CLI, daemon `control_plane` | 26, 45, 44 | Named pause, independent waiting, lost replies, receipt conflicts, capability restrictions and restart. |
| `connected-tasks` and repository contracts | 9, 30 | Drive-root grant and invalid scopes, operator documentation, feature and consumer boundaries. |

The admission fairness case now fixes elapsed time so 32 unsettled tasks cannot consume the
time budget while the test runs. A Windows fixture could accept a connection before request
bytes arrived. After setting blocking reads with a timeout, all four tool-loop cases passed
ten consecutive repetitions. Daemon cases timed out during concurrent builds. The serial rerun
passed with the same deadlines. Unix physical claim contention and Linux file effects remain
outside this Windows run.

The [finite connected check](../../tools/evidence/README.md) passed with the release daemon,
debug CLI and separate stores (`check06/check.json`). It used a registered process on Windows.
It retained the captured input, recovered the original receipt after restart, refused altered
reuse and shut down both daemons. Type checking, lint, production build, 104 web unit tests
and all 40 connected Chromium cases passed. Earlier browser runs exposed an outdated wait
expectation and timeouts during builds. The final run used the release fixture on fresh stores
with retries disabled (`browser05-tests.log`).

The workspace compiled with all targets and features. Formatting, focused Clippy,
warning-denying rustdoc and the three discovered doctests passed. Windows still reported
unused items in the managed Linux adapter and ts-rs attribute warnings. Review covered
default and all-feature public API inventories for twelve libraries and the daemon and CLI
product feature tree.
The [API policy](../reference/public-api-policy.md) describes the durable records and host ports.
This is focused local evidence. It does not establish integrated acceptance.

The desktop editor and result view now share space with the graph. The Windows check
used the same disposable release fixture with the revised web build. All 104 unit tests
and 40 Chromium cases passed without retries. At 390 × 844, expanding the editor hid
the graph and returning restored the draft and camera. At 1280 × 720, the graph remained
interactive beside the editor. A lost pause response recovered by receipt without moving
the drawing. Screenshot review caught labels showing through the phone editor even though
the graph was marked hidden. Removing the covered view from layout cleared the labels.
These are simulated viewport checks, with scripted model replies and no owner rating.

### Restart with a connected observer

On Windows, keeping a result open in Chrome prevented the supervised daemon
from exiting within the fixture's 30 seconds. An HTTP test that left the
workflow stream connected reproduced the failure at its 15-second deadline.
Closing that stream when the host drains or stops let the test observe a
clean end of response. All four control-plane stream tests passed.

Codex repeated the restart with a result open in a private Chrome window.
The browser reconnected to the same daemon. Follow up kept the configured
reviewer and one input connection. Both tasks completed. The controlled
second answer required the first task's text. This checks restart and
context delivery on one host. The fixture supplied both answers.
See `target/revival-02/indexes/{sse-red,stream-green,direct2-owner}.log`.

### Snapshot growth with one outstanding obligation

The [release probe](../../tools/evidence/README.md) at `e1ac1826` ran on Windows 11 Home
10.0.26300, Core i9-13905H (20 logical processors), Rust 1.95.0 x86_64 MSVC. It used the real
daemon, redb and loopback Rust client on a disposable root. The workflow allowed 4,096 admissions
with default storage. One paused task lacked an input. Each batch added 32 tasks and withdrew
them before the next checkpoint. Offline inspection verified one live row, only stopped
withdrawals and no starts. No model or process ran in this workflow.

Times are milliseconds. Each pair is the median and maximum of 11 public requests for one
read or a one-byte input edit. Restart is a single process launch through authenticated session
readiness, sampled every 100 ms. Each restart recovered the pause and last receipt.

| Admissions | Read | Edit | Restart | Document bytes | redb file bytes | Receipts | Reserved output MiB |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 2.8 / 19.6 | 9.0 / 17.4 | 560 | 2,761 | 3,686,400 | 13 | 2 |
| 33 | 4.4 / 13.0 | 12.4 / 16.1 | 530 | 33,226 | 4,210,688 | 26 | 66 |
| 257 | 8.4 / 9.0 | 27.3 / 60.4 | 543 | 246,475 | 4,870,144 | 51 | 514 |
| 481 | 20.3 / 106.4 | 66.4 / 132.4 | 545 | 459,723 | 7,041,024 | 76 | 962 |

The first rejected batch would have reached 513. Its output reservation alone required
1,075,838,976 bytes against 1,073,741,824 bytes of history capacity. The API refused with
`invalid_input` at `task_storage`. Generation, count and pause survived and the first create
replayed exactly. At 481 the store reported 460,204 history bytes, 973,047 receipt bytes,
1,704,443 reserved control bytes and zero artifact content bytes. Raw repetitions are in
`target/revival-01/growth3/baseline.json`. The adjacent `bin` and `build.txt` retain the
executables, hashes and compiler version. A separate run during other checks reached the
same refusal. Snapshot size measures serialized data. These timings do not measure disk
traffic, scheduling delay, idle cost or growth beyond exhaustion.

### Output reservations and guarded staging

On Windows the same release exercise with per-task reservations accepted the batch to 513.
At 1, 33, 257, 481 and 513 admissions the one waiting task reserved 2,097,152 bytes.
Each restart recovered the pause and last input edit. The original create replayed exactly.
The last document still held 490,187 bytes. The raw repetitions in
`target/revival-02/growth1/baseline.json` overlapped other builds, so they establish
capacity and replay behavior only.

The redb unit suite and six focused integration targets passed 72 cases. A pending upload
survived settlement and restart without debiting another producer. A private copy acquired
the two daemon metadata tables in one transaction. Failures before and after that commit
left source bytes unchanged and ordinary open refused the copy. These checks cover staging,
with task conversion and activation still outstanding.

The header and invocation projections passed 74 redb tests. Three headers fit on a single
page when the corresponding 2, 2 and 5 MiB documents needed separate pages. A damaged
header refused replacement and a missing header refused reopen. A missing entry proof
and a proof copied from another workflow each refused publication without spending
output space. The second producer could still publish. An older document mislabeled as idle
initially escaped the scheduler's version check. Requiring a checked read for an unfamiliar
version restored the refusal in the durable runtime suite.

The header build at `955ebd8b` also reached 513, charged one 2 MiB output promise and
replayed the create (`target/revival-02/growth2/baseline.json`). At 513, the store reported
491,399 history bytes. The workflow document remained 490,187 bytes.

With addressed rows (`f0dcccb0`), the release exercise again recovered the pause and last
edit after each restart. The create replayed exactly and output reserved stayed at 2 MiB.
The smaller workflow document came with additional per-row storage. Logical history includes
the checked envelopes and discovery header. It excludes the separate exact receipt allowance.

| Admissions | Workflow document bytes | Task row bytes | Total history bytes |
| ---: | ---: | ---: | ---: |
| 1 | 1,856 | 1,154 | 4,236 |
| 33 | 1,857 | 39,938 | 43,024 |
| 257 | 1,858 | 311,426 | 314,516 |
| 481 | 1,858 | 582,914 | 586,004 |
| 513 | 1,858 | 621,698 | 624,788 |

The raw report is `target/revival-02/growth4/baseline.json`. A separate storage regression
compared the bytes for task A before and after editing task B. They matched. A stale
continuation, a mismatched identity and an attempted count reduction were refused.

At `7100a8aa` the loopback client walked 1, 1, 6, 10 and 11 task pages at those counts.
Each walk found the waiting task once and returned all IDs in order. With 11 samples per
operation, the median point read was 909 microseconds at one admission and 1,010 at 513.
The first page rose from 996 to 2,538 microseconds and the input edit from 2,093 to 16,497.
These are local observations during other builds, with raw samples in
`target/revival-02/growth5/baseline.json`. Edits still read the retained tasks.
A runtime test damaged the second task payload. The first page of one task and the first
point lookup succeeded. Reading the damaged row and scheduling the workflow both failed.

The [offline historical check](../operations/daemon.md) ran on three stopped physical 20
fixture stores from the prior checkpoint. The growth store contained one workflow and
76 receipts, the browser store 35 and 71, and the connected exercise three and six.
Source database SHA-256 and modification time matched before and after each run.
Each disposable copy was gone when inspection returned. The legacy runtime test rejected
a false entry proof, missing settlement capacity and a changed output reservation.
The three disposable conversions compared 153 receipt records byte for byte, read back
the task rows and passed the offline integrity scan with artifact hashing after reopening.
The storage test rejected a missing receipt and an insufficient history allowance. Injected
failures on each side of the workflow commit and the format commit left the old database
unchanged and the scratch directory empty. These checks cover software errors during a
rehearsal. They do not establish power-loss recovery or exclusive activation.

In the control fixture a frozen planner, a saved proposal and an eligible repair were
projected separately. Restart and two maintenance passes left the responses, rejection
counts and task counts intact. Direct automatic submissions failed. Replaying a scoped
manual edit created one new task and kept the original response. These tests install the
projection in a fixture and do not establish exclusive activation of a converted store.
The canvas component test found no outgoing edit on selection and submitted a chosen task
and dismissal together without releasing a separate wait. With control 3.8 at `c854036b`,
105 web unit tests and 40 connected Chromium tests passed. The browser run used two fresh
Windows release daemons and no retries. Its phone coverage used simulated viewports.

### Exact receipt lookup

On Windows the control 3.9 independent client recovered an accepted create after restart.
Changing the destination or omitting a previously supplied field conflicted. An unknown ID
left both the receipt and new workflow absent. A different actor could not recover the
receipt. The executable CLI verified a create and an edit and refused the wrong destination.
These cases used retained requests with earlier format parameters. They do not prove which
client version sent a request or exercise activation of a converted store.

All 44 daemon control-plane cases, 29 CLI automation cases and 26 Rust protocol and client
tests passed. The web checks passed type checking, lint, production build, 105 unit tests
and 40 connected Chromium cases against fresh release fixtures without retries. The lost
pause reply case compared the verification body with the original submission. Phone checks
used simulated viewports. Local logs include `target/revival-02/host45.log` and
`target/revival-02/browser8.log`.

### Supplied input history

On December 20, 2026 the Windows checkout based on `91f3e3ad` added input rows in
physical and internal format 26. The [growth exercise](../../tools/evidence/README.md)
ran against fresh release binaries. At 1, 33, 257, 481 and 513 admissions each reopen
found the last probe value at its accepted generation and one 2 MiB output promise.
The original create replayed exactly. At 513, task rows used 621,698 bytes, workflow
metadata used 1,812 bytes and total charged history was 655,280 bytes. The median of
11 input edits rose from 8,889 to 64,776 microseconds. The run overlapped other builds.
It demonstrates retained values and accounting, without isolating the cost of each read.

The [historical check](../operations/daemon.md#offline-inspection-and-backup) verified
three physical 20 fixtures with 153 receipts and two physical 25 fixtures with 160.
The five source database hashes and modification times matched after the check.
The copy checks covered 75 workflows. Both conversion paths rejected lost input values
and survived injected interruptions on either side of the workflow and format commits.
These are disposable rehearsals. No live owner was replaced.

The all-feature blueprint, persistence, runtime, control, redb, capability host, protocol,
Rust client and CLI suites passed 303 tests including doctests. A started task retained
its file and the next task used its replacement. Ordered intermediate and equal bindings
survived reopen. Invalid, stale, unauthorized and replayed requests left storage usage
unchanged. A corrupt superseded row failed the integrity scan without blocking the current
read. Removing the row failed reopening.

Logs and raw samples are under `target/revival-02/inputs/`. Review covered default and
all-feature inventories for blueprint, persistence, runtime, redb, control, capability host
and evidence under `target/public-api/02-inputs/`. The product feature tree excluded the
test and evidence features. These local checks do not establish power-loss safety, later
expiry behavior or integrated acceptance.

### Guarded task reads and discovery

On December 20, 2026 the Windows checkout based on `0daae955` passed 309 package
tests and doctests, 43 daemon unit tests, 46 control-plane cases and the connected CLI
exercise. A stale selection failed at the pinned generation. A live read retried twice.
An unreadable neighbor did not prevent checking one producer or selecting one proposal.
The complete transition still refused the damaged history. A grant covering only the
text in a mixed result could neither match that text nor download it as a combined result.

The daemon test spent the first search window across two workflows. A new client used
the cursor to find two adjacent matches in the second workflow, returned it once and
continued to the third. Another actor, a different query and a changed cursor failed.
The first connected browser run exposed a race between selecting the next page and
receiving a live update. The app test reproduced the return to the previous page. Both
reads now request the selected page. A separate start-race case observed preparation
and completion without observing the running label on two runs, one without a build.
An app test reproduced a hidden content search ahead of every visible task refresh.
The client now refreshes the selected task directly and repeats the search on return.
The final fresh Chromium run passed all 41 connected cases, including the original
start-race assertion. A fresh client tried a misspelling, advanced an empty page,
corrected the search and found the last task of a 60-task workflow. The search
stayed visible through paging. The web checks passed 106 unit cases, type checks,
lint and the production build. These were agent-run checks on controlled daemons.

The release growth run again reached 513 admissions with one 2 MiB output promise.
At 1, 33, 257, 481 and 513 admissions the median input edit took 1,993, 3,010, 5,708,
9,207 and 10,381 microseconds respectively. The run shared this machine with browser
tests. The earlier run shared it with builds. These timings do not isolate the effect of
the change. At this checkpoint, edits still read the workflow's task rows.

Logs and samples are under `target/revival-02/reads/`. Default and all-feature API
review covered blueprint, runtime, control and daemon under `target/public-api/02-reads/`.
The product feature tree excluded test and evidence features.

### Reopened task evidence

On December 20, 2026 the Windows debug daemon built from the checkout based on
`5ab715b1` ran the [offline task check](../operations/daemon.md#offline-inspection-and-backup)
on the five stopped fixtures used for input history. The reopened copies passed the
runtime checks for 75 workflows and the byte comparisons for 313 receipts. All five
source database hashes and modification times matched afterward.

The storage test refused the last of 33 workflows while the original database was
still locked. A fresh attempt checked the complete inventory. Runtime tests changed
saved definitions, a grant decision, a frozen budget, report order, results and clock
balances. Each inconsistency failed verification. Later input edits and policy changes
left legitimate earlier captures readable. Control tests exercised saved and repaired
decisions and refused a changed response, key or alias map.

These are disposable inspections. They do not establish that the copied installation
can take over the source's external work. Older entries lack a breakdown of prepaid
nested calls. The check compares recorded totals with the grant and counts each
entered parent as a lower bound. Logs are under `target/revival-02/verification/`.

### Individual review after addressed conversion

The Windows storage tests put a planner on the second task page of a physical 25
workflow with 201 tasks. The projected review flag changed only that row. The original
receipt and frozen generation survived. The exact byte allowance succeeded, and one
byte less failed. Changed inputs, missing or replaced tasks, removal of an existing
hold and a changed start failed inspection.

Control exercised both source layouts through the runtime projection in disposable
stores. Saved, repair-eligible and late replies stayed held across restart. A stale
review failed. Replaying a successful review after restart returned its original
receipt with unchanged usage. In another case a queued planner published after
cutover. Closing an earlier proposal left that reply held, while a newly created
planner admitted one checked batch. The [offline check](../operations/daemon.md#offline-inspection-and-backup)
also passed on the five stopped fixtures with unchanged source database hashes and
modification times. Logs are under `target/revival-02/hold/`.

### Cancellation discovery

The Windows regression on `e4aabc65` requested two stops and polled twice with room
for one request. The second poll returned the first attempt again. With a task cursor,
the next poll reached the other attempt even after both execution clocks advanced.
An unacknowledged request could be found again after wraparound. Replaying a settled
or acknowledged request made no further adapter call. The unresolved invocation kept
its charge and had no end time.

Separate cases reached the 201st workflow after an empty header page and the 201st
task in one workflow or across two. A changed run, task, attempt, invocation or stop
flag prevented delivery. An unrelated unreadable row did not prevent rejecting the
stale request. It still blocked settlement until the test restored the original row.
The five focused cases and the original failure are under `target/revival-02/cancellation/`.

### Preserving the rest of a generation

On Windows the previous check accepted a same-size change to a copied execution file
and staged a second task balance. Lookup also returned a correctly checksummed receipt
whose workflow was missing. The regressions now refuse all three. Receipt tests also
cover a different command key and a future generation during lookup, replay and
inspection. The inline check refuses changes to workflow metadata, task identities
and entry or managed proofs even if the destination callback accepts them.

Storage tests changed individual rows, exchanged equal-size values, moved bytes across
key and table boundaries and changed clock metadata. Each changed the digest of the
records that must survive conversion. Separate tests exercised missing or renamed
execution work, empty directories, changed artifacts, a missing guard and a foreign
backup manifest. The daemon checked 75 workflows and 313 receipts on the same five
stopped fixtures. The source database hashes and modification times matched afterward.
Logs are under `target/revival-02/preservation/`. These comparisons leave external
host readiness and ownership transfer untested.

### Complete receipt pages

On Windows the storage writer accepted a 512-byte actor and two 512-byte command
keys differing in the last byte. The authenticated daemon uses narrower identities,
so the fixture wrote through the Rust storage port. At `a4184c2b` the real
`storage-admin records` and `scan` commands both failed at the earlier 512-byte
cursor limit. The record reader also accepted a continuation for a missing key.

The revised commands returned both receipts across pages, rejected a changed
hash mode and verified a guarded backup with the same document count. The original
database bytes matched. Direct storage tests exercised the 1,028-byte key and
1,062-byte integrity position, refused one extra byte and rejected a missing
position. Exact replay after reopening returned the earlier acceptance and a
different request conflicted without changing usage. The 512-byte limit still
applies to other record families. Logs are under `target/revival-02/cursors/`.

### Replacing supplied values

Before the change an input replacement failed when an unrelated task version
was unavailable. The same edit now succeeds with a paused start and preserves
its frozen value, unentered state and output reservation. This case isolates
the read set. It does not repair damaged history. A new name or a final value
that grows in even one slot still needs the task graph. Tests included repeated
names, quotes, control characters, captured files and the combined input limit.

The control test interrupted the commit on both sides of publication. Reopening
showed either the original usage and bindings or the entire batch with its
receipt. Changing just an intermediate value conflicted. Revoking access
blocked replay.

On Windows a release run with no concurrent build measured eleven replacements
at each of 1, 33, 257, 481 and 513 admissions. Median times were 2,042, 2,133,
1,952, 2,220 and 2,584 microseconds. The single waiting task kept one 2 MiB
output reservation. Each restart recovered the latest probe and the original
create replayed exactly. These samples cover an existing one-letter value.
They do not measure other edits or establish a speedup over earlier runs with
different machine loads. See `target/revival-02/rebind/growth/baseline.json`.
The release daemon also checked five disposable legacy copies containing
75 workflows and 313 receipts. Source hashes and modification times matched.

### Worker reads and settlement

With the earlier worker code, changing a required frozen JSON null to typed
absence left the process request unchanged and execution succeeded. The
worker now refuses the change before entry. The original null still works.
Contradictory activity, output and entry evidence also blocked preparation.
Storage refused a managed hold on an ordinary selection before publication.

Tests on disposable stores supplied damaged task evidence after preparation or
after a real terminal report from the deterministic executor. A completed label without
entry, a result missing its report and a report missing its result all kept
the claim. Restoring the matching terminal pair allowed reconciliation to
release the claim without another entry. An unreadable sibling blocked final
entry and deferral. It did not prevent checking an already settled attempt
or retrying an interrupted release. These checks cover runtime's release
decision with a controlled executor. Logs are under `target/revival-02/workers/`.

### File ownership during staging

On Windows at `a608ca21`, a second hard link to an inspection-only backup's
database allowed a writable open from another root. The existing generation
guard was in the backup directory. The old maintenance binary also accepted
the second name, staging copied an aliased execution file and upload replay
reported an offset for an aliased partial file.

The revised writable open refused the other name without changing the backup
database bytes or modification time. The copy tests rejected additional links
to unfinished execution work, temporary uploads and retained content, including
links created after copying. Verification also rejected linked guards and
databases. After removing only the test aliases the copies verified again.
Artifact resume, append and public read refused the extra names. The original
offset, content and charges survived and the upload could finish.
The maintenance executable refused the database alias for overview, legacy
inspection and backup. A second name for an execution file also blocked
backup before destination creation. Once the files had single names the
same source produced a verified backup.

These are checks at file open on a controlled Windows filesystem. They do
not cover hostile concurrent changes, copied databases with distinct file
identities or exclusive activation. The Unix check was not exercised here.
Logs are under `target/revival-02/ownership/`.

### Retained peer and controller tasks

The two-daemon placement test found zero retained selections after successfully
checking both remote results. Its stopped-store assertion decoded the metadata
alone. Requiring the expected task count in the controller upgrade test exposed
the same error. Both tests now reopen the addressed rows at the saved generation.
For each old grant the controller test found the refused task, with no start
or result, and checked the original authority and receipt.

On Windows the two selected peers retained their different repository results
and exact capability generations across restart. Both reopened snapshots also
passed the runtime import verifier. The two ordinary peer scenarios and 57
peer service tests passed. The separate release longevity case was excluded.
These fixtures used controlled local hosts. Logs are under
`target/revival-02/ownership/`.

### Immutable task records

At `a93f28cb` storage accepted another definition version after a start had
frozen, even when the new text was identical. Physical 27 refuses the extra
version. A nine-generation task retained three definitions, both authorization
decisions, one start, three reports and the result. The test read the individual
values from redb and compared their encoded sizes with the task and workflow
charges. Reopening kept the original edit receipt and a changed request conflicted.
Faults on both sides of the commit for a revision, start, final entry, progress
report and result left either the previous sequence or the complete new one.
The physical 26 maintenance executable refused a stopped physical 27 fixture.
The current executable inspected it. Both left the source hash and timestamp intact.

A report changed to different valid JSON of the same size failed point reads,
page reads, integrity inspection and the next write. A scan with a limit of
one resumed inside the sequence and found a fact without a task. Runtime tests
now present inconsistent immutable evidence through a test reader. The writer
would otherwise reject the damage before the runtime verifier could see it.

On Windows the debug daemon checked eight stopped fixtures from physical 20,
25 and 26. The disposable copies reopened with 114 workflows and 479 receipts.
Every source database hash and modification time matched afterward. A physical
26 fixture retained its earlier bindings, original proof, task generation and
final decision without gaining a missing preparation decision. Interruption
tests covered both sides of workflow projection and marker publication.
These checks do not establish resumable conversion or activation.
Logs are under `target/revival-02/facts/`.

The Windows release fixture repeated eleven one-letter replacements at each
of 1, 33, 257, 481 and 513 admissions with no other build or test running.
Median times were 2,129, 2,014, 1,643, 1,802 and 2,113 microseconds.
At 513 admissions the task rows and their immutable records occupied
651,965 charged bytes. One waiting task kept the same 2 MiB output reservation
throughout. The create request replayed exactly. These results cover the
existing binding case only. See `target/revival-02/facts/isolated-growth/baseline.json`.

### Open attempts and readiness

With 24 waiting tasks and a completed task, a repeat scheduler poll read no
task rows or input map. Starting the next ready task while an earlier attempt
remained uncertain selected exactly those two rows and read the map once.
Entry, reports and a further clock observation read no replacement inputs.
The test counted 25 milliseconds of active execution on a controlled clock.
These counts measure runtime requests to the storage port. Each selected
task still brings its history and the workflow still carries the work index.

The connected CLI encountered a generation conflict during the animation
workflow. A test now commits a replacement after every page transaction.
Reading the input map before the task page returns the earlier consistent
pair even when the writer wins during page assembly. The CLI journey then
completed. The control tests distinguish a damaged queued neighbor from
a damaged open clock when rejecting an invalid proposal. Only the latter
prevents charging all open attempts.

On Windows the physical 28 reader checked eleven stopped disposable stores
from physical 20, 25, 26 and 27. The copies reopened with 153 workflows and
645 receipts. Source database hashes and modification times were unchanged.
The previous binary rejected a stopped physical 28 database. Its matching
binary read the overview. The source hash and timestamp again matched.
These observations cover disposable checks only. The logs are under
`target/revival-02/indexes/`.

The Windows all-feature run passed 379 tests and doctests across persistence,
redb, runtime, control, protocol, client, CLI and capability host. Daemon
library, control-plane and storage administration passed 95 cases. Both
ordinary two-daemon cases, 57 peer service cases, remote conformance, 28
local process cases and nine connected fixture tests passed. The manual
peer longevity case was excluded. Default and all-feature API inventories
for persistence, redb, runtime, control, daemon and evidence are under
`target/public-api/02-indexes/`. The added runtime projector and storage
callback are used by offline conversion. Work index fault hooks remain
test-only. Warning-denying rustdoc passed for persistence, redb and runtime.

A third, fresh Chromium run passed all 41 connected cases with the original
timeouts. In the first run one search stayed on Loading workflows until the
15-second assertion expired. That case then passed against the same data.
The next run stopped during fixture setup. Recording 28 missing-input
explanations had advanced the generation from 34 to 62 before the test edit.
The Rust fixture now observes a complete generation across the two task
pages before submitting each change once. A unit case covers a missing
explanation and a generation change on the last page. All ten connected
fixture tests passed. See `target/revival-02/indexes/browser3.log`.

With no concurrent build or browser suite, the release fixture at
`5f0f512f` measured median times of 1,873, 2,111, 2,184, 2,026 and
2,047 microseconds over eleven short input replacements each at 1, 33,
257, 481 and 513 admissions. The batch of 32 reached 513 and the original
create replayed exactly. One waiting task retained one 2 MiB output
reservation throughout. This measures only the existing input replacement
case. See `target/revival-02/indexes/growth/baseline.json`.

### Resumable conversion and activation

On Windows, five same-destination tests covered historical formats 19, 20,
25, 26 and 27. They interrupted adoption, workflow projection, work indexing
and publication of the final markers. A committed workflow did not invoke
its projector a second time. The checks refused a changed untouched row,
an altered binding, another task generation, missing progress and changed
source files. A separate set interrupted directory creation, file copying,
journal writes, sealing and release. A retry of a partial file had to match
the original bytes. Once the source was fenced, a different destination or
database digest could not finish the handover.

The previous Windows debug daemon created a disposable physical 27
database. It retained 513
admissions and 89 receipts. The new executable prepared the guarded copy,
refused a wrong target hash, activated the selected pair and refused to
activate it again. The reopened destination reported physical and internal
28. The old database hash and modification time stayed unchanged. The source
directory gained an inspection guard. Separate adapter tests reopened the
new owner and recovered the original create and edit receipts, while changed
requests conflicted. Eleven disposable checks again preserved the source
databases. No live owner was converted.

All 152 redb cases, 97 daemon library, control-plane and maintenance cases,
both ordinary two-daemon cases and 30 repository contracts passed. The manual
peer longevity case was excluded. Logs are under `target/revival-02/indexes/`.
Default and all-feature inventories in `target/public-api/02-conversion/`
show the offline operation, report and conversion entry point in redb.
The daemon and evidence library inventories were unchanged.
These are software interruption tests on one Windows host. They do not
establish power-loss behavior, remote quiescence or a physical Linux handover.

### Guarded workflow controls

On Windows the three `durable_runtime` cases in `control_reads` counted
which rows runtime fetched for single commands. With no open attempts,
a pause, resume, continuation or finish needed no task rows. With two
uncertain attempts each command kept both clocks. A stop or dismissal
also selected its subject, at most once. The next poll charged the elapsed
time. The tests checked the complete workflow projection after the changes,
including reservations, frozen starts and a saved model response.

Stale requests, revoked access, an absent task and a conflicting reuse
of a key failed. Exact retries returned the saved decision. The runtime,
control and capability host suites passed 171 cases. The daemon control
plane passed 47, the repository contracts passed 30 and the connected CLI
journey completed. These checks cover single controls. Changes to the
graph and mixed edits still use a complete read.

### Pending executor releases

On Windows runtime requested three task rows when restarting a 24-task
workflow. One
was uncertain and two had pending releases. The executor received just
the two exact terminal dispatches, including when a short first page
forced another read. A second restart skipped confirmed releases.
The adapter also checked each terminal dispatch inside the write lock.
Faults immediately before and after acknowledgment commit tested both
possible outcomes. The task generation, receipt and frozen execution
stayed fixed. An exact repeated acknowledgment did not refund bytes twice.

Storage tests paged 201 pending releases and refused stale, transplanted
or inconsistent records. Tests interrupted conversion from physical 28
and removed the pending row or substituted a checksummed empty one.
Neither could resume. Restoring the correct row allowed activation and
one release of a stopped unentered attempt. An open entered attempt
had no release obligation.

The daemon checked 14 stopped test directories with 192 workflows and 811
receipts. Source database hashes and modification times stayed fixed.
A separate physical 28 growth fixture with 89 receipts was converted and
activated. The previous binary refused physical 29 without changing the new
database. No live owner was converted. These software tests do not establish
physical power-loss behavior or release on a different host.

The combined runtime, control, host, client, CLI, protocol, persistence
and redb suites passed 413 tests and doctests. The additional test for
the incomplete release index passed alongside the physical 28 resume
case. The daemon passed 97 library, control plane and storage administration
cases and both ordinary two-daemon cases. The manual longevity case stayed
outside this run. The connected CLI, six Chromium cases for follow-up,
pause, recovery and reconnect, and 30 repository contracts passed.

### Adding work to an accepted graph

The Windows runtime probes counted returned task rows before and after a
direct producer settled. Adding a consumer read the producer without its
ancestor. For a named output, control also read the producer to check access.
An automatic addition read the planner, another direct producer and one
open attempt. The planner also supplied a dependency and appeared just once.
The complete reader checked the saved projection after restart.

Three initial probes failed when an append read unrelated tasks. Another
probe let a missing predecessor match the next identity from a deterministic
allocator. Requiring the alias fixed the accidental connection. Tests refused
withdrawn producers, cycles and oversized rendered inputs. A restarted
allocator skipped identifiers belonging to both settled and removed tasks.
Adding required work reopened completion. Final results satisfied it again.

The blueprint, runtime, control and host suites passed 189 cases. The
daemon control plane passed 47, the repository contracts passed 30 and
the connected CLI journey completed. Eleven connected Chromium cases covered
follow-up from a fresh browser, model-authored work, correction, receipt
recovery, refusal and authoring while paused. The default and all-feature
inventories in `target/public-api/02-append/` added only the blueprint
validator. Corrections of earlier work and mixed edits still use a full
graph read.

### Workflow decisions and proposal history

On Windows the physical 30 storage cases checked exact byte charges,
interrupted closure, conflicting aliases and restoration of the previous
decision after refusal. A probe initially let a pending proposal skip
rejection and reach repair. The writer now requires the original rejection
and its repair permission. One-row integrity pages found orphaned links
and past decisions even after a later resume.

Runtime probes followed a planner that created another planner. A point
read recovered both decisions, short pages continued in order and a mixed
edit read no closed proposals. Conversion recovered a generation-four
acceptance from a generation-five observation and refused a missing staged
fact. Acknowledged executor releases stayed closed across activation.

The runtime, control, host, client, CLI, protocol, persistence and redb
suites passed 434 tests and doctests. The daemon passed 97 library, control
plane and storage administration tests plus both ordinary two-daemon
tests. The manual longevity lane was outside this run. The connected CLI,
30 repository contracts and ten Chromium cases passed. The browser cases
included a repair with dismissal that preserved a human pause and work
admitted by the daemon without a browser command.

Eighteen stopped fixtures retained their database hashes and modification
times through offline checks. The CLI activated a separate physical 29
fixture with three workflows and six receipts. The old binary refused
physical 30 without changing the new database. No live owner was converted.

### Consumer and artifact indexes

Windows tests supplied a new name to 224 consumers, including optional
slots. A page crossing the 200-row boundary still reached the last
definition. A duplicate, out-of-order or oversized page stopped the edit.
A first supply ran the policy check without clearing an independent
pause. Later changes skipped unrelated definitions and kept earlier
captures. Removing the whole reference range, losing a link next to a
cursor or replacing the marker with an older one failed the read.

A storage fixture filled the remaining allowance with two open dispatches.
An unreserved change failed. The first dispatch published a named result
and 256 terminal references without using its neighbor's reservation.
An uncertain result kept the second dispatch's lease. Staged conversion
refused a missing pin for an intermediate upload even though the same
content was still available from a later binding.

The runtime, control, host, client, CLI, protocol, persistence and redb
suites passed 455 tests and doctests. The daemon passed 97 library, control
plane and storage administration tests and both ordinary two-daemon cases.
The manual longevity lane was outside this run. The connected CLI, 17 Chromium
cases and 30 repository contracts passed. A browser replaced a shared
input and saw the earlier capture alongside the new value. The offline
checks left 20 stopped database hashes and modification times unchanged.
An activated copy had three workflows and six receipts. The physical 30
owner refused it without changing the new database. No live owner was
converted. No test exercised deletion on expiry.

### Retained invocation proofs

On Windows the settlement tests closed an entered task, replayed its
receipt and revised other work without putting the invocation back into
workflow metadata. A stale copy of the proof could not restore its output
credit. A late publication required the retained proof and available space.
Interrupted managed settlement preserved the physical hold across restart.
A guarded task read also refused an entered dispatch with no time account
even when storage had accepted the matching invocation proof.

A physical 31 conversion stopped just after committing the work index.
Removing a closed proof prevented resume. Restoring its original bytes
allowed the copy to activate. A subsequent edit preserved those bytes.
The offline check left the hashes and timestamps of 22 stopped fixtures
unchanged. A disposable activation checked three workflows and six receipts.
The earlier binary refused physical 32 without changing the new database.

The eight package suites passed 465 tests and doctests. The daemon passed
97 library, control plane and storage administration tests plus both ordinary
two-daemon cases. The manual peer longevity case was excluded. The connected
CLI, 17 Chromium cases and 30 repository contracts passed. No live owner
was converted. These interruption tests use injected faults and reopening.

### Editing existing work

On Windows the mixed edit tests rejected cycles through stopped work,
a missing historical correction origin and the loss of a producer
another task still needed. Withdrawing a revised correction could still
name an earlier withdrawn chain. Its receipt replayed after reopen.
Using an independent completed correction as an input read the consumer
and its direct producer without reading the producer's parent. Moving
a correction with descendants changed the affected failure counts.
Continue checked the limits at its position in the batch.

The step tests rejected changes to earlier tool calls or their reserved
allowance. Interruption at the next entry left the earlier sequence or
the full accepted sequence. A running task required matching directory
requests for its attempt. A physical 32 copy could not activate with
a missing claim or a writer weakened to read access. The matching claim
survived and still blocked a conflicting reader. Two writable uploads of
the same five bytes required ten pending bytes even with the content
already committed. A balance of zero, five or fifteen failed inspection.

After interruption and activation from each physical version from 26
through 32, a new input edit preserved the earlier frozen start. Reopening
kept both new bindings in order. Exact replay added no charge and a changed
request still conflicted. These tests use injected faults on disposable
stores. They do not simulate physical power loss.

The physical 33 reader checked 282 workflows and 1,019 receipts across 24
stopped fixtures. Their source hashes and timestamps stayed unchanged.
A disposable cutover checked three workflows and six receipts. The earlier
binary refused the activated copy. At `ad14a439` the nine package suites
passed 494 cases and doctests. The CLI and all 41 connected Chromium
cases passed, including a partial graph edit and receipt recovery after
navigation. Daemon checks passed 97 cases plus the two ordinary peer
journeys. The manual peer longevity case was excluded.

### Keeping a workspace through limit changes

The first runtime probes caught a new dispatch asking for a different
workspace after a change to the task limit. The corrected scheduler kept
both a new workspace and a smaller earlier workspace through two starts,
publication, exact replay and restart. A conflicting open start or broken
account prevented selection. An edit that needed more slots than remained
in the earlier workspace left the workflow and receipts unchanged.

A five-byte pending upload with two bytes written occupied one record and
all five bytes until abort. A task used its own reservation once. A second
publication could not take a record still promised to outstanding work.
New invocation outputs without a ceiling failed. A writable publication
from an older owner resumed at its saved offset. Changing the original
request conflicted. Aborting released the remaining pending bytes.

The Windows package run passed 507 cases and doctests, including seven
host materialization cases. The CLI and all 41 connected Chromium cases
passed. Inspection of the same 24 stopped stores left the sources unchanged.
Both default and all-feature API comparisons under `target/public-api/02-budget/`
show the required workflow budget read and its redb implementation. The
runtime API surface was unchanged. The earlier edit check added
`validate_task_edits` in blueprint.

The daemon passed 97 cases plus the two ordinary peer journeys.
The 28 local process cases, 57 peer service cases, model and remote
adapter conformance, ten fixture tests and 30 repository contracts passed.
The manual peer longevity case was excluded. Formatting, workspace
compilation, strict targeted Clippy and warning-denying rustdoc passed.
The workspace check still reported five Windows warnings in managed Linux.

The Windows release exercise at `7fc50cb0` used one paused workflow
and eleven loopback requests of each kind per observation. Times are
medians in microseconds except for the single process restart at each size.

| Admitted | Input edit | Waiting task | First page | Pages | Restart to ready |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 2,072 | 936 | 996 | 1 | 524,787 |
| 33 | 1,984 | 1,014 | 1,999 | 1 | 508,846 |
| 257 | 2,410 | 1,003 | 2,615 | 6 | 511,399 |
| 481 | 2,235 | 1,007 | 2,536 | 10 | 513,865 |
| 513 | 2,312 | 1,055 | 2,682 | 11 | 527,232 |

All five observations kept a single 2,097,152-byte output reservation.
The batch of 32 at 481 succeeded and the original create receipt replayed.
Task rows grew from 1,213 to 651,965 bytes. The runtime document grew
from 1,810 to 1,812 bytes, excluding the separate work index. Receipts
grew from 13 to 89. These timings describe this fixture on this machine.
They do not measure scheduling under contention or physical write volume.
Raw observations are in `target/revival-02/indexes/budget-growth/baseline.json`.

### Independent workflow renewal

The Windows checks at `4536f39f` covered protocol 3.10, workflow document
7 and physical 34. Four stopped physical 33 fixtures contained 39 workflows
and 166 receipts. Checking their copies left the source hashes and timestamps
unchanged. Conversion tests interrupted the copy, resumed it and rejected
changed headers. No live owner was migrated.

In Chrome an independent reviewer opened a paused workflow on the controlled
fixture. Approval stayed disabled with an empty request and with eight task
admissions but no reason. The receipt showed 256 plus eight approved, one
spent and 263 remaining. The pause survived a daemon restart. The reviewer
had no edit or resume controls. The CLI and control-plane tests also exercised
replay and a change of grant. The browser suite caught a missing pause
question and a delayed response that could close the selected inspector.
All 42 Chromium cases passed on a new fixture after repair. The web checks
included 116 unit tests, type checking, lint and a production build.

The combined package run passed 545 tests and doctests. After the permission
changes the affected packages passed 250 cases, the daemon passed 101 with
manual peer longevity excluded, the connected fixture passed ten and repository
contracts passed 30. Formatting, workspace compilation, targeted strict Clippy,
rustdoc and public API inspection covered the changed interfaces. Five Windows
warnings remained in managed Linux. These checks cover spending approval only.
They do not establish prospective grant changes, idle scheduling or expiry.
Raw output is under `target/revival-03/`.

### Growing past the initial allowance

The Windows release run at `b6553f40` used the same paused workflow
through two approvals of 2,048 additional admissions. It tried one
addition beyond each approved total of 4,096, 6,144 and 8,192. All three
failed without changing the generation or leaving a receipt. The original
creation and both approvals replayed exactly after restart. A changed
title or reason conflicted. Each observation walked every public page and
confirmed one waiting task and one 2,097,152-byte output reservation.

Times are median microseconds across eleven loopback requests of each
kind. The last column is one process restart including the readiness poll.

| Admitted | Input edit | Waiting task | First page | Pages | Restart to ready |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 1,876 | 1,005 | 1,592 | 1 | 510,495 |
| 33 | 2,361 | 1,028 | 3,076 | 1 | 513,103 |
| 257 | 2,031 | 1,078 | 3,655 | 6 | 510,480 |
| 481 | 2,038 | 1,133 | 3,755 | 10 | 512,980 |
| 513 | 2,140 | 1,133 | 3,420 | 11 | 513,880 |
| 4,096 | 2,210 | 1,023 | 2,951 | 82 | 516,215 |
| 8,192 | 2,449 | 1,174 | 3,269 | 164 | 523,893 |

The work index grew from 318 to 321 bytes and the workflow document
from 1,897 to 1,902 bytes. Retained task rows reached 10,419,493 bytes.
The 593 receipts took 15,620,136 bytes. The raw repetitions are under
`target/revival-03/growth34/baseline.json`. This workload withdrew the
added tasks before start. It measures neither physical writes nor
scheduling delay under load.

The targeted runtime and redb suites passed 146 and 198 cases. A revoked
redispatch previously left cleanup until restart. The regression observed
no release on the next scheduling turn before repair and one afterward.
The tests also cover the live proposal and pending release limits,
refusal at capacity and cleanup after reopening. Workspace compilation,
formatting, targeted strict Clippy and 30 repository contracts passed.
Public API review found the shared persistence row limit in both feature
sets and no other change since the renewal checks.

### Indexed stop delivery

At `728239da` the Windows runtime suite passed 148 tests and the effect
worker passed nine. With 200 earlier settled tasks, the runtime fetched
only the later stop candidate. In a separate race a worker settled the
199th candidate between reads. The stale 200th lookup used the last
position. The next poll delivered the remaining requests without repeating
the settled stop. Acknowledged stops did not take delivery slots. The
worker still checked the frozen attempt before requesting cancellation.

Formatting, workspace compilation, targeted strict Clippy and rustdoc
and 30 repository contracts passed. The 63 blueprint, authority,
persistence and control cases and ten connected fixture cases also
passed. This removes paging over retained task rows from stop discovery.
The host still polls workflow headers.

### Binding a new owner grant

On Windows, the connected CLI and all 43 Chromium cases passed against
disposable daemons. A separate reviewer could bind the issued revision
through the public command while leaving a paused workflow paused. The
revision above JavaScript's safe integer range crossed the browser boundary
as exact decimal text. These checks use controlled executors.

Three authority tests, 15 model admission tests, 318 storage and runtime
tests, 37 blueprint, protocol and client checks, 32 CLI automation tests, 102 daemon
tests and 11 connected fixture tests passed. A change of grant blocked
automatic admission and repair of replies from the previous grant. The
manual peer longevity case was excluded. The web check, lint, 120 unit
tests and production build passed. Both feature sets of the affected
public interfaces were reviewed. Formatting, workspace checking, focused
Clippy and rustdoc and all 30 repository contracts passed. The Windows
workspace check still emitted five managed Linux warnings.

### Indexed workflow wakes

Physical 35 publishes scheduled work, deadlines, cancellation, assessment,
cleanup and recovery with each workflow change. On Windows, the bounded
worker tests used one occupied execution slot and a 60-second maintenance
interval. A deadline still requested a stop. A late ambiguous provider
response kept the slot occupied. In a separate run, normal settlement woke
a waiting neighbor before maintenance. With independent serving workers
stopped, the occupied-slot test observed no clock samples during a 250 ms
quiet interval. The short interval does not measure long-term CPU usage.

An intentionally moved wake first made pending work disappear from an
empty page. Ordered links now reject a missing boundary and a missing
interior key. All nine wake storage tests passed. Runtime tests covered
oldest eligible work, rotation with one free slot, early retry on release,
contention expiry during preparation, simultaneous clocks, restart and
a pending stop beyond 200 unrelated workflows.

Checks on disposable copies of four stopped physical 34 stores counted
38 workflows and 672 receipts. These included the renewed 8,192-task
workflow and a workflow with a changed grant. Each source database retained
its hash and last-write time. The converter also resumed after interruption
and replayed existing receipts before and after new work.

The ten-package run passed 579 tests and documentation examples. The
daemon run passed 105 tests and excluded manual peer longevity. All 43
Chromium cases passed on fresh fixtures. The focused run was repeated for
the oldest inline workflow projection after keeping wake times absent until
the converter builds its first guarded index. Workspace checking, formatting,
focused Clippy, strict rustdoc and all 30 repository contracts passed. The
known Windows managed Linux warnings remained. The public interface review
covered default and all-feature consumers. The full gate is still due in 10.

### Paged dependency updates and reserved controls

On Windows, physical 36 tests stopped or revised consumers while their
producers had unread pages. A join rotated across producers, survived
a pause, an input change and restart, and resumed with a fresh generation
check. A stale page could neither hide a stop nor turn failure into
success. These cases measure the continuation and its candidates. They
do not establish a total read bound including auxiliary inputs and context.

Two early failures at exact history capacity exposed growth in timestamps
and generation numbers. The final runs covered a long escaped diagnostic,
a waiting neighbor, repeated retries of the same dispatch, a deadline,
stop acknowledgment and a later terminal report. Exact receipt limits
allowed a standalone dismissal after a lost reply. A mixed submission
could not borrow the released slot. The owner checks also refused duplicate
claims, cross-workflow substitutions and a receipt one byte over its reserve.

Offline checks of eleven stopped stores verified 206 workflows and 1,040
receipts, including the renewed 8,192-task workflow. Source database hashes
and last-write times remained unchanged. Conversion tests also changed
the reserved balance between checkpoints and observed refusal on restart.

The ten-package run passed 597 tests and documentation examples. The
daemon run passed 105 cases and excluded manual peer longevity.
All 43 Chromium cases passed against a fresh controlled fixture.
Workspace checking, formatting, strict Clippy for affected packages,
strict rustdoc and all 30 repository contracts passed. The API review compared
default and all-feature consumers. The known Windows managed Linux warnings
remained. This is focused evidence for 03. The full gate is due in 10.

### Bounded selection across workflows

On Windows one scheduling turn shared 200 selection rows and 516 MiB
across snapshots, supplied values, joins, fan-out and planner context.
A 256-source join used several turns and its neighbor still ran. A
replacement input invalidated the interrupted read. Restart rebuilt the
selection from the durable wake. Tests also covered a resource release
during an ordinary read and an interrupted early retry with two busy
workflows. The second case checks that finishing the read cannot grant
another early retry.

The adapter tests damaged a snapshot, a header, an input, a task,
an immutable fact, an invocation proof and a native path claim without
changing their lengths. With one byte missing the lookup yielded.
With enough allowance the same lookup reported corruption. The byte
charge covers encoded values and conservative restoration space. It
does not measure process memory, physical disk reads or work outside
selection.

The combined run passed 607 package tests and documentation examples,
105 daemon tests and 12 connected fixture tests. It excluded manual peer
longevity. All 43 Chromium cases passed on a new fixture. Formatting, workspace checking, focused strict Clippy, strict
rustdoc and 30 repository contracts passed. The two API inventories
showed the shared budget and read outcomes, four required storage
methods and their redb implementations. The existing managed Linux
warnings on Windows remain.

### Active work during growth

On Windows, revision `2dd05caa` ran `connected-tasks baseline --active`
with the release daemon and redb on a Core i9-13905H using Rust 1.95.0
for x86_64-pc-windows-msvc. The controlled model received 501 input bytes
and returned a 450-byte answer for each timing probe. The first request
supplied the prior text. Later requests selected the preceding publication.
The [driver](../../tools/evidence/src/bin/connected-tasks/growth/active.rs)
kept raw samples in the private `target/revival-03/active-release1/active.json`.

Each group after creation measures the four additions ending at that
count. Median and maximum use the daemon's millisecond timestamps from
admission to start. Recovery includes process launch and the readiness
poll. The inventory reads ran separately with the daemon stopped.

| Admissions | Samples | Median / maximum ms | Recovery ms | Work index bytes | History bytes | Receipts | Receipt bytes | redb file bytes |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 1 | 14 / 14 | 541 | 148 | 26,126 | 2 | 7,362 | 3,686,400 |
| 5 | 4 | 16 / 21 | 533 | 148 | 101,737 | 7 | 23,447 | 4,210,688 |
| 257 | 4 | 16 / 17 | 536 | 233 | 719,239 | 35 | 670,427 | 5,533,696 |
| 481 | 4 | 4 / 5 | 513 | 233 | 1,213,760 | 57 | 1,244,344 | 10,530,816 |
| 4,096 | 4 | 4 / 4 | 511 | 234 | 7,869,732 | 291 | 10,336,806 | 40,513,536 |
| 8,192 | 4 | 4 / 5 | 510 | 234 | 15,401,205 | 557 | 20,639,804 | 80,490,496 |

A waiting consumer pinned a previous answer through withdrawals and
restart at 253, 477, 4,092 and 8,188 admissions. Each time it occupied
1,140 bytes of task JSON and held one 2 MiB output reservation. The
workflow generation stayed fixed during four client-idle gaps of at
least two seconds. The input waits are outside the latency samples.

The run ended with 8,162 withdrawals, 26 controlled model calls and four
process entries. The original process and first correction failed.
Adopting the failed correction left no receipt. Two successful processes
overlapped for 5,076 ms. Total charged time matched the sum of all
entered intervals at 14,045 ms. Refusals at 4,096 and 6,144 preceded
independent renewals. The final refusal at 8,192 preserved original
replay and a changed request conflicted.

These small samples describe this run only. The observations precede
rolling collection and do not measure internal idle wakeups or bytes
read and rewritten by each transition.

### Shared limits on active work

On December 21, Windows checks of physical 37 charged two workflows
against the same row, edge, check, reservation and byte limits. Each
one-unit shortage refused the competing creation without a receipt.
An unchanged request succeeded after release. Lowering the limits across
restart preserved exact replay, rejected changed reuse and allowed
settlement. The executor's reservation remained charged until its
specific acknowledgement. A repeated acknowledgement charged nothing.
A separately replaced aggregate failed the integrity check.

The ten focused packages passed 621 tests and their doctests. The daemon
passed 109 tests including configuration, storage administration and
ordinary two-daemon cases. The manual peer longevity case was excluded.
Workspace checking, formatting, focused Clippy and rustdoc, 30 repository
contracts and patch checks passed. The review of default and all-feature
APIs covered the required load at upgrade, conversion callbacks, host
configuration and the storage limit accessors.

Offline checks of 13 stopped stores from physical 28 through 36 counted
281 workflows and 1,756 receipts. Both 8,192-admission exercises were
included. Each source database retained its SHA-256 digest and last
write time. These checks used scratch destinations. They did not activate
an existing installation or establish rolling collection.

### Inspecting capacity and waits

On Windows on December 21 the control 3.12 checks included overlapping
waits across 51 tasks, a paused owner, a separate renewal actor and a
withdrawn health operation or resource scope. A workflow reader could
inspect the whole window from one page. Only the operator with both
health permissions received shared balances. The tests also rejected
stale pending-release counts and unsafe numeric projections.

In a fresh private Chrome window I tried an empty credential. The form
identified the missing value and kept the daemon address. After connecting
to the disposable fixture, opening daemon settings and expanding **Daemon
capacity** took two actions. One more refreshed the totals and displayed
confirmation. From the two-task workflow I opened **Workflow**, then
**Capacity & waits**. One task was live, one had completed and the
workflow was paused. The shared and workflow samples each showed two
active rows, one reservation and 3,100,111 active bytes. After restarting
the fixture daemon the connection recovered with the panel open, the
pause intact and the same 2 MiB promised output. This was an agent check.

The ten focused packages passed 627 tests and doctests. The daemon
passed 114 tests, excluding manual peer longevity. Twelve connected
fixture tests and the live CLI check passed. The review of default
and all-feature APIs covered the guarded read, storage and runtime
projections and public client contracts. Formatting, workspace checking,
focused Clippy, rustdoc, 30 repository contracts and patch checks passed.
The web type check, lint, production build and 128 unit tests passed.
A connected test first compared the Windows runner's digit separators
with Chromium's. It now formats the expected limits in the browser.
A separate client timed out in discovery during concurrent package
tests. All 44 Chromium cases passed on the next fresh fixture.

### Closed corrective roots

Physical 38 keeps each closed corrective root's count outside the active
work index. On Windows on December 21 a runtime test closed 64 independent
failures. Reopening one chain selected its stored count. A missing proof
refused the edit. The control test submitted 17 unsuccessful attempts
across 16 roots. It checked the failure limit after restart, an atomic
refusal, stopping, exact replay, changed reuse and withdrawal of access.
Storage tests covered zero counts, interrupted writes, stale restoration
and closing a maximum-length root at saturation.

Two schema tests initially treated the current version as a future
one. After correcting the test ranges, the two affected suites passed
33 tests. Together with the other focused packages the run covered
639 passing tests and doctests. The daemon passed 114 tests, excluding
manual peer longevity. The live CLI check, workspace check, formatting,
focused Clippy, rustdoc, 30 repository contracts and patch checks passed.
The default and all-feature API review covered the guarded count read,
changed roots on commit and the inventory supplied on conversion.

The final debug daemon inspected 16 stopped stores from physical 28
through 37, including both 8,192-admission exercises. The reports covered
322 workflows and 1,843 receipts. All source SHA-256 digests and last
write times matched after inspection. These checks used private scratch
destinations. No installation was activated.

### Raising shared storage limits

Windows checks at `da87196f` on December 21 covered physical 39 and
Control 3.13.
Sixteen paused workflows provided enough pressure to reach the shared
history limit before any one workflow exhausted its own document space.
A refused batch left no receipt. Increasing storage let the same batch
through without resuming work or renewing the allowance. Another test
lost the approval reply, renamed the daemon, restarted and recovered the
same result. Storage tests also moved an old lookup key without changing
the row count. The missing key could not be reused.

A full window can promise 8 GiB of output before reserving any space
for task records. The full-width release test caught an initial maximum
that left no room for those records. It passed under a 16 GiB maximum
with the ordinary 1 GiB default unchanged. The CLI refused positional
amounts instead of rewriting them as a named approval. Direct Chrome
testing on the earlier maximum rejected an extra byte above the offered
limit and disabled review without a reason. The manager saw settings
without workflow navigation. A 1 MiB increase survived restart. Refresh
reported a new history ceiling of 1,074,790,400 bytes.

The connected suite found that a refresh collapsed the open section
for an observer. The repaired build passed 45 Chromium cases on a new
fixture, including recovery of a lost approval without resubmission or
workflow discovery. Type and lint checks, 139 web unit cases and the
production build passed. The ten focused Rust packages passed 657 tests
and doctests. The daemon passed 120 cases with manual peer longevity
excluded. The connected CLI, 12 fixture tests, format, workspace check,
focused Clippy, strict rustdoc, 30 repository contracts and patch checks
passed. API review covered the storage port and receipt, scoped operation,
configuration, client methods and session fields in both feature sets.

The rebuilt daemon inspected 17 stopped stores from physical 28 through
38. All 325 workflows and 1,849 command receipts passed. The source
database hashes and modification times were unchanged. Inspection used
private scratch and did not activate an installation.

### Guarding one settled task

The Windows checks for physical 40 at `a3035987` covered a single
replacement under the store writer. Removing a leaf released its
predecessor only after the remaining consumers let go. A stale selection,
altered spending, earlier cutoff, unconfirmed cleanup, missing link or
unreported publication prevented replacement. After a lost commit reply,
reopening showed one complete inventory. Retrying cleanup still required
the original dispatch. A frozen neighbor executed with its original input
after a replacement and restart. Replay and changed-request conflicts
survived expiry. The daemon did not schedule collection.

The rebuilt daemon inspected 20 stopped stores from physical 28 through
39 with 366 workflows and 1,936 command receipts. All source database
hashes and modification times stayed unchanged. Separate conversion tests
checked interrupted adoption, existing storage approvals and the disabled
period on the new copy. No live store was converted.

Ten focused packages passed 678 tests and doctests. The daemon passed
122 cases, with manual peer longevity excluded. The connected CLI and
12 fixture tests passed. Direct Chrome refused a missing credential and
showed the same protected totals after restarting Studio A. After moving
the input binding helper to the existing rebinding module, the runtime and
control rerun passed 218 cases. Format, workspace check, focused Clippy,
strict rustdoc, 30 repository contracts and patch checks passed. Both API
inventories exposed the new expiry port, counts and runtime operation
without changing the public daemon or control surface. Logs are under
`target/revival-03/expire-*` and `check40-*`.

### Rolling collection under load

Three release runs at `3d223cfa` used the
[active driver](../../tools/evidence/src/bin/connected-tasks/growth/active.rs),
production daemon, loopback clients and redb on Windows 11 10.0.26300,
Core i9-13905H, 20 logical processors, Rust 1.95.0 x86_64 MSVC.
The private `target/revival-03/cycles-verified/build.txt` records the build
and binary hashes. Each of `cycles-b`, `cycles-c` and `cycles-d` beside it
has its own `active.json`, checkpoints and `workflow-cost.json`.
The [01 measurements](#snapshot-growth-with-one-outstanding-obligation)
remain separate. They used a paused workflow without starts.

Each repetition kept one workflow through both renewals and four
collection cycles. The controlled model received 501 input bytes and
returned 450 answer bytes per timing probe. Times below are milliseconds.
Delay runs from admission to start for immediately ready tasks. The
first row uses creation. Later rows use four additions per run. The two
delay values are the pooled median by nearest rank and the longest wait.
Recovery includes launch and polling for authenticated readiness. Other
ranges show the observed minimum and maximum across runs. Logical history
and receipts exclude their separate reservations.

| Admissions | Retained | Samples | Delay median / max | Recovery | Work index bytes | History bytes | Receipts | Receipt bytes | redb file bytes |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 1 | 3 | 3 / 4 | 509–554 | 165 | 27,080 | 2 | 7,362 | 3,686,400 |
| 5 | 5 | 12 | 4 / 5 | 515–543 | 165 | 104,132 | 7 | 23,431–23,487 | 4,210,688–4,476,928 |
| 257 | 15 | 12 | 4 / 5 | 508–538 | 202 | 497,862–497,864 | 37 | 671,430–672,406 | 5,533,696–6,197,248 |
| 481 | 20 | 12 | 4 / 6 | 511–537 | 202 | 788,769–788,771 | 61 | 1,246,816–1,247,514 | 9,027,584–10,530,816 |
| 4,096 | 25 | 12 | 4 / 5 | 518–554 | 204 | 4,063,961–4,063,963 | 297 | 10,334,345–10,348,295 | 40,513,536–68,464,640 |
| 8,192 | 30 | 12 | 4 / 6 | 507–552 | 204 | 7,763,998–7,764,000 | 565 | 20,634,270–20,658,520 | 80,490,496–102,428,672 |

The table below gives the maximum for each measure in the trace interval
ending at each checkpoint. The maxima can come from different transitions.
[File counters](../../adapters/redb-store/src/store/traffic.rs) include all
redb transfers since the previous workflow commit, including concurrent
reads and other store traffic. Cache hits, file resizing, sync and separate
artifact files contribute no bytes. These observations cannot isolate a
single command's physical disk traffic.

| Admissions | Selected rows | Selection bytes | Changed task rows | Bytes read | Bytes written |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 4 | 8,753 | 1 | 0 | 1,342,528 |
| 5 | 5 | 41,507 | 1 | 217,088 | 1,636,224 |
| 257 | 5 | 41,321 | 1 | 487,424 | 2,149,056 |
| 481 | 5 | 41,325 | 1 | 712,704 | 2,250,816 |
| 4,096 | 5 | 41,344 | 1 | 974,848 | 2,195,648 |
| 8,192 | 5 | 41,348 | 1 | 1,175,552 | 2,191,872 |

Across all phases, including withdrawals and receipt pressure, selection
peaked at 7 rows and 44,800 bytes within 200 rows and 516 MiB.
A commit changed at most 32 task rows. Peak transfers were
8,499,200–8,511,488 bytes read and 5,466,304–5,487,104 written.
The [bounded selection tests](#bounded-selection-across-workflows) cover
read limits and continuations. The samples alone cannot prove complexity.

#### Space returned to the workflow

Each cycle kept a consumer pinned to earlier evidence during a pause.
A separate operator previewed and approved one second, then restored
30 days. The first collection stopped after 11–17 of 242 withdrawals.
Restart finished the same set. All four cycles checked exact identities,
earlier receipts and changed-request conflicts. The history columns below
include reserved space. Protected detail comes from a complete preview
after each cycle. Eligible detail bytes in the original partial sample
would overstate savings for those rows because compact records survive.

| Admissions | Expired this cycle | History before | History after | Protected detail bytes | Protected history bytes | Collection ms |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 253 | 242 | 5,516,166–5,516,168 | 5,201,729–5,201,731 | 150,686–150,688 | 4,779,894 | 729–780 |
| 477 | 219 | 5,791,098–5,791,100 | 5,506,397–5,506,399 | 227,911–227,913 | 4,779,893 | 570–682 |
| 4,092 | 3,610 | 13,484,766–13,484,768 | 8,795,334–8,795,336 | 305,136–305,138 | 4,779,886 | 9,211–9,375 |
| 8,188 | 4,091 | 17,827,444–17,827,446 | 12,509,142–12,509,144 | 382,372–382,374 | 4,779,884 | 10,123–11,242 |

The host carried two active rows, one edge, five checks,
4,153,971 active bytes and one 2 MiB output reservation. Each
completed workflow kept 30 entered tasks, including two failed processes,
and 8,162 compact records. The failed correction could not be adopted.
The successful correction and its neighbor overlapped for 5,032–5,045 ms.
The sum of entered intervals matched the charged 13,251–13,385 ms.
Independent artifact publications stayed readable. These runs released
withdrawn task detail. They establish neither artifact deletion nor
physical file shrinkage.

In twelve separate client-idle gaps of 2,002–2,012 ms, the owner woke
33–69 times per gap including 4–19 timer returns. Host maintenance
was configured for 100 ms. There were no workflow turns,
selections or commits during these gaps. The waiting consumer's delay until an
input arrived is outside the timing table. When two processes held the
available resource, an unrelated ready neighbor started in 3–4 ms.
Cancellation kept 288–303 ms of charges, released the worker and let the
waiting process complete.

At 268,434,067–268,435,357 of 268,435,456 receipt bytes charged including protected
space, a mixed edit failed. A standalone reserved stop succeeded.
An underfunded increase failed before an independent operator added
65,536 bytes while protecting its successor. The refused edit then
succeeded. Replay after restart retained the original decision and
changed reuse conflicted. These results describe local runs with
controlled executors. The machine was shared with offline verification.

### Retention decisions and recovery

The [reader race](../../adapters/redb-store/tests/task_workflows/retention.rs)
held the writer just before commit. An overlapping reader saw intact detail
and no compact record. Old reads and a stale dependency failed afterward.
A fresh read verified the compact digest and cutoff. Separate fault tests
interrupted publication on each side of commit. Full evidence stayed
protected when a compact record could not fit. The next workflow stayed due.
Clock rollback delayed expiry. Missing queue positions or altered
references blocked collection.
The release interruption was a graceful stop between turns. These checks
do not establish power-loss durability.

The physical 41 offline reader inspected 23 stopped sources through
physical 40 with 376 workflows and 2,637 receipts. The 720,121,856-byte
pressure fixture took more than 25 minutes in a debug build before
interruption. A release inspection in fresh scratch space completed
and verified its six workflows and 693 receipts. The database hash and
modification time matched before and after each successful inspection.
Converted stores start with collection off. No live store was migrated.

Control 3.14 tests checked independent permission, both resource scopes,
explicit null, stale previews, restart and credential changes. In direct
Chrome on Studio A a zero-day period blocked preview. A missing reason
blocked approval. After approving 31 days and restarting, a fresh preview
matched the policy and still protected two tasks. The CLI restored 30 days
and recovered the exact approval after another restart. Changing the reason
conflicted. All 46 connected Chromium cases passed, including lost-response
recovery. After hardening the wire reader, all four affected browser
checks passed again. The web checks passed lint, Svelte diagnostics,
146 unit tests and the production build. These checks used a local desktop browser.

Ten focused packages passed 711 tests and doctests. After the final
protocol and size checks, five affected packages passed 319 cases,
including explicit null decoding and redacted diagnostics. The daemon
passed 131 cases with manual peer longevity excluded. The connected
CLI and 16 fixture tests passed. Formatting, workspace check, focused
Clippy, strict rustdoc and 30 repository contracts passed. Default and
all-feature inventories under `target/public-api/03-retention` covered
eight packages. The new operation and preset, storage and runtime ports,
client methods and wire fields require coordinated upgrades. Logs are
under `target/revival-03/` with prefixes `check41-`, `check41release-`,
`period-`, `final-` and `review-`. The debug build used a separate output directory after
Windows locked the executable inspecting an older store. The browser
retry waited for the private fixture configuration after a startup race.
The full sprint gate and combined journey remain open.

### Manual steering and paired delivery

On Windows through `b291d3f8`, a returning operator used the production web
build against disposable loopback daemons and the
[comparison fixture](../../tools/evidence/README.md). An authenticated read
of an empty page took 2.204, 1.763 and 3.594 ms after 29.756 ms of setup.
Those samples ended at the daemon client. The reviewer challenged using
them to explain when a second client displayed an edit. From the paused
workflow the operator enrolled at generation 16, cited the review and kept
only the independent clock calibration on redirect at 17.

Two Rust terminal clients each retrieved the same pause receipt and observed
generation 7 on each of two installations. The populated installation also
held 16 completed workflows. Values below are microseconds from the start
of each capture on a shared monotonic clock. The acceptance interval spans
the request and reply. Direct read is a duration.

| Store | Acceptance midpoint and bound | Direct read | First and second notification | First and second terminal flush |
| --- | ---: | ---: | ---: | ---: |
| Fresh | 39,762 ± 3,184 | 6,739 | 2,040,489 and 2,035,788 | 2,052,041 and 2,050,600 |
| Populated | 52,167 ± 3,509 | 8,956 | 2,034,081 and 2,053,111 | 2,048,455 and 2,062,013 |

Most of the observed interval preceded notification. One local pair per
store leaves the cause, browser paint time and latency distribution open.
The CLI submitted both captured files and the configured Rust verifier.
The browser refused the calibration report as a verifier and preserved the
draft. The operator selected the comparison instead, amended the requirement
at 19 and resumed at 20. After reconnecting, the operator saw the redirect
and six results. Early finish failed. The operator opened both traces and
the positive verdict, attested at 47 and finished at 48. A separate CLI run
reopened at 48 with the approval and charge intact. Exact finish replay and
lookup of the original creation survived the eight-entry recent window.
These controlled runs used the owner role without a live provider.

The all-feature Windows suites covered blueprint, authority, Control,
protocol and client, CLI automation, runtime dispatch, worker queues,
daemon reads and redb storage. Tests ordered redirects on either side of
freeze, step entry, approval and conflicting edits. Fresh removal plus
finish, input replacement, changed grants, hidden writers, unreadable
results and mixed trace pairs failed. A worker test exposed an in-flight
cancellation disappearing between wake lookup and deduplication. Retaining
that identity across the lookup passed the repeated test. Offline inspection
of a stopped physical 41 fixture checked one workflow and both receipts.
The source database digest stayed unchanged.

Web checks included type checking, lint, 176 unit tests, production build,
47 connected Chromium cases and the separate paired comparison case.
The bounded preview change was followed by another unit run, build and
connected comparison. Default and all-feature public API inventories covered
authority, blueprint, persistence, runtime, redb, capability host, Control,
protocol, Rust client and daemon. Production feature resolution excluded
evidence helpers. Workspace checks reported Windows managed Linux warnings
and TypeScript export warnings about serde attributes. Wire refusal tests
used the Rust readers. Raw logs are under `target/revival-04/`. The full
gate and combined return journey remain assigned to 10.

### Late peer measurement

On Windows, `a070883a` passed the focused runtime, persistence, redb, host,
peer protocol and HTTP suites. In `durable_runtime` a redirect invalidated
a pending operator decision. The old task spent its full 100 ms allowance
and retained the writer claim through three inconclusive observations.
Another writer hit contention using the same synthetic native identity.
After proof, the original uncertainty remained readable, the claim was
available and the new direction had no inherited success. Foreign and
contradictory proofs could neither replace the result nor release a
disputed operation. A late successful planner terminal without an earlier
local response still produced a review hold with automatic repair disabled.

In `two_daemon_peer` the origin stopped after the receiver accepted a
measurement but before the reply arrived. Tests recovered hot and archived
success, preserved a changed digest as a dispute, and closed the account
without a usable result when content was missing. Independent calibration
ran while the measurement was outstanding. The concurrent real-directory
writer case is Unix-only. The HTTP tests also kept archived uncertainty,
a racing miss and a cancellation acknowledgement distinct from proof.
The small stopped format 42 comparison store passed offline inspection
of one workflow and nine receipts with its source digest unchanged.

An agent used the production web build in a fresh in-app browser against the
disposable loopback reviewer. After opening the workflow and task, the agent
expanded **Original operation**. It showed all 19 generation digits,
the expired deadline and three automatic attempts. **Check original
peer request** showed a waiting message, then success beside the earlier
uncertainty. **Read result** offered the named binary output. All 35
downloaded bytes matched the independent append. The Rust fixture checked
one submission, four observations including that manual check, one external
entry, and the same result after another restart. This was an agent check
on one Windows machine.

The workspace check, repository contracts, daemon control plane, authority,
control, protocol, Rust client and CLI suites passed. Web checks,
lint, 188 unit tests, the production build and 47 connected Chromium
cases passed. The browser check preceded a change to planner review
bookkeeping and private Rust representation. The shared lookup path was
retested in the two-daemon suite.

Reviewed both feature inventories and warning-denying rustdoc for
authority, persistence, runtime, control, control protocol and client,
capability host, peer HTTP, redb and daemon. The reporting traits convey
the binding, runtime issues the lookup, and only the daemon accepts a
client observation request. The product daemon and CLI trees excluded
test helpers. Clippy passed for the affected targets. A broader Windows
probe still found unused receivers in the process adapter and warnings
in managed Linux. This does not establish the full gate.

### Unattended assessment and return

On Windows, `e8b2a6e3` passed the [connected assessment cases](../../tools/evidence/README.md#leave-an-assessment-unattended)
against two disposable daemons. Two separately authenticated terminal clients
observed the same edit. A controlled Rust provider challenged the inference
that a 40.7 second total measured daemon reads. The submitting client had
already disconnected. Without a redirect, the daemon admitted one comparison
of session setup and a direct read. It used two review rounds and returned
a question. With a redirect, another client changed the objective while
the provider held its first proposal. The CLI and JSON showed a conflict
at generation 21, a single client trace at 30 and a question at 45. The
fixture checked the trace against the stored alias and receipt. The two
runs made four and five provider calls respectively.

In a direct return to the production web build, an agent connected with a
fresh profile, found the delay investigation and opened **Review direction**.
The reason for the redirect, old conflict and trace were visible. The trace
showed 52,310 and 30,789 µs from invalidation to refresh for two terminals
observing generation 7. The outstanding question asked for the first visible
browser frame for that edit. These intervals establish neither paint time
nor cause. The controlled replies do not evaluate model quality.

The connected Chromium checks repeated both returns after the UI separated
answer text from response details. Reading the evidence sent no edits. A
refused round limit preserved the draft and a higher limit previewed the
original spending. The manual redirect and all 47 ordinary browser cases
passed. The separate `connected-tasks check` recovered three accepted batches
across restart with no client continuation. Its reviewer used the failed
result and its correction to identify a blocked consumer without seeing
the consumer's definition. On Windows this exercised the configured Cargo
process. Native file access still needs Linux qualification.

The 37 model admission cases covered lost commit replies, changed authority, stale
proposals, equivalent operations, linked correction, unrelated work and a
stalled check after restart. All 188 durable runtime cases passed, including
four model fault cases. Authority, task control, persistence, redb, host,
model contracts and mock endpoints, daemon, protocol, Rust client and CLI
suites passed. The storage tests checked earlier planners at conversion,
including replies arriving later. Web checks, lint, 195 unit tests and
the production build passed.

Workspace checks, affected Clippy targets, repository contracts and
warning-denying rustdoc passed. Default and all-feature API review covered
authority, blueprint, persistence, redb, runtime, control, protocol, client,
host and daemon. The product feature trees excluded fault injection,
test helpers and web code generation. The process and managed adapter
findings on Windows still need follow-up.

## First workflow and result

On December 15 the Linux checkout still included the earlier cleanup based on `bf7f74d0`.
The real CLI submitted `apps/cli/Cargo.toml` to a fresh connected-task fixture's controlled
model. A separate `workflow result WORKFLOW` invocation displayed the 1,110 answer bytes.
The JSON response retained the combined preview and artifact IDs. `workflow follow-up` then
submitted another task on the same workflow. Its receipt matched a separate receipt lookup.
The completed task's frozen input identified the first task's `final_text` artifact. The new
definition had no tools, paths or proposal policy. After this addition, omitting the task ID
refused the ambiguous result read. The explicit read succeeded. Observations are private under
`target/continue-cli/`.

The CLI suite passed 48 cases, including recovery guidance on an uncertain follow-up and
refusals for changed executors, partial pages, failed producers and restricted results.
Frontend type checks, lint, production build and 94 unit cases passed. Intermediate browser
runs exposed a timeline test trying to click behind the new reader, an interrupted fixture
and a stale-edit refresh exceeding its assertion timeout. The timeline check now returns to the
canvas before inspecting execution. The final Chromium run passed all 37 cases in one run
(`target/continue-browser.log`, 11.9 minutes). This included a fresh browser reading a retained
result, an explicit model follow-up using `final_text`, scoped access refusals and the stale-edit
case. The latter took 40.7 seconds including setup and interaction with both clients. The cause
of the earlier delay remains open. Desktop and phone samples are under `target/continue-preview/`.

The final static gate passed under `target/continue-final-strict/`. The locked all-feature
workspace run passed 769 tests with zero failures and four existing manual cases ignored.
Test discovery completed. See `target/continue-final-workspace.log` and
`target/continue-final-discovery.log`. Both logs retain the existing `ts-rs` warnings about
ignoring the Serde `deny_unknown_fields` attribute in generated type declarations.

The connected-task check in `target/continue-connected/check.json` recorded eight tasks and
three accepted model batches,
with no client continuation batches. It covered a correction, composition from a failed outcome,
overlapping execution and replay across daemon restart. A separate CLI search against the
browser fixture found the completed two-task **First answer** workflow created through the browser
(`target/continue-cross-client-search.json`). These are controlled local checks. They use no
paid provider and establish no physical multi-host or real-user qualification.

### Initial setup checks

The December 12 Linux checkout includes the earlier uncommitted cleanup based on `bf7f74d0`. A fresh configuration generated by `milkdrift-daemon setup-model` passed the production configuration reader and started a separate daemon. The CLI submitted the actual CLI Cargo manifest to a controlled model through `workflow start`. A fresh invocation discovered the completed workflow, read its result text and artifact identities, recovered the exact acceptance on replay and observed a conflict for a changed request. Private observations are under `target/first-result-verified-model/`. This used no external provider credential or paid service.

The connected-task check passed with the real daemon and CLI (`target/first-result-release-connected/check.json`). Frontend check, lint, production build and 88 unit cases passed. All 36 connected Chromium cases passed in one run. After revising the refresh acknowledgement, three cases covering submission, focus, touch and returning to a draft passed again on the final browser build. These runs used controlled process/model endpoints and browser viewports. Actual operator usability and real-model quality still require separate evidence.

The gate initially reported four advisories affecting serde_json and url and a yanked pin-project-lite. The lockfile now selects serde_json 1.0.157, url 2.5.9, form_urlencoded 1.2.3 and pin-project-lite 0.2.19. The refreshed registry also marked serde, serde_core and serde_derive 1.0.229 as yanked. They now resolve to 1.0.230. The complete strict gate passed under `target/first-result-release-strict/`, including the dependency audit and repository contracts. Earlier overlapping test/build runs on intermediate trees also reported a daemon failing readiness and a stale capability in a paging test. The changed packages' public API inventories under `target/public-api/first-result/` cover runtime and model-provider with default and all features.

## Local verification

The November 17 cleanup was checked on local Linux with Rust 1.95.0, from uncommitted source based
on `bf7f74d0b6279e09deb62f461808e420a6da794f`. Strict reports retain the source state and commands.
The removed local value APIs have no execution path; artifact accounting, retained peer causes and
authority-grant readers keep their supported data contracts.

| Check | Executed evidence |
| --- | --- |
| Complete strict static gate | `target/cleanup-strict-complete/`: default/all-feature compiler and Clippy, default helper-feature checks, rustdoc, repository contracts, dependency audits, workflow scanners and redacted secret scanning all pass. Tool probes under `target/cleanup-probes/` caught their deliberate negative specimens. |
| Full workspace tests and discovery | `target/cleanup-workspace-complete.log` records 761 passes, zero failures and four existing manual-lane ignores. `target/cleanup-discovery-complete.log` records discovery. |
| Rust initializer | Both creation/preservation and conflicting-path tests pass in `target/cleanup-initializer-complete.log`. |
| Actual CLI and public client | `target/cleanup-connected-complete/check.json` reports passed: eight retained tasks, three model batches, zero client continuation batches, parallel work, correction/rebinding, exact restart replay and confirmed child shutdown. |
| External task harness | `target/cleanup-external-complete/report.json` records both process and model scenarios succeeding in explicit fixture mode. Qualification remains false. |
| Public API review | Eight default/all-feature inventories under `target/public-api/cleanup/` cover workspace, capability, capability-host and peer-protocol. Workspace/capability/peer inventories match across feature modes; host differences remain the existing gated test/conformance helpers. |

The review traced artifact-only constructors to runtime/host admission, retained usage comparison to
redb, foreign coordinates to peer import, and earlier input refusal to closed readers. JSON tooling
is now a workspace-crate dev dependency. Nightly was used only to generate rustdoc JSON inventories;
the product gate used its pinned stable compiler. No visibility was added for test convenience.

The first audit exposed four advisories. The lockfile now selects patched
[Rustix 1.1.6](https://rustsec.org/advisories/RUSTSEC-2026-0486),
[Tokio 1.53.3](https://rustsec.org/advisories/RUSTSEC-2026-0386),
[rustls-webpki 0.103.16](https://rustsec.org/advisories/RUSTSEC-2026-0382) and
[webpki-root-certs 1.0.10](https://rustsec.org/advisories/RUSTSEC-2026-0383).
The initial failed audit remains under `target/cleanup-strict/`; no advisory was ignored.

The four manual lanes are peer release longevity and three real managed-resource qualifications.
They were not rerun. Frontend source and task DTOs are unchanged; no browser suite or actual user
review was rerun for this cleanup. Controlled reports do not qualify a real agent/model endpoint,
another operating system or the combined user journey.

## Current task and client evidence

Before the November 17 cleanup, executable checkpoint `25bcdda` had focused canvas, task and host
verification. Its [full source record](https://github.com/hartolit/milkdrift/blob/bf7f74d0b6279e09deb62f461808e420a6da794f/docs/development/verification-evidence.md#prompt-02d-canvas-and-direct-authoring-verification)
retains exact commands, failed attempts and reruns:

| Observation | Established scope |
| --- | --- |
| Frontend check/lint/build and 88 unit cases | The checked client build and component behavior. |
| 36-case Chromium invocation: 33 passes and three timing/cleanup failures; six affected cases subsequently passed | Coverage across the full run and focused reruns, not one 36/36 invocation. |
| 50 durable runtime, 41 daemon library and 44 control-plane cases; adapter, host, protocol and native-client suites | Task admission, immutable starts, guarded edits, selected results, scope, replay and recovery in those tested owners. |
| Actual CLI/daemon automatic journey | Eight retained tasks through three model batches, overlapping research, failed-outcome composition, correction/rebinding and restart without client continuation batches. |
| Inspected desktop, narrow and 200% text renders | Those Chromium renders and interaction checks; no physical-phone or screen-reader qualification. |

The artifact-read regression demonstrated that a valid task execution grant alone did not authorize
reading selected artifact content. The fix evaluates the accepted actor/grant against actual stored
metadata, sensitivity, size and current time before local materialization. Native typed-batch replay,
historical output compatibility and bounded authoring metadata have separate retained regressions.

The user rejected earlier interactions as complicated and bloated. Canvas, naming, model selection
and visual preference acceptance remain unreported, as does a successful substantive user journey.
The sprint was abandoned with its code retained. Its planned integrated gate was not run before
abandonment; the later cleanup's local verification is recorded above.
The older `c9e9809` strict static pass does not qualify later source; hosted quality run 227 failed
on `e720bb9`, with no later hosted pass recorded here.

The [historical review and earlier checks](https://github.com/hartolit/milkdrift/blob/bf7f74d0b6279e09deb62f461808e420a6da794f/docs/development/verification-evidence.md)
remain available at their source checkpoint. They are evidence about those revisions, not current
instructions or passing results for the cleanup.

## Actual-binary scenarios

The maintained application lanes are `connected-tasks check` and
`milkdrift-external-evidence`. Build the current daemon/CLI and harnesses, then use fresh ignored
roots as shown in the [tool guide](../../tools/evidence/README.md). Existing stores and services
are not test scratch space.

The connected lane uploads a real Cargo input, mutates the source after capture, submits through
the CLI, and discovers the same retained result and receipt after daemon restart with a fresh
public client. It also exercises exact replay/conflict, daemon isolation and controlled automatic
work. A redacted `check.json` appears only after owned child shutdown succeeds. Private credentials,
request captures and stores remain in the selected root.

The [external lane](../guides/external-evidence.md) exercises coding, independent verification,
a deliberately failed obligation, prospective correction/adoption and model input selection.
Its `--fixture --allow-fixture` mode always reports non-qualifying. Real qualification requires
both real scenarios, a clean source checkout and operator-provided profiles with exact executable,
model, counting, billing and credential facts. Missing prerequisites never select fixtures silently.

A settled-boundary restart is not a crash during an unknown external effect. A normal response,
cancellation acknowledgement or lost reply cannot establish exactly-once provider effects.
The browser suite uses the same production daemon through its
[maintained setup](../../apps/web/README.md#maintain-and-verify); the fixture supplies external
capabilities and never schedules work on behalf of the product.

## Managed Linux installations

The managed adapter and redb suites exercise intent/action/result faults, replay, generation and
editing guards, physical-evidence refusal, cancellation, restored-store fencing and independent
worker/model limits. Shared conformance covers worker execution through production serving and
artifact storage. These deterministic checks establish contracts, not operating-system containment.

The opt-in Podman/Quadlet lane and exact prerequisites belong to
[managed operations](../operations/managed-linux.md#platform-qualification). Qualification records
actual image/model digests, Podman/systemd versions, observed kernel limits, devices/backend,
recovery and preservation/removal outcomes. An explicitly invoked physical lane fails when its
prerequisites are absent; a source check or daemon reopen does not substitute for it.

Retained desktop qualification under `target/adaptive-hosts/managed-02-qualification/` covers
Podman 6.1.2 worker and owned-CPU lifecycle, actual kernel limits, supervisor recovery without
Milkdrift, ID-bound cleanup with a foreign-container collision and daemon/CLI use. Post-02 records
under `target/adaptive-hosts/post-02/` additionally cover recipe schema 2/mechanism 3, independent
container limits, BusyBox workers, ordinary initialization and preserved edited files.
The [original qualification and negative results](https://github.com/hartolit/milkdrift/blob/bf7f74d0b6279e09deb62f461808e420a6da794f/docs/development/verification-evidence.md#managed-linux-installations)
identify their exact source and environment.

That evidence does not qualify the newly repaired example image automatically. Its
[maintained initializer and brief](../../examples/managed-linux/README.md) have their own source
and checks. The [hardware issue](virtual-office/whiteboard/issues/managed-linux-hardware-qualification.md)
retains managed Vulkan and pressure/interruption gaps. Model aliases, visible devices or GPU logs
alone do not qualify useful inference or shared-memory pressure.

The repaired example was built with Podman 6.2.0 from the already present Rust image
`d617f1b5c2a18778ba357ba0528e973bd24992b0dd18000dfbca059f4a15ebda`, with pulling disabled.
Image `f8ea7d2df5548226f257f63ab7317ff2427121cdf17b4f49ca8181760cab81e3` compiled the Rust
initializer with Rust 1.95.0 and warnings denied. Two network-disabled runs against fresh scratch
files verified the exact installed brief and preservation of a local edit. Logs are
`target/cleanup-worker-build-final.log` and `target/cleanup-worker-run.log`.
This is a standalone image/initializer check, separate from managed lifecycle, attached-folder,
reboot or model qualification.

## Integrated host acceptance

The [September independent-host record](https://github.com/hartolit/milkdrift/blob/bf7f74d0b6279e09deb62f461808e420a6da794f/docs/development/verification-evidence.md#integrated-host-acceptance)
binds desktop–UM790 execution, exact replay with an independent process counter, owned CPU-service
replacement/removal and recovery after an orderly idle reboot. It does not establish in-flight
power-loss recovery or managed Vulkan isolation.

Real model source studies did not produce a verified application: the retained alternating
Ornith study completed eight calls, with seven compilation failures and one rationale-bound
refusal. A separately authorized assisted-source route passed its finite verifier and publication
checks without another model call. It preserved the earlier failed and uncertain outcomes.
These are historical observations of the retired workflow product; they preserve useful independent
host evidence without restoring its publication, controller or learning requirements.

The original record retains exact binaries, source/proposal digests, installation identities,
replay, cleanup and environment limits. No physical reboot or live-model run is claimed for the
current cleanup.

## External model and agent evidence

Current task fixtures establish transport, accounting, tool entry, input selection and retained
results within their configured bounds. They do not qualify an installed coding agent or paid
endpoint. Use the [external guide](../guides/external-evidence.md) for a new finite real run.

On Linux with local changes over `aadb2b5b`, a browser connected to a private daemon using
the OpenAI-compatible chat endpoint of `llama-server` through a same-host loopback relay.
The model was `AtomicChat/Qwen4-35B-A3B-Uncensored-GGUF:AD-Q5_K_M`, served as
`qwen4-uncensored` on Vulkan with one slot. The original task remained uncertain after
the adapter rejected a separate reasoning field. In a different folder the updated adapter
completed a file-tool task that wrote a Rust duration calculator. With Rust 1.95.0,
`rustc --edition 2024 --test timesum.rs` produced two passing tests. The compiled command
summed three durations to `26:20` and reported invalid input and overflow on the correct lines.

The grant refused a second tool loop before entry. In a fresh workflow a read-only review
misstated the overflow boundary. A linked task with no file access received the earlier answer
and the verified boundary. Its three examples matched the executable, including overflow after
adding one minute to `307445734561825860:15`. This was a nonstreaming, unbilled run. Stream
handling and omission of private reasoning from later tool requests have controlled test
coverage. This exercise cannot establish model accuracy or qualify other endpoint settings.

In a separate Linux browser run with the same model, a single Pocket Ledger
workflow used generation 1 of a two-task test and review method twice.
Row parsing required the corrected build. Report totals required a later
overflow repair. Each review received its own test writer's answer. With
the updated daemon, another preview showed the busy executor and allowed
queuing while the only model slot was occupied. That preview was discarded.

The workflow reached completion after explicit adoption of corrections.
The original duration refusal and failed file lookup remained in the history.
Model output needed independent checks. The first calculator panicked on
overflow, generated assertions were wrong, and a later write temporarily
replaced a test with a shell script. The model restored the Rust file before
settlement. With Rust 1.95.0 and warnings denied, the final two suites passed
three tests each. The executable printed sorted totals and returned status 2
with the correct line number on malformed input and both kinds of overflow.
These checks ran outside the model's file-only access.

For the busy preview change, default and all-feature `cargo public-api`
inventories covered runtime, control and the capability host. The runtime
method signature and context query changed together with their callers.
The wire selection, activation receipt and stored method format stayed unchanged.

In the Stockroom browser exercise with the same model, **Build a tested
module** called **Design boundary cases**. The parent forwarded a specification
and connected the child's exported cases to a writer, followed by a read-only
review. One workflow used the same saved parent three times. Parsing followed
the acceptance example. The balance and reorder uses activated automatically
after the parser writer and parser review respectively. Three activation
receipts identified distinct child tasks, writers and reviewers. The final
CLI task received all three review answers and required three successful
module corrections.

The original module tasks completed despite a type error, incorrect test
code and an omitted report column. The assembly also needed corrections to
use the existing modules and read standard input. Independent compilation
with Rust 1.95.0, edition 2024 and warnings denied produced eleven passing
tests. Nineteen command checks covered the acceptance example, sorted output,
zero stock, target and integer boundaries, bad arguments and invalid rows.
File access alone did not let the model compile or run the program.

In the Last Train browser exercise, the same Qwen model used host file
tools to write Rust and a rootless Podman worker with networking disabled
to compile and test it. **Deliver transit module** called **Build and test
Rust**. Four activation receipts in one workflow mapped those same saved
methods to twelve distinct tasks for routing, reports, timetable parsing
and CLI integration. The integration use required the three verification
tasks and a separate successful test correction.

The worker reported Rust 1.95.0. Its recorded compiler output showed
E0308 in the direct-train baseline. Qwen corrected the type mismatch,
implemented transfers and reran all five routing tests successfully.
The timetable repair resolved five E0599 errors and exposed a failing
test. Both the child and parent reported eight passes and one failure.
The fourth row was valid despite a test expecting an error. After an
explicit instruction permitting a fixture change, one attempt spent its
only call inspecting the file. A linked correction used that inspection,
changed the row to a zero-duration trip, kept the assertion and ran all
nine tests successfully. The operator selected that correction as the
queued use’s prerequisite. Completing a model response alone gives no
guarantee that the tests it reports passed.

The first CLI writer reached its 4,096-token response limit and returned
an unreadable response. Its outcome remained uncertain. The original
workflow stayed paused and its project claim prevented a check in a
subdirectory from starting. The operator stopped that check before entry
and copied the three tested modules to a separate project directory.

The build workflow ran the nineteen module tests and reused the same
parent and child for integration. Qwen corrected an E0308 error before
its test invoked the test harness as the CLI. Nineteen tests passed and
one failed. The task exhausted its tool calls. Given the diagnostics, a
linked correction replaced the subprocess test with an in-process check
and handled invalid UTF-8 on standard input. Qwen reported that a stray
period in the supplied test command filtered out all twenty tests.

After the operator redirected the verifier to the correction, the worker
compiled with warnings denied, passed all twenty tests without a filter
and printed `08:35 A > B > C` for the two-leg trip. Independent checks
reran the suite, exercised 26 CLI cases, round-tripped all 1,440 clock
minutes and compared 16,384 route queries against exhaustive search.

For the execution time and unreadable response messages, default and
all-feature `cargo public-api` inventories covered the runtime and model
provider. The differences were runtime test helpers and the provider’s
stream fixtures. The daemon test for an unreadable response checked the
same guidance on the card and in task details, an uncertain outcome and
no published output.

In Cold Dispatch, the same Qwen model proposed two inventory test
scenarios from a single planner task. The daemon admitted both. The
browser linked the proposal and its tasks in both directions. One answer
ended mid-sentence. The client identified the provider's length limit
from the intact model response even though the task completed.

The operator used the same saved parent and nested writer four times
in one workflow for parsing, expiring stock, replaying orders and
packaging the CLI. The writer used project file access. Qwen invoked
Rust with warnings denied in the managed Podman worker. The operator
supplied the tests in advance and checked the worker output separately.
Two parser runs each failed two tests. The model diagnosed its reversed
parity check after its second call. A follow-up applied that diagnosis
and passed all five tests.

The operator reduced future tasks to one tool call to fit the shared
time allowance. Four attempts requested another call and failed. The
first stock correction fixed two compiler errors but missed a line
and failed four tests. The ledger printed a literal day placeholder,
also failing four tests. Given the diagnostics, Qwen corrected both
modules in linked tasks and passed five stock and six ledger checks.
The operator selected the passing corrections for subsequent work.
After a string pattern failed to compile, the model corrected the
argument match, built the binary and passed all five subprocess tests.
The four test sources kept their original hashes. Independent checks
reran all 21 tests, exercised both proposed scenarios and compared
12,800 transactions and as many counts with a per-unit simulator.

The operator carried only the two reports into ongoing assessment.
The first preview incorrectly blamed the executor generation when
the model's unknown effects required write permission. With that
permission and no tools, the reviewer reached 4,096 generated tokens.
No readable decision was published. The operator disabled the grant
after one round. The workflow stayed blocked by the uncertain attempt.

In a separate workflow with no project or tools, the operator selected
one rule and disconnected. The first assessment proposed an expiry
example but included explanations in its citations. Its automatic
format repair also failed. The daemon spent exactly two rounds,
admitted no new tasks and waited. The operator stopped the workflow.

With the schema restricted to observed IDs, a fresh two-round trial
produced the exact citation and a proposed two-lot shipping task.
The model's explanation filled 1,024 characters but used 1,026 UTF-8
bytes. Admission refused it and incorrectly blamed the evidence.
The generated schema now leaves room for four bytes per character.
The control tests inspect the request with and without sources and
check the refusal when a reply exceeds the byte limit.

After restarting the daemon the operator confirmed one spent round
and authorized the remaining round under the same ceiling. With the
browser disconnected, Qwen proposed a task with 240 and 130 units in
two lots and an order for 180. The daemon admitted it and ran the task
on the same model. It used the earlier lot first and left 190 units
in the later lot. Cold Dispatch reproduced the result and lost no
units at the first expiry. The assessment waited at two rounds.
The operator opened the admitted result, copied the assessment into
a draft, discarded it without changing spending, disabled assessment
and finished the workflow. No round remained for a model verdict.

The runtime test distinguishes unknown effects from a changed executor
generation. The control test reopens an uncertain review and confirms
that continuing keeps its response slot and spent round. Default and
all-feature public API inventories for the runtime, control and daemon
matched the corresponding earlier inventories. The runtime exposes
additional test helpers with all features enabled.

In Gridline, the operator created a workflow with a readiness task,
supplied Rust types and tests for a solar battery scheduler and offered
three jobs in the browser. Each use called the same parent and child
methods. The engine brief included a dynamic programming hint. Qwen
chose the reader, engine and CLI in that order. Each review commissioned
one job through a separate activation receipt. No operator edited a
file, selected the next job or retried a task after granting assessment.

The reader started from Qwen's earlier attempt. Qwen reproduced E0507
and fixed ownership and header parsing. It also corrected fresh E0308
errors in the engine and CLI after seeing the compiler diagnostics from
the Podman worker. The CLI used its fourth and last tool call to rebuild,
run six tests and print a day costing 35. The reviewer proposed finishing
on round four of five. The browser showed eight completed tasks and a
workflow waiting for a decision. A separate build passed the same five
reader, seven engine and six CLI tests. Exhaustive enumeration agreed
with the generated solver on 4,480 small three-interval cases. The
supplied tests, types and sample input retained their original digests.

Earlier attempts exposed a time reservation larger than the starting
allowance, an exhausted call budget and an unsupported working directory
field. A model reply that reached its token limit left an uncertain task.
That workflow stayed unresolved. The successful exercise used a separate
project, four tool calls per task and two hours of active time. It
demonstrates unattended selection and repair within owner-supplied jobs.
It does not establish independent workflow creation or approval.

For Lantern Night the browser attached a stock note to one task without
project access or tools. The same Qwen model calculated 212 servings and
four packs costing 28 credits. Its explanation of the old headcount went
beyond the note. Searching for “servings spare” opened that answer directly.
Back restored the query and match. At 654 × 658 the operator reached all
six workflows after clearing the project filter. Keyboard activation and
Escape moved focus into and out of task details in the 390 × 844 list
and the 1366 × 820 canvas.

The owner authorized two review rounds to check a second attendance
scenario. The first proposed an investigation without task changes.
The daemon refused it and charged one round. After clarifying the model
instructions and restarting the daemon, the operator renewed the review
with the same total. The server recorded 4,096 generated tokens for round
two. Milkdrift could not read the response. On reconnect the browser
showed two rounds used and an outstanding uncertain task. Neither review
added work. The second scenario remains unverified.

When the execution deadline passed, repeated failures to confirm the same
stop advanced the workflow generation and closed the evidence reader.
After restarting with duplicate failure writes suppressed, the generation
stayed stable. The operator opened the outstanding review, followed the
source to the stock calculation and closed it with focus back on the
review. The runtime cancellation test checks that the stop remains
eligible and the deadline still accounts for elapsed time.

The Nightwatch browser exercise used the same Qwen model and a networkless
Podman worker. The operator supplied the Rust data type, fixtures and tests
for a telescope scheduler. Three offered jobs shared a parent method that
called a child to compile, test and correct one component. The review
could spend six rounds and each job could call the worker four times.
Qwen selected the reader and then the planner. The reader passed five
tests. The planner used its full 4,096 tokens without publishing an answer
or writing the file. On round three the reviewer cited the cutoff but
proposed finishing. No integration ran. The workflow stayed open and a
fresh client linked the recommendation to the incomplete planner result.

A five-round repair exercise reused that reader with a faulty planner.
The reviewer commissioned the repair. Four of seven planner tests passed
before and after the edits. The next review reached its output limit.
The browser showed a third round correcting the response on the same
evidence. The worker did not run again. That correction supplied objects
for dependencies and strings for output declarations. Milkdrift refused
the proposal and waited with two rounds unused. The schema now specifies
both shapes and the control tests check them.

With the same server and a separate profile requesting
`reasoning_effort=none`, Qwen started both offered jobs. Their final replies printed tool
requests after all four calls per job were used. The integration job also
edited the planner despite the instruction to change only the entry point.
The worker had project write access. The third review proposed invalid
project access and the fourth omitted the choice. Review stopped without
admitting either proposal. In a clean build the planner failed with E0507.
In a separate copy the planner from the first job’s unexecuted reply
passed all 18 tests with the generated CLI. The demo returned score 25
and IDs A D. An independent comparison enumerated every subset of each
of 2,000 small schedules. The unattended workflow remained incomplete.
Automated tests cover the project schema and final tool notice added
after this run.

The next Nightwatch exercise gave each reviewer three offers using the
same nested method. It could repair the planner and verify the reader,
build the CLI or investigate a failed or unverified check. Each fresh
workflow allowed five reviews and four commands per job. The host
published command outcomes and the owner opted into the last output
excerpt. No operator edited a project or redirected an active review.

Qwen saw five failed planner tests in the output of a completed model
task. The browser showed all four failed commands. The reviewer cited the
failures and started recovery. The planner still passed only two of seven
tests on an independent rebuild. Review stopped on a proposal that asked
for write access while disallowing changes. No CLI was built.

Mistral Small 4 (119B, UD-IQ3_S) ran on CPU. Its chat template initially
refused consecutive user messages. With the evidence and instructions in
one turn, it chose to wait for work it had not started. In another fresh
workflow it proposed a permission record in place of a task capability.
One automatic correction still lacked required fields. The browser showed
that retries had stopped. All seven files matched the starter and no tests
ran. The tighter capability schema has unit coverage but was not retested
with Mistral.

With the tighter schema, Qwen detected two planner failures and started
recovery. Both jobs reached their four-command limit. It then proposed a
valid task to sort observations by end time, but chose no project access
or tools. The resulting answer could not change files. The fourth review
exceeded the request allowance before inference. A clean rebuild passed
five of seven planner tests and five of five reader tests. The independent
comparison failed on its first schedule. The CLI was missing.

On reconnect the updated browser grouped 14 outputs under four source
links. The repair showed no project access and the recovery excerpt
showed both failures. The later review manifest exposes the tools that
were available to each model. In seven controlled review requests the
adapter linked nine copies each of answer text and provider metadata
to the full responses. The controlled reviewer checked the digest of
each linked answer against the selected input. These changes have not
been measured on another live Nightwatch run.

All 33 strict checks passed. The workspace listed 1,642 tests. Of these,
1,632 passed and ten were ignored. The web checks, lint and build passed,
as did 362 web tests and seven targeted browser tests. In both feature
sets the runtime added the command result name and declaration reader.
The host and model provider inventories showed no new public items.

The provider tests exercise a different boundary. Complete chat replies
and streams with an explicit length stop retain the text and usage without
a structured proposal. An interrupted stream remains uncertain. Control
tests cover a current empty investigation across restart, a valid correction,
an exhausted allowance, an abnormal stop, stale generation and absent
citations. The public API inventories for both feature sets added
`RuntimeError::MissingAssessmentChanges` for the control decision. The
control and model provider inventories were unchanged.

Earlier real endpoint records retain important negative evidence: an LM Studio Gemma stream
encountered unmapped `reasoning_content` deltas and left one entered attempt uncertain.
Ornith smoke passes used explicit `reasoning_effort: "none"` and do not qualify default reasoning.
The [configuration provenance issue](virtual-office/whiteboard/issues/external-model-configuration-provenance.md)
distinguishes inspected server settings from per-request effective facts.
The [historical reports](https://github.com/hartolit/milkdrift/blob/bf7f74d0b6279e09deb62f461808e420a6da794f/docs/development/verification-evidence.md)
retain those requests and limits; no endpoint configuration was changed by this cleanup.

## Mutation

The [runner](../../tools/evidence/src/bin/mutation-evidence.rs) and
[configuration](../../.cargo/mutants.toml) own selection and deadlines. With cargo-mutants 27.1.0
installed, list a shard before running it:

```sh
cargo mutation-evidence authority --list
cargo mutation-evidence authority
cargo mutation-evidence peer --partition 0/8
```

Supported shards are `authority`, `retention`, `runtime`, `uncertainty`, `tasks`, `inputs` and
`peer`. Their complete test-package set runs in both the baseline and each isolated mutation,
including required application/helper builds. Partition qualification requires every partition's
union to equal the unpartitioned list.

Retain source identity, environment overrides, `mutants.out`, logs and `outcomes.json`. A failing
baseline, timeout, file-lock error or unrelated fixture failure does not qualify a caught mutant.
Inspect the actual failed assertion and rerun the affected owner where needed. The pinned tool
skips constructors named `new`; constructor fault injection needs separate evidence.

Unclassified survivors and timeouts fail. Exact reviewed entries in
[the classification policy](../../.cargo/mutation-classifications.json) may describe equivalent
behavior, validated unreachable behavior or tool limitations. Old graph/controller exceptions
were removed with those owners and do not qualify current task code.
The [historical campaigns](https://github.com/hartolit/milkdrift/blob/bf7f74d0b6279e09deb62f461808e420a6da794f/docs/development/verification-evidence.md#mutation)
retain their original counts and limitations. No new campaign is implied by passing ordinary tests.

## Benchmarks and operations

Divan is pinned in the [evidence manifest](../../tools/evidence/Cargo.toml).
Measurements use controlled native streams and production model parsers. Run the maintained
operational contracts and benchmark smoke before capturing distributions:

```sh
cargo test -p milkdrift-evidence --test operational_contracts --all-features
cargo build --release -p milkdrift-evidence --bin evidence-process-helper --bin operational-evidence -p milkdrift-daemon --bin milkdrift-daemon
MILKDRIFT_EVIDENCE_PROCESS_HELPER="$PWD/target/release/evidence-process-helper" cargo bench -p milkdrift-evidence --bench core_paths -- --test
```

For a new bounded report, set the same helper variable when running
`target/release/operational-evidence --operations 256 --output target/evidence`.
[Benchmark sources](../../tools/evidence/benches/core_paths.rs) own the measured dimensions.
They cover current task storage/reopen, receipts, peers, explicit inputs, artifacts, adapter streams
and authenticated daemon round trips. Measurements are not correctness budgets or throughput promises.

The operational runner distinguishes logical bytes from physical store allocation and exercises
queue overload, slow observation, reconnect, recovery and public shutdown. Reconnect requires fresh
health with a changed cursor. Signal observations require Unix; thread counts use Linux `/proc`.
Reports identify platform, Git commit/tree/dirty state, compiler, dimensions and outcomes while
excluding credentials, prompts, provider payloads, artifact bytes and environment values.

## CI and qualification

| Workflow | Trigger and job allowance | Configured evidence |
| --- | --- | --- |
| [quality](../../.github/workflows/quality.yml) | PRs and pushes to main; Linux, 45 minutes | Full Rust gate and current controlled task/application lanes. |
| [platform](../../.github/workflows/platform.yml) | Manual OS selection, 60 minutes | Workspace checks and selected domain/protocol/client/process tests. |
| [mutation](../../.github/workflows/mutation.yml) | Manual shard/partition, 60 minutes | Selected mutation outcomes; all partitions are needed for complete coverage. |
| [benchmarks](../../.github/workflows/benchmarks.yml) | Manual Linux job, 60 minutes | Benchmark smoke/distributions, operational reports and worker saturation. |
| [stress](../../.github/workflows/stress.yml) | Manual Linux job, 60 minutes | Current task limits, storage/reserved settlement, restart and peer turnover. |

Workflow configuration is not executed evidence. Only quality runs automatically; additional lanes
require an explicit dispatch when the claim needs them. Cancelled or timed-out runs remain incomplete.
Local Linux and cross-target checks do not establish another platform's runtime behavior.

Deterministic fault, rollback, conformance and corruption tests establish their software boundaries,
not filesystem power-loss durability, arbitrary-process sandboxing, provider service levels or
production traffic capacity. OS time remains trusted during downtime. Retain negative and partial
results alongside successes. Historical procedures for retired executables remain in Git rather
than appearing as current commands.
