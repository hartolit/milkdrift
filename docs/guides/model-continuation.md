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

This is explicit evidence selection. It does not recover a provider session or silently copy prior
conversation. The retired graph context-manifest continuation path is described historically in
[ADR 0051](../decisions/0051-daemon-task-workflows.md); it is not an ordinary task operation.
Independent direct model execution accepts fresh requests and refuses provider-managed or explicit
continuation sessions before HTTP entry. The generic model request contract does not imply every
variant has a maintained execution path.

Use `milkdrift workflow task WORKFLOW TASK` to inspect frozen inputs and
`milkdrift workflow result WORKFLOW TASK` to inspect the retained result. The
[task API](../reference/control-api.md) owns binding and atomic change shapes. The
[model adapter](../../adapters/model-provider/README.md) owns provider feature negotiation and
content materialization; the [local endpoint guide](local-model-endpoint.md) explains configuration.
