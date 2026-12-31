# Milkdrift

Give a configured model or trusted process a task, close your browser or terminal and come
back from another client. The Milkdrift daemon keeps accepted work running within your
permissions and limits. People and agents use the same public API through the standalone
Svelte client, CLI or their own tools. Models and tools run outside the core.

## Run your first task

Connect to a running daemon with its address and your credential. If you need a daemon,
start with the [first model setup](docs/guides/local-model-endpoint.md#set-up-the-first-daemon).
In the [browser](apps/web/README.md#start-with-a-goal), choose **New workflow** and describe the outcome.

| What you want | What to choose |
| --- | --- |
| One answer | Choose **Start workflow**, then **Read result** when the task finishes. You can follow up on the answer. |
| A model to plan and add tasks | Select [**Delegate this workflow**](docs/operations/daemon.md#delegate-a-task) before starting. Accepted tasks can run without asking again. |
| A reviewer to decide what to try next | Start a task, then [set up ongoing review](docs/operations/daemon.md#leave-a-review-running). You choose the evidence and round limits and decide when to finish. |

For one answer in a terminal, try this from a Rust project with one model available.

```sh
milkdrift --json workflow start 'Summarize this project manifest' --text-file Cargo.toml
```

The receipt identifies the workflow and task. Use `milkdrift workflow result WORKFLOW_ID` to read
the answer after the task finishes. To let a capable model add work, use
[`workflow start --delegate`](apps/cli/README.md#delegate-a-workflow).
When you [return](docs/operations/daemon.md#return-to-a-workflow), check what ran and where
the daemon needs a decision.

## Try the controlled fixture

Build the executables and the Rust connected-task harness.

```sh
cargo build -p milkdrift-daemon --bin milkdrift-daemon -p milkdrift-cli --bin milkdrift -p milkdrift-evidence --bin connected-tasks
cargo connected-tasks --help
```

Follow the [Svelte README](apps/web/README.md) for setup and browser tests. The harness uses
an empty directory you select, loopback ports and a trusted Rust process that reports the targets
and dependencies in a supplied Cargo manifest. It also provides a controlled model endpoint
for transport tests. The harness leaves task creation and completion to the normal workflow.
Submit tasks through the browser or the same public CLI.

```sh
milkdrift --endpoint http://127.0.0.1:9734/ --token-file /private/operator.token --json workflow capabilities
milkdrift --endpoint http://127.0.0.1:9734/ --token-file /private/operator.token --json workflow list
milkdrift --endpoint http://127.0.0.1:9734/ --token-file /private/operator.token --json workflow create task-request.json
milkdrift --endpoint http://127.0.0.1:9734/ --token-file /private/operator.token --json workflow receipt REQUEST_ID
milkdrift --endpoint http://127.0.0.1:9734/ --token-file /private/operator.token --json workflow show WORKFLOW_ID
milkdrift --endpoint http://127.0.0.1:9734/ --token-file /private/operator.token --json workflow task WORKFLOW_ID TASK_ID
milkdrift --endpoint http://127.0.0.1:9734/ --token-file /private/operator.token --json workflow result WORKFLOW_ID TASK_ID
```

Use the endpoint and private credential file from setup. Never paste a token into an
argument, URL or repository file. If a reply is lost, look up the original request ID or
discover the workflow. Reusing the ID with changed content conflicts. See the
[operator examples](examples/operator/README.md) for setup without the harness.

Use a fresh directory for this trial. Leave existing services and their data alone.
For an upgrade, check the [supported store formats](docs/reference/versions.md) and
[offline conversion procedure](docs/operations/daemon.md#convert-a-stopped-task-store).

## Read the repository

- [Vision](docs/product/vision.md), [current capabilities and limits](docs/product/status.md)
  and [roadmap](docs/product/roadmap.md)
- [Architecture](docs/architecture.md), [independent execution hosts](examples/operator/README.md#independent-execution-hosts)
  and [managed resources](docs/operations/managed-linux.md)
- [Documentation index](docs/README.md)
- [Development workflow](docs/development/workflow.md)

Contributors start with [AGENTS.md](AGENTS.md). Milkdrift is licensed under either
[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your option.
