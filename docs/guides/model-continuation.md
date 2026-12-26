# Use a previous result in future model work

Open **Read result** in the browser, then choose **Follow up** to draft a question based on
the answer. From the CLI, submit it directly with `milkdrift workflow follow-up WORKFLOW 'Compare
the alternatives in this answer'`. Add `--from TASK` for a workflow with several tasks. See the
[CLI guide](../../apps/cli/README.md#continue-from-an-answer) for selecting a different model and
recovering a receipt.

Manual follow-up requires no automatic proposal permission. Check **Models & agents** or
`milkdrift workflow capabilities` before assigning work that requires a tool. A model that
only returns an answer can explain how to run a command. It cannot run it. If an earlier
task failed before entry because the model could not propose work, create a correction
with proposals turned off or choose a compatible model. The first attempt stays visible.

Ordinary daemon model tasks create fresh requests from accepted instructions and explicitly named
inputs. The daemon offers the shortcut to editors when it can identify a readable
answer. The shortcut binds that named text output using `task_output`. To choose a different output,
connect it on the canvas or in a typed edit. To examine a failure, use `settled_outcome`.
The daemon checks the dependency and
captures the selected artifact identity when the new task starts. A later correction does not rewrite
that selection; redirect an unstarted consumer explicitly when adopting the correction.

Only the selected evidence follows the task. Tool messages stay within one invocation.
For independent execution, supply the inputs directly and include
`"session": {"type":"fresh"}` in the request, as in the
[direct example](../../examples/operator/direct-model-task.json). A missing or different
session marker fails before provider entry.

Use `milkdrift workflow task WORKFLOW TASK` to inspect frozen inputs and
`milkdrift workflow result WORKFLOW TASK` to inspect the retained result. The
[task API](../reference/control-api.md) owns binding and atomic change shapes. The
[model adapter](../../adapters/model-provider/README.md) owns provider feature negotiation and
content materialization; the [local endpoint guide](local-model-endpoint.md) explains configuration.
