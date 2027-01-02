# Temporary builds and recovery

Start at `1e856aa0`. The [previous trial](../../verification-evidence.md#nightwatch-with-stable-task-inputs)
left a binary that the final verifier could not remove. Make an isolated
build available to a project worker without changing the project's usual
access, treating extra files as acceptable or adding a cleanup operation.
Use [orchestration](../../practices/orchestration.md),
[implementation](../../practices/implementation.md) and
[documentation](../../practices/documentation.md).

## Assignments

1. The image owner adds a bounded temporary copy to the project helper.
   The managed worker owner implements `temporary: true` on an attached
   worker command. The source mount must be read-only for that call.
   Test ordinary commands, relative executables, pre-existing files,
   failures, missing attachments, overflow and mount mismatches.
2. The recovery owner improves check feedback and preserves a bounded
   prior diagnostic under pressure. The coordinator connects planning
   and model tools to the new command and reviews adoption. Test mixed
   workers and refusals. Keep the final receipt on the submitted tree.
3. **Final acceptance prompt · coordinator.** Compare public surfaces,
   run the [full local gate](../../workflow.md#full-local-gate) and exercise
   success and refusal with an installed worker through the daemon.
   Repeat one fresh delegated Nightwatch goal with the same model, one
   65,536-token slot and eight calls per task after builds. Check the
   submitted tree independently. Report whether the model chose the
   temporary option. Remove the disposable installation and stop.

## Current handoffs

Shared checkout. The coordinator owns Cargo and commits. Evidence lives
under `target/scratch-WfIDtodn`.

- Image owner is implementing the scratch command. Next test the helper.
- Managed worker owner is handling the read-only mount and command. Next
  run worker tests and check the prepared scope before and after entry.
- Recovery owner is handling check feedback. Next run the model loop tests.
- Coordinator is capturing baseline APIs. Next check planning, tool
  descriptions and installation against the managed command contract.
