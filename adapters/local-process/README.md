# Local process adapter

Use this adapter to run a configured executable as a workflow task or independent invocation: a compiler, verifier, or
coding agent, for example. A `ProcessProfile` fixes the executable's bytes, arguments, working
directory, inputs, outputs, and limits. `LocalProcessAdapter` binds that profile to the machine and
advertises the resulting generation to the [capability host](../../crates/capability-host/README.md).

## Configure and follow an invocation

Begin with the [ordinary process example](../../examples/operator/README.md#configure-the-host-and-account)
and the [profile guide](../../docs/guides/local-process.md). `ProcessProfileDocument::from_json`
reads the strict profile; `LocalProcessAdapter::new` verifies the executable and canonical host
paths before producing `descriptor()`. The daemon uses this path in
[capability registration](../../apps/daemon/src/host/capabilities.rs). The adapter needs an injected
`InvocationDataAccess` and `SecretResolver`, so it can use durable inputs without knowing store layout.

The adapter also derives task-editor connector choices from that same validated profile. Input
files, stdin and named text substitutions expose their real names and byte limits; text
substitutions require inline text, while file inputs can consume selected artifacts. Output choices
come from declared files and captured streams, with missing optional files remaining optional.
The projection exposes the profile's display name and these choices, not its executable, arguments,
environment or secrets. Changing the profile still requires a new registered generation.

During preparation, the adapter materializes only configured inputs, selects the working directory,
expands argument placeholders, and freezes stdin and the environment. The runtime or serving owner
then rechecks authority and durably authorizes entry. Only the consumed prepared handle can spawn,
after rechecking executable identity. Direct inputs use their explicit selection and host-invocation
artifact owner; workflow inputs retain their exact causal manifest. Each argument template produces one OS argument. A substituted
value containing spaces or shell metacharacters stays in that argument; the adapter does not insert
a shell. The configured executable still determines how it interprets those arguments.

Isolated modes use the leased execution directory. For a fixed persistent repository,
`AuthorizedHostPath` uses the operator's configured directory. The host takes a writer claim on
that directory even for a direct invocation or a process offered to a model. Concurrent writers
need separate workspaces.

On Linux, set `working_directory` to `{"type":"project"}` to reuse one profile across selected
projects. The task must select this exact process generation and permit changes to the whole
project. The profile's read-write roots must cover both the project and the leased execution
directory. A project containing the registered executable is refused. The adapter verifies the
accepted directory identity, holds its descriptor through spawn and rechecks the selection before
launch. An unassociated task or a task with empty or read-only access cannot use this mode.

For both persistent modes, materialized inputs and declared output paths stay under the separate
leased root. A working directory selects where the program starts. It does not confine the
program's filesystem access. Use only trusted executables.

The child environment starts empty and receives only allowlisted non-secret variables and resolved
secret references. A secret-bearing profile must disable text progress streaming. Captured stdout
and stderr have exact secret-byte matches replaced before publication; declared output files remain
the executable's responsibility.

## Results and interruptions

Reader threads drain stdout and stderr through a bounded channel. Each stream has its own capture
ceiling and progress-event allowance. `ContinueTruncated` drains beyond the capture limit without keeping
the extra bytes; `Terminate` asks the monitor to stop the process. After a successful observed exit,
the adapter publishes configured captures and declared regular files through the host data port.
Missing required outputs or publication failure prevent success; undeclared files are not imported.

Cancellation and shutdown set an invocation-specific flag. The monitor owns graceful/forced
termination and the evidence used to distinguish `Cancelled`, failure, and uncertainty. On Unix it
observes the owned process group and tears down remaining descendants when the immediate child exits. Non-Unix
ownership covers the immediate child only. A PID is not recoverable process identity after daemon
restart; `RestartPolicy` describes whether the external program can safely accept the same stable key.

### Bound local cleanup without claiming descendant containment

Before spawn, the adapter creates ordinary blocking child endpoints and nonblocking daemon
endpoints. Unix uses the existing `rustix` safe `fcntl` wrapper. Windows uses `interprocess` only
to set `PIPE_NOWAIT` on synchronous pipe handles and preserve raw read errors. Its unnamed
receiver distinguishes an idle pipe from EOF, which `std`'s Windows reader conflates. It refuses a
handle unexpectedly reopened for overlapped I/O before spawning. It never uses that dependency's
flush or background limbo pool. The stdin worker owns a synchronous `File` writer rather than
calling `ChildStdin`'s asynchronous Windows write method on that handle. This keeps pipe
cancellation in the existing invocation owner, without cross-thread handle closure or detached I/O work.

Each worker checks its stop signal between nonblocking operations and bounded-channel sends.
If the runtime has already recorded a stop when the monitor sends a heartbeat
or progress message, the monitor starts cleanup immediately. It can submit
the terminal observation once termination and stream closure are proven.
Idle/full pipes and a full channel wait at most one 5 ms polling interval before checking again.
Cancellation, timeout, or overflow stops input and starts one monotonic cleanup deadline covering
the configured graceful and forced termination intervals. The monitor requests termination while
continuing bounded output collection. Ordinary parent exit starts a final-output window of
`forced_termination_ms`. EOF ends collection early; expiration interrupts the remaining readers.
The same deadline covers child/group observation; cleanup does not start another wait allowance.
As with other local deadlines, OS scheduling and individual system calls are not hard real-time
promises.

The prepared workflow duration includes the wall timeout, graceful and forced cleanup windows,
and the monitor/I/O polling margin. This reserves the complete local attempt allowance before
entry. A deadline without confirmed termination keeps the task uncertain and its reservation
retained; it does not authorize a replacement process.

The owner signals I/O interruption, requests force where still needed, polls child/group state
only until that deadline, then joins every worker before releasing the cancellation registration
and host permit. Workers close their own handles. After monitoring, cleanup collects the remaining
bounded queue and each joined reader's EOF observation so slow progress reporting does not discard
already collected final output. Failure and panic paths disconnect the channel and use the same
ownership rule, with a forced-termination allowance when monitoring has not started. There is no
blocking `child.wait()` hidden in `Drop`. If reporting failed, its original error propagates
with any cleanup failure in the bounded summary, without a replacement terminal report.
Forced cleanup retains signal, kill, and wait failures when the deadline expires without proof
of owned termination. Normal terminal cleanup metadata carries that result. During panic
unwinding, cleanup has no error return path, so the adapter retains its first bounded cleanup
failure. Health, preparation, final entry, and shutdown then refuse that generation; registering
a new generation does not resolve the old invocation's uncertain external effects.

A missing stdout/stderr EOF becomes `process_io_incomplete` with `Uncertain` status, even when the
parent exited successfully or cancellation was requested. The terminal observation separates
parent exit, owned termination, local joins, EOF, captured byte counts, and observed overflow.
Its explanation survives restart and is exposed as the attempt's `terminal_detail`; the ordinary
uncertain-work rules retain native path claims, managed holds and accepted resource charges, and
refuse unsafe duplicate retry.
Incomplete captures and declared files are not published as successful outputs. Complete output
continues to use the configured capture/truncation policy. Closing local pipes does not prove
that an escaped descendant or its external effects stopped.

This is a trusted host process with the daemon account's privileges. Staging checks do not provide
a sandbox, CPU/memory quotas, network isolation, or containment of malicious descendants. Byte
verification also leaves a check-to-spawn race; see the platform qualifications in the
[operator guide](../../docs/guides/local-process.md#execution-and-trust-boundaries).

## Change the implementation

[`process.rs`](src/process.rs) connects preparation, spawn, monitoring, and publication. Its private
children keep byte identity, [child and worker lifetime](src/process/lifecycle.rs), platform ownership,
streams, and result reporting close to the mechanism they enforce. Health rechecks byte identity
and latches failure: restoring old bytes does not revive an invalidated generation. Deploy a changed
executable with a new profile/descriptor revision.

The [process execution suite](tests/process_execution.rs) uses a byte-pinned Rust helper to exercise
literal arguments, materialization, output limits, identity replacement, lifecycle, and shared adapter
conformance. Reporting regressions hold a child and its pipes open, inject initial/progress/heartbeat
failure, and check child exit under a deadline with fallback fixture cleanup. Private lifecycle tests
hold I/O workers at completion to verify registration persists until all joins finish. Unix descendant
tests run only on Unix; passing the Windows suite does not qualify them.
