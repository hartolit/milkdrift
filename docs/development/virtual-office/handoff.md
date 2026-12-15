# From a brief to a follow-up

Keep this file current across chats. Start with the [repository instructions](../../../AGENTS.md)
and their reading order. [Status](../../product/status.md) owns current capabilities and limits.
The [roadmap](../../product/roadmap.md) scopes this work separately from the abandoned sprint.

## What changed in the plan on December 15

The owner wants to return after time away and continue meaningful work without relearning the
controls. The first plan stopped at producing a result. Reviewing the working browser showed that
the answer still appeared twice inside a narrow panel. Continuing meant drawing a connection or
writing an edit document. Both required understanding the internal representation of a workflow.

The test for this assignment is now a complete round trip. Give Milkdrift a manifest, close the
client, find the answer on return and ask which dependency deserves attention. Check that the next
task uses the original answer and that the operator can still inspect the evidence. Keep the graph
for work where the relationships matter. A separate chat engine or another configuration wizard
would introduce a second way to control the same tasks.

## Changes in this checkout

Work is on `main`, based on `bf7f74d0`, on top of extensive uncommitted cleanup that predates
this assignment. Review those changes separately when preparing commits. No live service or
existing store was migrated.

- The [first model setup](../../guides/local-model-endpoint.md#set-up-the-first-daemon) writes a
  fresh configuration from a reviewed endpoint profile. Setup and runtime share the profile
  reader and resource requirements. Credentials stay separate. Existing installations still need
  operator configuration and a restart to add connections.
- The [browser](../../../apps/web/README.md) opens a focused first task with the title and
  optional controls tucked away. A missing executor preference requires another choice. Returning
  to a single task exposes progress or **Read result** directly. The reader separates the model's
  answer from response details. **Follow up** creates a linked draft. **Add task** sends it.
- The [CLI](../../../apps/cli/README.md#from-an-instruction-to-a-result) supports `workflow start`,
  single-task `workflow result WORKFLOW` and `workflow follow-up`. The latter submits immediately.
  Supply a stable command ID and check the receipt after a lost reply. Each new edit reads the
  current workflow generation, so resubmitting after acceptance may conflict.
- Both clients connect an available named answer or sole text output. The new task gets an
  artifact reference and a dependency. It receives no inherited tools, paths or proposal policy.
  The original model can be reused at the same generation. Another executor requires a choice.
  Several tasks require choosing the producer. Keep failure handling explicit.

The dependency audit also required lockfile updates. The versions and evidence live in
[verification evidence](../verification-evidence.md#first-workflow-and-result).

## Where to continue

Measure the time from submitting an edit to seeing the accepted work before adding more controls.
The connected browser's two-client stale-edit case took 40.7 seconds end to end on one passing
run. That includes setup and several actions. An earlier run timed out waiting for the accepted
task to appear. Compare a fresh daemon with one that has history, and separate daemon read time
from the browser's stream refreshes. Start at `observe`, `refreshObserved` and `readSelection`
in [App.svelte](../../../apps/web/src/App.svelte). The cause is still open.

1. Try a real brief twice with an operator-qualified provider. Record the first point where a
   person or agent has to look up a setting, copy an ID, or ask what can proceed. The setup path
   still assumes someone knows how to review a profile and its limits. Controlled tests cannot
   answer whether a new operator can do that successfully.
2. Try a demanding variation with a successful answer, a failed producer, a blocked consumer and
   a human decision. Reconnect from a second client. Evaluate whether the next action and its
   consequences are apparent before adding more controls. Multi-task work still opens on the graph.
3. Use those observations to choose the next small assignment. If it is repeated setup, investigate
   the existing-daemon path. If it is repeated work, identify the smallest useful saved method
   from two real runs. Cross-machine placement, projects and defaults still need separate decisions.
   Preserve provider independence and the existing daemon protections.

## Verification

Use [verification evidence](../verification-evidence.md#first-workflow-and-result) for the local
Linux checks, test reports and limits. Real-user acceptance, model quality and a deployed
multi-computer journey remain open. Update this handoff when the next decision changes.
