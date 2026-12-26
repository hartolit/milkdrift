# Verification evidence tools

This unpublished Rust package exercises product APIs and actual binaries. Use a lane whose
observations support the claim being made. Product crates never depend on the evidence harness.

| Tool | Purpose |
| --- | --- |
| `strict-checks` | Compiler, Clippy, feature, dependency, repository and redacted secret checks with retained command status. It runs no product scenarios. |
| `connected-tasks` | Two isolated production daemons, a trusted input-dependent Cargo report process and controlled model endpoint. `serve` supports the browser journey; `check` runs a finite CLI/public-client/restart scenario and verifies cleanup. |
| `milkdrift-external-evidence` | Real coding-process/model interoperability through ordinary daemon tasks, corrective work and strict redacted schema-2 reports. Explicit fixture mode never qualifies. |
| `operational-evidence` | Bounded storage, queue, observation and shutdown measurements through maintained owners. Platform-specific observations identify their platform. |
| `core_paths` | Timing selected maintained storage, capability and daemon paths; measurements are not correctness budgets. |
| `mutation-evidence` | Whether focused tests detect particular implementation mutations. A baseline failure, timeout or unrelated fixture failure does not qualify a mutation as caught. |
| `evidence-process-helper` | Deterministic native process behavior used by tests; it is never a real coding-agent qualification. |

The connected fixture converts canonical native directories to durable grant roots at setup.
It checks successful daemon exit after SIGINT on Unix or closure of the supervisor's private
stdin pipe on Windows. A forced exit cannot satisfy this check.

Build the production binaries before actual-application scenarios. Choose a fresh ignored output
root or private external directory and preserve existing stores. The connected browser setup is:

```sh
cargo build -p milkdrift-daemon --bin milkdrift-daemon -p milkdrift-evidence --bin connected-tasks
cargo connected-tasks serve --root target/connected-browser --daemon target/debug/milkdrift-daemon
```

The owner writes a private `browser.json` only after both daemons are ready. Supply its absolute path
as `MILKDRIFT_BROWSER_CONFIG` to the [web browser suite](../../apps/web/README.md). The fixture's
`control --root DIRECTORY` subcommand requests bounded restart/crash/stop actions from its live Rust
owner. Tokens and private request bodies must not be printed or retained in browser traces.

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

For a run with actual starts, use the same command with `baseline --active`
and a fresh root. The controlled model receives the preceding published
answer. A separate pair of concurrent processes supplies a repair and a
neighboring result. The driver checks rejection of a failed correction,
adoption of the successful correction and the reader's frozen input.
One consumer stays pinned through each set of withdrawals and a restart.
A separate test operator previews a one-second period in this disposable
store, approves it and restores 30 days after the eligible withdrawals
expire. The first collection stops partway through and resumes on restart.
After resume, the consumer waits for an input while the client stays idle.
The driver also checks service beside busy workers, cancellation, receipt
exhaustion and protected controls. Use a release build for cost comparisons.

The private `active.json` includes the raw observations. For tasks ready
at admission, the difference between the creation and start timestamps
measures scheduling delay. Input waits are separate. The time from local
submission to first observation includes transport and polling. The driver
checks that the idle generation stays fixed. The private `workflow-cost.json`
separates owner wakeups, workflow turns and selections. Commit events
count redb file transfers since the previous workflow commit. These include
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
The cases cover a paged graph, a rejected follow-up proposal with a separate human wait, and a failed
historical producer whose undeclared report can be redirected to a compatible correction. Real Rust
processes publish the correction files. The oversized case exceeds the original evidence declaration;
it does not manufacture a successful artifact above the runtime's aggregate task-output allowance.
This mode also configures a second actor on each daemon with workflow inspection but no project
folders or access to internal artifacts. A captured private source lets the browser prove that a
valid connection can show a restricted source and refuse its reuse without exposing the content.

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
