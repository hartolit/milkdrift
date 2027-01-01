# Verification evidence tools

This unpublished Rust package exercises product APIs and actual binaries. Use a lane whose
observations support the claim being made. Product crates never depend on the evidence harness.

| Tool | Purpose |
| --- | --- |
| [`agent-bench`](examples/agent-bench/README.md) | Prepare fresh Rust projects and independently check a local agent's changes against the original requirements. |
| `strict-checks` | Compiler, Clippy, feature, dependency, repository and redacted secret checks with retained command status. It runs no product scenarios. |
| `connected-tasks` | Isolated production daemons, a trusted Cargo report process and controlled model endpoint. `serve` supports browser journeys and an optional delivery comparison. `check` runs a finite CLI and restart scenario and verifies cleanup. |
| `compare-delivery` | Check two clients' delivery traces against the same accepted edit on each of two store fixtures. |
| `milkdrift-external-evidence` | Real coding-process/model interoperability through ordinary daemon tasks, corrective work and strict redacted schema-2 reports. Explicit fixture mode never qualifies. |
| `operational-evidence` | Bounded storage, queue, observation and shutdown measurements through maintained owners. Platform-specific observations identify their platform. |
| `core_paths` | Timing selected maintained storage, capability and daemon paths; measurements are not correctness budgets. |
| `mutation-evidence` | Whether focused tests detect particular implementation mutations. A baseline failure, timeout or unrelated fixture failure does not qualify a mutation as caught. |
| `evidence-process-helper` | Deterministic native process behavior used by tests; it is never a real coding-agent qualification. |

The connected fixture converts canonical native directories to durable grant roots at setup.
It checks successful daemon exit after SIGINT on Unix or closure of the supervisor's private
stdin pipe on Windows. On failure it tries to reap the daemon before
draining its delivery log. A forced exit still fails the run. A pipe
that stays open leaves the reader's shutdown unconfirmed.

Build the production binaries before actual-application scenarios. Choose a fresh ignored output
root or private external directory and preserve existing stores. The connected browser setup is:

```sh
cargo build -p milkdrift-daemon --bin milkdrift-daemon -p milkdrift-evidence --bin connected-tasks
cargo connected-tasks serve --root target/connected-browser --daemon target/debug/milkdrift-daemon
```

The owner writes a private `browser.json` only after both daemons are ready. Supply its absolute path
as `MILKDRIFT_BROWSER_CONFIG` to the [web browser suite](../../apps/web/README.md). The fixture's
`control --root DIRECTORY` subcommand requests bounded restart/crash/stop actions from its live Rust
owner. A second request is refused while the first is waiting to be read.
Tokens and private request bodies must not be printed or retained in browser traces.

For the storage growth comparison, build the daemon and `connected-tasks` with `--release`.
Run `target/release/connected-tasks baseline --root target/snapshot-probe --daemon target/release/milkdrift-daemon`
with a fresh directory. It holds one queued task, adds and removes batches of 32 and measures
one page, the selected task, input edits and process restart at fixed admission counts.
It also walks the public pages at each count and checks order and completeness. The private
`baseline.json` retains all repetitions through 8,192 admissions. Each checkpoint verifies one
remaining output reservation and replays the last edit after restart.
At 4,096 and 6,144 admissions a second actor approves 2,048 more after
the owner verifies that the next addition is refused. The last refusal at
8,192 leaves the same one paused task. Restart must keep the original
receipts, amount spent and pause. Recovery time includes
the session readiness poll. Workflow document sizes exclude the separate task rows. Both sizes
are logical bytes and do not measure disk traffic.

For runs with actual starts, use the same command with `baseline --active`
and again with `baseline --active --steered`, each in a fresh root.
The second run enrolls after the first result and keeps one objective through
both renewals. Compare 1, 257, 481, 4,096, 4,097 and 8,192 admissions. The
first batch tests withdrawals. Later optional tasks stop before entry.
The controlled model receives the preceding published
answer. A separate pair of concurrent processes supplies a repair and a
neighboring result. The driver checks rejection of a failed correction,
adoption of the successful correction and the reader's frozen input.
Before comparing the rejected edit or inspecting a stopped store, it checks
that terminal reports have released their executor slots. The queued reader
still waits for a successful report when the driver tries the invalid edit.
One consumer stays pinned through each set of withdrawals and a restart.
A separate test operator previews a one-second period in this disposable
store, approves it and restores 30 days after the eligible withdrawals
expire. The first collection stops partway through and resumes on restart.
After resume, the consumer waits for an input while the client stays idle.
The driver also checks service beside busy workers, cancellation, receipt
exhaustion and protected controls. In both active modes two reports wait
for an explicit release within the existing 30-second process limit. The
driver checks that each helper holds its own file lock before continuing.
Stop one, let the waiting report finish while the other still accrues charges,
then confirm only the survivor still holds its lock and release it.
Stopping the finished report must preserve its
publication and spending. Compare `charged_before_release_ms` and
`late_stop` with the settled reports. Use a release build for cost comparisons.

Keep the raw checkpoints, including the limits and the first and last
generation of each measured interval. The driver requires a contiguous
sequence of commits for that workflow. During an ordinary input edit the
selection can include the workflow metadata, two inputs, the candidate and
its direct source. The driver compares charged rows and bytes with the
reopened store, checks that at most one task changes and requires no task
rewrite on the last identical input. The separate contention exercise
brackets readiness with two daemon observations around the input change.

The private `active.json` and `steered.json` files contain the raw
observations from their respective runs. For tasks ready
at admission, the difference between the creation and start timestamps
measures scheduling delay. Input waits are separate. The time from local
submission to first observation includes transport and polling. The driver
checks that the idle generation stays fixed. The private `workflow-cost.json`
separates owner wakeups, workflow turns and selections. Commit events
measure the encoded document, work index and appended decision separately.
They count task lookups and rows returned by online pages, including cache
hits and intervening client reads. In this fixed-width exercise, over 512 such
reads between ordinary commits fails the check. Expiry has separate intervals.
They count redb file transfers since the previous workflow commit. These include
other store traffic and exclude cache hits, resizing, sync and separate files.
The stopped-store inventory verifies the sum of
execution clocks, including overlap and failed attempts, outside the
timed interval.

For the delay example, the controlled model returns scripted replies keyed to the redacted
report and the first answer. These exercise submission and reuse of the answer. They provide
no measurement of a delay or evidence of model reasoning.

For canvas acceptance, start `serve` with `--canvas-cases` to enable the extra controlled executors.
The private configuration includes separate `a_renewer` and `b_renewer`
connections for approving additional allowances without task authoring or
execution permission. A separate paused workflow lets the reviewer bind a
newly issued owner grant without changing the grants used by other cases.
This mode also permits the browser suite at `http://127.0.0.1:6173` for isolated parallel verification;
set `MILKDRIFT_BROWSER_PORT=6173` when ports 4173 and 5173 are already in use.
Ordinary CLI and user-review fixtures keep the process and two model choices. After checking empty
discovery, `connected-tasks seed --root DIRECTORY` creates bounded canvas
review cases through that daemon's public API and writes private identities to `canvas-seeds.json`.
Two workflows place a real answer at the start of page one or page two.
The first has exactly 50 tasks. In the second, only the last of 151 tasks
matches **Deep return match**. Earlier tasks stopped before execution
still appear in the history. Check the accepted alias against the page
the browser actually refreshed and read its result. Set `MILKDRIFT_CLI`
to the absolute path of the matching `milkdrift` executable. After a lost
reply the CLI recovers the receipt and revises a queued task to require
the new answer. The browser then has to open the accepted task even
though a link to it is already visible. Both CLI calls and the intervening
reads share 25 seconds. The browser allows 30 seconds in all so the helper
can start, reap a slow CLI child and report failure.
The cases cover a paged graph, a rejected follow-up proposal with a separate human wait, and a failed
historical producer whose undeclared report can be redirected to a compatible correction. Real Rust
processes publish the correction files. The oversized case exceeds the original evidence declaration;
it does not manufacture a successful artifact above the runtime's aggregate task-output allowance.
This mode also configures a second actor on each daemon with workflow inspection but no project
folders or access to internal artifacts. A captured private source lets the browser prove that a
valid connection can show a restricted source and refuse its reuse without exposing the content.

On Linux, `--canvas-cases` also provides a project owner with a disposable workshop
and a spare folder. The connected registration case uses two browser sessions on
the same daemon. Use a fresh fixture root for each run. The accepted project and
its workflow deliberately survive closing both browsers.

The finite application lane uses those same daemons and capabilities:

```sh
cargo build -p milkdrift-daemon --bin milkdrift-daemon -p milkdrift-cli --bin milkdrift -p milkdrift-evidence --bin connected-tasks --bin milkdrift-external-evidence
target/debug/connected-tasks check --root target/task-client-evidence --daemon target/debug/milkdrift-daemon --cli target/debug/milkdrift
target/debug/milkdrift-external-evidence --daemon target/debug/milkdrift-daemon --fixture --allow-fixture --output target/task-external-evidence
```

`check` uploads a Cargo manifest through the real CLI, edits the local source after capture,
submits and replays a task, restarts its daemon, and uses a fresh public client to discover the
same result and receipt. It checks changed-request refusal, daemon isolation and the controlled
model's selected input bytes. The eight-task correction journey uses native read/write tools
on Linux. Windows uses the granted Cargo report process and verifies each role's returned
package name. Its report explicitly excludes native file-tool qualification. A redacted
`check.json` appears only after both daemon children and
the model fixture have shut down successfully. The private root also contains credentials and
model request captures: retain only the explicitly redacted report in shared CI artifacts.

The old headless graph, local-model graph and installed-controller qualification executables
were retired under [ADR 0051](../../docs/decisions/0051-daemon-task-workflows.md). Current quality
CI builds and executes the task lanes above. The manual stress lane retains peer turnover and
tests current task capacity, replay and recovery; it does not claim the former graph compaction
or controller longevity behavior. Mutation shards now target `authority`, `retention`, `runtime`,
`uncertainty`, `tasks`, `inputs` and `peer`. Old exact-mutant exceptions were removed with their
source owners; new survivors require their own reviewed classification.

The [external guide](../../docs/guides/external-evidence.md) owns real profile prerequisites,
qualification and report handling. Passing a local fixture says that the harness worked, not that
a real provider or installed process qualified.

## Leave an assessment unattended

Use the [connected fixture](src/bin/connected-tasks/assessment.rs) with a
fresh private root. Build the daemon and `connected-tasks` as above. On
Windows, copy both executables into an ignored directory before running
them. With those copies on your path, run

```sh
connected-tasks serve --root target/assessment --daemon BIN/milkdrift-daemon --assessment
```

Wait for the ready message. The fixture records two terminal clients'
observations and closes the control connections before releasing a challenge.
On A the reviewer asks for a direct read. On B a separate client redirects
the investigation while the controlled provider holds the old proposal.
The fixture checks the conflict, fresh trace, charges and recovered receipts.
Both runs end with a question about missing browser paint timing. These are
controlled responses and terminal observations. Neither measures a browser
frame or establishes why the original delay occurred.

A separate workflow on A gives two names to different required verdicts
from one verifier. It spends one round, exchanges the names and restarts
the daemon. In the browser, compare the earlier grant with the requirement
being authorized and check which one retains the charge. An evidence
approver can inspect both checks. Only the original owner can approve them.

Two more investigations on A withdraw the review before an owner measures
refresh time. The same redirect happens just after settlement in one and
while the endpoint holds the other reply. After restart the reviewer
proposes each trace under a different name. Both must be refused without
calling the endpoint again for the measurement. The two original cases
use four and five calls, the clock uses one and the two manual cases use
three each. Authorizing the remaining clock round in the browser adds one
call to those sixteen.

In `apps/web`, set `MILKDRIFT_ASSESSMENT_CONFIG` to the absolute path of
`target/assessment/browser.json` and run `npm run test:browser -- assessment.spec.ts`.
For a direct return, connect to B with its private token file. Open **What
delayed the second client?** and **Review direction**. Read the challenge,
the earlier decisions and the one admitted trace. Stop both daemons with
`connected-tasks control --root target/assessment stop` from the repository root.
Keep credentials, requests and captured results in the private directory.

## Guide a delivery investigation

Build the daemon, CLI, `connected-tasks` and `compare-delivery`. On Windows run
copies from a private directory so the running fixture leaves build outputs free.
Use a new private root below `target`. The comparison option is separate from
`--canvas-cases` and brings up three loopback daemons. For example, with the
copied tools on your path, start the owner in a separate terminal.

```sh
connected-tasks serve --root target/delivery --daemon BIN/milkdrift-daemon --comparison BIN/compare-delivery
```

Replace `BIN` with the directory holding the binaries and include their platform
extensions. Keep `browser.json` private. Connect both browser and CLI to its
entry `a` with the same disposable workflow owner. Supply `--endpoint URL`
and `--token-file target/delivery/credentials-a/operator.token` before
`workflow` in each CLI command below. Leave `b` and `c` unused
until the measurement. Read `investigation.json` for the workflow and task IDs.

1. Review M, the session setup and three authenticated discovery reads on the
   empty investigation store. R consumes the retained report and challenges its
   ability to explain client delay. The workflow is paused with K, an independent
   local clock calibration, still queued. Review the five configured operations,
   keep K at enrollment and redirect to client delivery with R as dissent and K
   as the only survivor. The files `enroll.json` and `redirect.json` contain
   proposed decisions for these two steps.
2. Keep the pause in place. Run `connected-tasks trace --root target/delivery`.
   Inspect `first.json` and `second.json`. The tool uploads those exact observations
   and prepares `trace-changes.json`. Review it with
   `milkdrift workflow edit WORKFLOW target/delivery/trace-changes.json --preview`.
   Submit the same command without `--preview` to admit the two trace publications
   and the verifier. Each publication uses its own named input. The verifier
   requires both producer tasks to succeed.
3. Use `connected-tasks criterion --root target/delivery` to look up the accepted
   verifier ID and prepare `amend.json`. Review and adopt this new check before
   resuming. It requires the exact text `pass` and direct owner attestation.
4. Resume the observed pause. Inspect K, both original traces and the verdict
   before deciding whether to attest to `Paired client delivery`. Record your
   reasoning and request finish separately. Leave the cause open if these
   observations cannot distinguish explanations.

For each decision use the browser or
`milkdrift workflow preview-direction WORKFLOW DECISION.json --generation N --output REVIEW.json`.
Read the current generation again before each preview. Use a fresh private
review file. After checking the proposed consequences, submit it with
`milkdrift workflow guide REVIEW.json --request NEW_ID`. Keep that same file
and request identity for exact replay. Stop the fixture with
`connected-tasks control --root target/delivery stop`.

The [observers](src/bin/connected-tasks/comparison/observation.rs) measure one
guarded pause on each store. B has only the probe workflow. C has 16 earlier
workflows with completed local processes before its probe. Two independent
Rust HTTP clients subscribe before the edit and use the next periodic
invalidation to read the workflow and receipt. Each checks both against the
same accepted edit. A third connection times a direct workflow read.

Both observers use the same local monotonic origin. Setup includes opening
their sessions and streams. Submission and reply bound acceptance. The trace
reports the midpoint and half the interval rounded outward by one microsecond.
Queue time measures waiting for the client scheduler. Read time includes both
HTTP reads. Rendering ends when the client flushes its line of terminal output.
These timings cannot measure browser paint, internal daemon queuing or another
device's clock. A missed event, refusal, resync or timeout aborts capture.
Keep that outcome and repeat on a new root. One pair per condition cannot
establish a distribution.

## Measure competing workflow requests

Use the release build on a quiet machine. Pick a new private directory on
the same filesystem for each run. Keep both the failed and completed runs.

```sh
cargo build --locked --release -p milkdrift-daemon --bin milkdrift-daemon -p milkdrift-evidence --bin connected-tasks
target/release/connected-tasks pressure --daemon target/release/milkdrift-daemon --root target/delivery-pressure
```

Each daemon starts with four workflows for the measurement. The second
has 16 additional completed workflows. In the first workflow 50 process
tasks each publish a 2,000,000 byte text result. Search either matches its title immediately or must read all
50 results before it finds the next workflow. A third condition omits
search. The driver repeats each combination three times, with the second
reader idle or refreshing its session, list and selection three times.
It measures a direct workflow read alone and alongside a stop for an
entered task and a new ready task on a separate workflow.

The driver starts competing requests 50 milliseconds after starting the
search. Check the actual overlap on the daemon clock in `pressure.json`.
The report separates setup, request queue, service, response construction,
the client's complete HTTP time, first observed start and confirmed stop.
Polling at 10 ms and the read itself contribute to the last two observations.
The byte counts measure encoded tasks and text loaded for search. They do
not measure physical disk traffic. Empty search pages with a cursor must
advance. A skipped or repeated text payload invalidates the run.

The driver uses ten-second HTTP and fifteen-second trial deadlines. A
missing sample, failed request or absence of contention in a nonmatching
cell with controls invalidates the comparison. Inspect the individual
trial files and `delivery-b.jsonl` and `delivery-c.jsonl` for the cause.
Only the fixture enables the daemon's `milkdrift_delivery` debug target.
Its numeric response ID is local to one process. Keep each side of a
restart separate. The reader limits each trace to 16 MiB and retains only
route labels, status, counts and monotonic intervals.

## Return from another client

Start a fresh comparison as above with the additional flag
`--return-visits`. This mode starts a controlled loopback model on A and
issues a disposable second credential. It also prepares a configuration
for restarting A with that credential revoked. Never point it at a live
installation. Use a private root. On Linux, set `umask 077` before starting
the fixture and browser so each pair directory is private too. In
`apps/web` run the browser test with the matching tools.

```sh
export MILKDRIFT_COMPARISON_CONFIG="$PWD/../../target/delivery/browser.json"
export MILKDRIFT_CLI="$PWD/../../target/debug/milkdrift"
export MILKDRIFT_CONNECTED="$PWD/../../target/debug/connected-tasks"
npm run test:browser -- comparison.spec.ts
```

The CLI and browser each lose one accepted response. The other client
must find the original answer and ask a follow-up exactly once. The
owner then reviews the paused investigation, redirects it and keeps
calibration. Two independent browser sessions observe five accepted edits
on each of B and C. Each edit pauses the probe. The intervening resumes
name the exact pause. The comparison tool checks every pair. The first
pair is selected in advance for the protected check and the disposable
owner's separate approval and finish decisions. Reopening requires a new
decision. Stop the fixture from the repository root as above.

Each `connected-tasks visit` has 120 seconds for its daemon requests,
CLI calls and comparisons together. A CLI process can use at most ten
seconds and a comparison at most five, both limited by the time left in
that visit. The browser allows another five seconds for driver startup,
child cleanup and diagnostics. Treat a timeout as a failed observation.

Inspect `distribution.json` and the individual observation and receipt
files in the private root. Setup ends when the pause action becomes
visible. Each observer brackets the sender on its own monotonic clock.
The estimated acceptance time can be off by half that bracket plus a
millisecond. The sender also times its HTTP submission and a direct read.
Match these intervals to the corresponding `fresh-N-delivery.json` or
`populated-N-delivery.json`. The process-local IDs link each submission,
direct read and both clients' session and selected workflow reads to
their daemon queue, service and response intervals. A missing, repeated,
out-of-order or incompatible ID invalidates the pair. Only elapsed time
can be compared across clock origins. After the stream hint, the
browser records dispatch, session refresh, the wait before the workflow
read, decoding, selection of the matching notice and two animation frames
with that notice visible. Refresh includes the workflow read. Do not add
them together or compare absolute timestamps across clients. A refresh
already underway, missing observation, timeout or resync invalidates the
run. Keep failed observations separate and start again on fresh stores.

The return exercise also keeps the actual output of fresh CLI invocations
in `cli-first.json`, `cli-selection.json`, `cli-interrupted.json` and
`cli-protected.json`. Inspect the two browser choice reports in
`return-choices.json` and `review-choices.json` for repeated selections
and lost keyboard focus. Their elapsed times include automation and
network waits. They do not measure a person's reading speed.

## Check an interrupted measurement

The [two-daemon test](../../apps/daemon/tests/two_daemon_peer/recovery/redirect.rs)
holds the original acceptance while another client redirects the investigation.
Run the ordinary cases with the built daemon and shared process helper.

```sh
cargo test -p milkdrift-daemon --test two_daemon_peer --all-features recovery::redirect::
```

For the physical cases, use the [qualified project worker](../../docs/development/verification-evidence.md#podman-project-attachment)
in a disposable rootless Linux session. Set the recipe, private evidence
parent, Quadlet parent and user systemd directory as for that case. Build
`connected-tasks`, `compare-delivery`, the daemon and the process helper
together in release mode. Keep the executables in the same directory.
Use a fresh private parent for each case. Run them one at a time.

The first case deliberately offers two unrelated intervals. It must refuse
approval and keep the failed comparison when the peer returns proof.

```sh
cargo test --release -p milkdrift-daemon --test two_daemon_peer --all-features \
  recovery::redirect::project_method_redirect_and_late_peer_proof -- --ignored --exact
```

For the positive case, first run [the return exercise](#return-from-another-client)
on the same release build. Set `MILKDRIFT_DELIVERY_PAIR` to its first pair
as selected before measurement. Check the two files against the publications
in the fixture root. Do not copy a verdict or an approval. The interrupted
investigation has its own daemon, workflow, verifier and test owner.
For a byte-for-byte comparison, compile the peer test with `--no-run`
first. Build the release tools together, start the browser fixture and
then invoke the compiled test directly with the filter and harness flags
below. Another Cargo invocation can replace the daemon in that profile.

```sh
export MILKDRIFT_DELIVERY_PAIR="$PWD/target/delivery/pair-0"
cmp "$MILKDRIFT_DELIVERY_PAIR/first.json" target/delivery/first.json
cmp "$MILKDRIFT_DELIVERY_PAIR/second.json" target/delivery/second.json
cargo test --release -p milkdrift-daemon --test two_daemon_peer --all-features \
  recovery::redirect::interrupted_pair_requires_owner_approval_before_finish -- --ignored --exact
```

In both cases a loopback relay drops the successful replies to creation
and method activation. Another client checks each receipt and exact replay.
The owner changes the shared instructions between queueing and activation.
The workflow keeps the selected generations even after a local edit.
Once the reviewer is working alone, the test changes direction, pauses
before entry and restarts with a peer outcome still unknown.
While a different workflow holds the project, another preparation can
advance the generation without entering the measurement. The test lets
that happen, checks the stale pause left no receipt and reviews the
unchanged work before submitting the pause under a fresh request ID.

The positive case publishes both traces through ordinary tasks. The owner
checks the retrieved bytes against the original files and the verifier's
frozen inputs. A passing result says only that the observations can be
compared. Finishing requires a separate approval after reviewing the
evidence. A new direction must reopen the decision.

The peer runs a pinned process with an observer credential for a separate
loopback daemon. It times a read of the first of 16 completed workflows.
Only the observation returns to the investigator as a named output. The
test compares its bytes to the peer's own record, checks the single entry
and reopens the origin to check which model steps ran. The private
`redirect-` directory retains the method origin, worker result, late read,
review and installation removal report. Check the workflow outcome and
the installation report independently. The three hosts use the daemon's
ordinary maintenance interval. Turnover tests separately force frequent
maintenance. The return test waits for the controlled response before
reading the workflow. Both steps share the same 12 seconds. With
`--nocapture`, check the elapsed time, time spent in reads and reader
start and end times. Use `RUST_LOG=milkdrift_delivery=debug` for queue timings.

An error or assertion triggers shutdown and retains the private serving
directory as well. Check `inspection.json` and `removal.json`. Removal
requires the same unblocked installation, generation and recipe with a
confirmed state. If interrupted or cleanup is unconfirmed, inspect the
installation through its owner before any further action. The measurements and
approvals are disposable and have no authority over a real investigation.

The automatic two-daemon test uses the system temporary directory for
its disposable stores. It checks recovery after stopping the process.
To compare storage latency, point `TMPDIR` at a private directory on the
volume being measured. Both managed investigations always use the selected
Linux evidence parent. Neither test simulates a power failure.

## Compare delivery traces

Build with `cargo build -p milkdrift-evidence --bin compare-delivery`. Pin a copy of the binary
in a [local process profile](../../docs/guides/local-process.md). Run `compare-delivery verify`
with `arguments` set to `["verify"]`, no substitutions, disabled stdin, unexported stream captures
and an `isolated_root` working directory. Bind the two measurement tasks' named outputs to the
profile's inputs `first` and `second`. Materialize those inputs as `first.json` and `second.json`
with `max_file_bytes` of 65,536 and `max_total_materialized_bytes` of 131,072. Declare one required
`text/plain` output named `verdict` at `verdict.txt`.

The following illustrative pair passes. Each client reports a fresh store and a populated store.
The first client's `first.json` contains both edits.

```json
{
  "client_id": "browser-a",
  "fresh": {
    "installation": "daemon-a", "fixture": "fresh-1", "workflow": "delivery",
    "actor": "human:fixture", "request_id": "edit-1", "generation": 2, "observed_generation": 2,
    "clock": "monotonic_us", "setup_us": 50, "submit_to_acceptance_us": 100,
    "queue_us": 10, "read_us": 20, "direct_read_us": 100,
    "accepted_us": 1000, "alignment_error_us": 10, "invalidation_us": 1010,
    "refresh_started_us": 1012, "refresh_finished_us": 1060, "selected_us": 1065, "rendered_us": 1075
  },
  "populated": {
    "installation": "daemon-b", "fixture": "populated-1", "workflow": "delivery",
    "actor": "human:fixture", "request_id": "edit-2", "generation": 2, "observed_generation": 2,
    "clock": "monotonic_us", "setup_us": 60000, "submit_to_acceptance_us": 200,
    "queue_us": 20, "read_us": 40, "direct_read_us": 150,
    "accepted_us": 61000, "alignment_error_us": 20, "invalidation_us": 61100,
    "refresh_started_us": 61110, "refresh_finished_us": 61200, "selected_us": 61210, "rendered_us": 61250
  }
}
```

In `second.json` the second client saw the same receipts. Its clock has a different origin.

```json
{
  "client_id": "browser-b",
  "fresh": {
    "installation": "daemon-a", "fixture": "fresh-1", "workflow": "delivery",
    "actor": "human:fixture", "request_id": "edit-1", "generation": 2, "observed_generation": 2,
    "clock": "monotonic_us", "setup_us": 50, "submit_to_acceptance_us": 100,
    "queue_us": 12, "read_us": 25, "direct_read_us": 100,
    "accepted_us": 5000, "alignment_error_us": 10, "invalidation_us": 5030,
    "refresh_started_us": 5040, "refresh_finished_us": 5100, "selected_us": 5120, "rendered_us": 5140
  },
  "populated": {
    "installation": "daemon-b", "fixture": "populated-1", "workflow": "delivery",
    "actor": "human:fixture", "request_id": "edit-2", "generation": 2, "observed_generation": 2,
    "clock": "monotonic_us", "setup_us": 60000, "submit_to_acceptance_us": 200,
    "queue_us": 22, "read_us": 41, "direct_read_us": 150,
    "accepted_us": 65000, "alignment_error_us": 20, "invalidation_us": 65200,
    "refresh_started_us": 65220, "refresh_finished_us": 65300, "selected_us": 65310, "rendered_us": 65400
  }
}
```

Use the stable daemon ID as `installation` and the submitting actor's receipt key as
`request_id`. Fixture IDs start with `fresh-` or `populated-` followed by a run label.
Use nonempty printable ASCII IDs without spaces. All fields are required exactly once.
The reader limits encoded strings to 256 bytes and field names to 32 bytes.
Both clients must display the committed positive generation. Matching numbers alone could
refer to different edits. Each store condition needs its own accepted edit.

Use whole unsigned microseconds. Record setup and submission as separate durations.
Start each client's monotonic clock before setup. Project acceptance onto that clock and
supply a positive error bound in either direction. Some instant inside those bounds must
allow setup and submission to finish by acceptance and invalidation to arrive at or after
acceptance. Record the direct read control as a separate duration after acceptance.
The refresh interval must contain its queue and read durations. Follow it with selection
and the first visible render of the observed generation. Keep timeouts and missed
observations in the investigation record. Missing values cannot pass.

The tool writes exactly `pass` without a newline on success. A rejected comparison writes
`fail` locally and exits unsuccessfully, so the adapter publishes no verdict. Use a fresh
directory for each invocation. The tool refuses to overwrite an existing verdict.
Review the original traces and calibration alongside the result. A pass means the observations
in this pair are consistent. The tool cannot authenticate them, verify the store population
or decide what caused a delay.

## Extend an observation

`application` owns child launch, bounded capture, readiness, deadlines and lifecycle cleanup.
`OwnedChild::terminate` kills and reaps for abrupt restart. `shutdown` separately checks public signal
shutdown where supported; these observations are not interchangeable. Failure retains cleanup
uncertainty, and Drop does not silently retry a failed explicit cleanup. An observation's overall
deadline includes nested daemon reads and child commands.

`http_fixture` supplies bounded loopback framing. A handler failure, panic or failed join prevents
successful fixture completion. The fixture never manufactures workflow outcomes; it is an external
capability driven by the production daemon. Backend executables and helper operations stay in Rust.

The external runner separates profile validation, generated task requests, scenario execution and
report qualification. `repository_contracts`, operational contracts and external integration tests
check different boundaries. Preserve useful failure output under the selected evidence root and
follow the [verification policy](../../docs/development/workflow.md#choose-verification-for-the-change).
The current [verification evidence](../../docs/development/verification-evidence.md) identifies
executed qualification and its limits; configured tools are not themselves passing evidence.
