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

- Image owner returned the bounded copy and tests at `ac67bc30`. The
  coordinator confirmed 12 passes and built the offline image. A temporary
  compile, an overwrite in the copy and a refused absolute write all
  left the owner file and project unchanged.
- Managed worker owner corrected the test borrow. The managed suite
  passed. The coordinator updated result wording and fixed a missed test
  caller, then confirmed 21 worker tests in `focus5.log`. Eight live CLI
  commands on the final build produced the expected results, including
  a refused write to the original. Each artifact was fetched by ID.
- Recovery owner returned the diagnostic retention logic. The coordinator
  confirmed all 21 model loop tests on the integrated host at `be349bab`.
- Coordinator checked the planner, checked admission and mock endpoints.
  Public API comparison found the approved recipe flag and the input
  schema constructor. At `2cf907d2` independent review found a misplaced
  option could be ignored. The coordinator fixed the input reader and
  confirmed 22 worker cases in `focus6.log`. The image owner tightened
  duplicate tool arguments at both provider boundaries. The coordinator
  confirmed 46 mock endpoint and 30 provider library cases, rebuilt the
  daemon and checked preview and generation refusal. The first static
  run passed on earlier inputs. Repeat it with all changes, then run
  the workspace tests and listing before inference.
