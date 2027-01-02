# Connect a separately managed model endpoint

Run and secure the model server separately, or use a configured managed service.
Milkdrift sends requests to that server. It does not load weights or manage inference
memory. If your model already appears in **Models & agents**, you can
[try a task](#exercise-the-ordinary-path).

## Choose model features

Copy the [endpoint template](../../examples/local-model/openai-compatible-loopback.example.json)
to a private directory as `model-profile.json`. Set the exact endpoint, model alias
and revision. Set limits for requests and responses. The `open_ai_compatible` protocol needs the
server's chat path, commonly `v1/chat/completions`. The Anthropic mapping uses its
own profile. Declare only features the server and its
[provider mapping](../../adapters/model-provider/README.md#choose-features-the-endpoint-actually-supports) support.

- **One answer** needs `system_role` for the daemon's context. You can use a
  [previous answer](model-continuation.md) in a new task without enabling proposals.
- **Task proposals and ongoing review** also need `structured_output`. The loopback
  template leaves it out. Enable it only if the server accepts the OpenAI-compatible
  `json_schema` response format. The native Anthropic mapping refuses it.
- **Tool calls** need `tools` and separate permission for the chosen files or
  processes. A model can propose tasks without calling tools itself.

## Declare enforceable limits

Replace the template's `unknown` values for `billing` and `token_limits` before
setup. Declare `unbilled` only if you can establish that the service makes no
charge. Check the [counting contract](../../adapters/model-provider/README.md#reserve-and-settle-supported-model-usage)
against the exact tokenizer, template and provider settings. Each task starts with
a fresh, nonstreaming request for 4,096 output units. The provider must enforce
that cap including any hidden reasoning it counts, even after a disconnect.

Allow space for instructions, named inputs, tool definitions and any proposal schema.
Each text input or captured UTF-8 file can be up to 16 KiB. For a small context
window, select only relevant review sources. The review identifies each output
by its input name. The daemon still has to load and check each selected output.
If the combined request is too large, narrow the inputs or choose a model with a
larger allowance.

When planning multiple tasks, allow for the maximum time of every model call. A file-tool
loop with 16 possible calls reserves up to 17 model requests, including the final response.
At 180 seconds per request that uses 3,060 seconds of the execution grant. A second such task
would exceed a one-hour grant even if the first finished in a minute. Check the grant and
tool limits before starting another task. Elapsed workflow time alone cannot tell you whether
the next task will fit.

For a [delegated goal](../reference/control-api.md#planning-a-single-goal),
the daemon includes the planner and earlier attempts when it estimates
how many workers the model can request. With eight tool
calls, a worker that runs commands can reserve nine model requests
**and** eight process calls at their configured maxima. A workflow with
room for eight more tasks may have time for fewer. The daemon uses the
most expensive known choice that still fits, even if some workers only
write text. Before starting, choose a tool limit that leaves
enough calls to repair a failed check and enough time for later workers.
Changing the active time limit alone cannot increase the execution grant.

## Set up the first daemon

Prepare the [endpoint profile](#choose-model-features) with
[enforceable limits](#declare-enforceable-limits). In a fresh directory on the daemon host, set
`MILKDRIFT_TOKEN` to a private bearer credential. Make the same credential
available to the CLI. If the profile needs a provider credential, set
`MILKDRIFT_PROVIDER_TOKEN` separately on the daemon host.

The monetary ceiling defaults to zero. A tariff with a nonzero cost needs an explicit
`--max-cost-minor` in the tariff currency's minor units. Setup checks the maximum
cost of one call and writes the chosen ceiling into the execution grant.

```sh
milkdrift-daemon setup-model --profile model-profile.json --output daemon.toml
```

Setup refuses an existing output or adjacent data store. Review `daemon.toml`.
It uses the profile identity as the capability ID, the configured operation and
destination, and the [operator template's](../../examples/operator/README.md)
loopback listener. Keep the profile at its recorded absolute path.

The generated `controller` can manage workflows, read their artifacts and
[delegate tasks](../operations/daemon.md#delegate-a-task) to a capable model.
It has no filesystem roots, peer access or permission to authorize ongoing review.
If you want [ongoing review](../operations/daemon.md#leave-a-review-running),
configure the owner's [assessment permission](../operations/authority.md#manual-workflow-decisions)
before creating the workflow.

For multiple tasks, review the cumulative budget before starting the daemon.

```sh
milkdrift-daemon --config daemon.toml
```

Setup checks declarations locally. [Submit a task](#exercise-the-ordinary-path)
from a second terminal to exercise the endpoint and its credentials.

## Register the connection on the daemon

For an existing daemon, add the reviewed profile to `adapters.model_profiles`.
This example uses a profile beside the daemon configuration. Replace the identity
and filename with your own.

```toml
[[adapters.model_profiles]]
capability_id = "operator-model"
profile = "model-profile.json"
```

If the configuration already has `model_profiles = []` under `[adapters]`, replace that empty
declaration with the table above instead of declaring the same key twice. Grant the intended
account this capability's `model.generate` operation and its actual network, secret, budget and
trust requirements through the [operator configuration](../../examples/operator/README.md#configure-the-host-and-account).
Capability scope determines which models the account sees. The daemon checks
network access, secrets and budget again before execution.

Check the edited daemon configuration, then restart the daemon with it using the
[daemon procedure](../operations/daemon.md#configuration-and-startup). Profile changes
use a new generation. Tasks that have started keep their original selection.

## Reuse a tool helper and a second model

Suppose one computer serves a small model that can read a test log and
another serves a larger model that can suggest a fix. Register each
endpoint on the owning daemon with its own profile and capability.
Authorize both destinations for the data they will receive. Files stay
on the tool host, but a model receives the contents returned by its
tools. Its answer can repeat them.

For [one delegated goal](../reference/control-api.md#planning-a-single-goal)
on Linux, select **Tool assistant** in the project settings. Choose a
model that can use file tools. Review the folder and save. This model
may receive the goal and inspection instructions and read files anywhere
in the folder on the host, even when other workers run in Podman.
It cannot run commands or edit files in an inspection.

Try a goal such as “Find the first failing assertion in build.log and
suggest a fix.” The planner decides whether to ask the assistant. Open
the resulting tasks to see which model ran each step and what it returned.
Both models spend from the same grant. A second model adds a handoff, so
compare completion, request sizes and elapsed time on the same work
before assuming a saving. Turn the assistant off to remove the option
from future plans.

To specify exactly which model handles each task, save a [method](../reference/control-api.md#shared-methods)
with two tasks. This needs permission to edit methods. A person with
permission to use the saved method can run it under their own grant.

1. Add a text parameter for the log path. Choose the tool-capable model
   for the first task and **Read files only · Host**. Connect the parameter.
   Ask for the first failing assertion, the file and the line. The path
   tells the model where to look. Limit access separately to the folder
   it needs.
2. Select the second model for the next task and **No project folder or
   tools**. Connect the first task's `final_text` as its finding. Ask what
   to check next. That connection waits for success. The second model
   receives the answer without the first model's tool history.
3. Preview the method in the project workflow and check both models and
   their access. Queue the use. For the next log, reuse the method with
   the new path. Review changed project settings or executors before
   using a saved selection again.

Each task has its own request allowance and spends from the same
workflow grant. A fixed command can run directly without a helper.
Methods cannot add tasks to a
delegated plan with a required final project check.

## Transport and unsupported features

Use HTTPS for remote providers. Plain HTTP requires explicit loopback development
and an allowlisted host. Configure redirects and proxies explicitly. Keep credentials
in private files or environment sources on the daemon. The profile names the secret
reference. Never place credentials in the URL.

Direct model requests require the fresh session marker. Check the
[adapter contract](../../adapters/model-provider/README.md#choose-features-the-endpoint-actually-supports)
before using images, developer roles, reasoning controls or streaming. Neither
mapping accepts generic file parts.

A local refusal during preparation leaves a failed task without an HTTP call.
The daemon rechecks authority and records intent before sending. If a crash or
interruption leaves the outcome uncertain, the daemon keeps that attempt open
without retrying it. A timeout or cancellation request cannot prove the server stopped.

## Exercise the ordinary path

Open **Models & agents** or run `milkdrift --json workflow capabilities`.
In `value.authoring`, check `supports_actions` for task proposals and
`supports_assessment` for ongoing review. With just one model available, try
`milkdrift workflow start 'Write a short greeting'`. This exercises only the
answer path. The [CLI guide](../../apps/cli/README.md#from-an-instruction-to-a-result)
shows how to choose among several models and [try delegation](../../apps/cli/README.md#delegate-a-workflow).

Inspect `workflow task` for the inputs, model generation and grant frozen at start.
Use `workflow result` to check the output, usage and finish reason. Download the
artifacts if the preview is incomplete. Separate OpenAI-compatible `reasoning_content`
stays out of the answer and follow-ups. [Verify the result](result-acceptance.md)
before relying on it.

The Rust `connected-tasks` fixture tests browser integration with a controlled
endpoint. [External qualification](external-evidence.md) requires an operator-supplied
model profile and a real coding process.
