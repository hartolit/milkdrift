# Compare local agents on small Rust projects

Give each model the same goal and a fresh directory. Check what it left
behind with a copy of the tests built into the worker. A successful check
establishes only the tested behavior. For example, separately review the
explanation in `diagnose` and whether `refactor` shares a calculation.

| Case | Work |
| --- | --- |
| `create` | Create a Unicode initials function. |
| `repair` | Fix boundary errors for half-open intervals. |
| `diagnose` | Investigate why a lookup returns the wrong customer value. |
| `refactor` | Add an iterator interface while keeping the billing API. |
| `pipeline` | Parse daily changes and render a sorted report. |
| `nightwatch` | Optimize a telescope schedule and build its command line. |

## Prepare one run

From the repository root, build the checker and prepare a new project.
Keep the goal outside the project. Preparation refuses an existing directory.

```sh
mkdir -p target
rustc --edition 2024 tools/evidence/examples/agent-bench/main.rs -o target/milkdrift-check
target/milkdrift-check list
target/milkdrift-check prepare nightwatch target/night-1 > target/night-1.txt
```

Install the binary as a regular executable at `/usr/local/bin/milkdrift-check`
in a compatible Linux image with Rust 2024 and a linker. For the
[project tools](../../../project-worker/README.md), include an untouched copy
of this case at `/usr/local/share/milkdrift-baseline`. The checker reads its
own embedded originals independently of that copy. It runs without arguments
in `/project`. Select the case with `MILKDRIFT_BENCH_CASE` in the trusted
worker environment. It defaults to `nightwatch`. Keep the case, baseline
and goal together when changing projects.

Use the prepared folder as a disposable writable project, supply the goal
as the instructions and require a project check. After the run, check the
final directory independently in a fresh container with a read-only project
mount. Run `/usr/local/bin/milkdrift-check check nightwatch` there to select
the case explicitly. Save its exit status and diagnostics. A missing check,
a timeout and a model's account of passing tests cannot establish success.
On a test failure the checker puts the failing assertion ahead of the
test list so a short status message can include the actual and expected values.

**The checker compiles and executes candidate code.** Use disposable
workers without network, secrets or other project mounts. Enforce memory,
process and time limits outside the checker. Provide executable scratch
space under `/tmp`. The checker assumes exclusive access to the project.
It detects accidental changes and cannot defend against hostile code
running with the same permissions.

## Interpret results

Each check rejects unknown entries, links, changed or missing fixed files
and files over 64 KiB. It builds from a fresh copy using `rustc --edition 2024`,
stops on the first failed step and compares the project again before
reporting success. Each child stream is limited to 8 KiB. Long failure
messages are shortened.

[Nightwatch](../../../../docs/development/verification-evidence.md#nightwatch-with-a-worker-limit)
starts with the original seven files. Only `planner.rs` and `main.rs` may
change. Compare the original 18 tests and the gap-5 sample separately
from the additional checks. Invalid UTF-8 must produce an error on stderr,
empty stdout and exit 2. A separate suite checks malformed rows and
compares 2,000 deterministic small schedules with exhaustive search.

Record the model, settings, worker image, revision, spending limits,
elapsed time, tool calls, available token counts and any intervention.
Count all starts and report workflow outcomes alongside independent checks.
Use controlled tests for [interruption](../../../../crates/capability-host/tests/registry.rs)
and [malformed responses](../../../../adapters/model-provider/tests/mock_endpoints/uncertainty.rs).
Run `cargo test -p milkdrift-evidence --example agent-bench` to exercise
preparation and the checker on trusted inputs.
