# Tool use and limited context

Base `456f5114`. Help a worker finish after long build commands and test
how much work a separate model could take on under existing grants.
Follow [orchestration](../../practices/orchestration.md),
[implementation](../../practices/implementation.md) and
[documentation](../../practices/documentation.md).

## Assignments

1. The provider owner shortens older successful command arguments only
   under pressure. Test the 331-byte overflow, the last exchange, failures,
   missing evidence, mixed calls and a refusal that still cannot fit.
   The host owner exposes a distinct temporary build action on approved
   project workers. Test model selection, refusals, shared call accounting
   and access. Both start now. Keep the durable call and result unchanged.
2. The reviewer maps two-model delegation to configured capabilities.
   The coordinator checks an ordinary tool task and a second model using
   its named answer with controlled endpoints. Cover input isolation and
   refusal. Assess project defaults separately. No global delegation,
   infrastructure, new permissions or extra inference in this assignment.
3. **Final acceptance prompt · coordinator.** Check the integrated tool
   catalog and request budget through their callers, review changed
   public surfaces, run the [full gate](../../workflow.md#full-local-gate)
   and record the evidence and limits. Stop after this review.

## Handoffs

Shared checkout. The coordinator owns Cargo jobs and commits. Evidence
goes under `target/tool-context-dmYADmcR`.

- The provider owner returned the history reduction in `adapters/model-provider`.
  The coordinator confirmed four unit cases and twelve mock tool loops in
  `provider1.log`, including a 331-byte deficit and a one-byte refusal.
- The host owner returned build selection in `crates/capability-host`.
  The coordinator confirmed 24 model loop tests in `host1.log`. With
  the last mixed catalog case all 25 passed in `host2.log`. Five
  planner guidance cases passed in `planner.log`.
- Reviewer identified per-task model selection and a single-model compact
  plan. Coordinator confirmed both in the control reader. The new
  two-endpoint test in `apps/daemon/tests/control_plane/model` omitted
  the success predicate in `model1.log`. Corrected. The retry in
  `model2.log` overlapped the host edits. The ordinary pair passed
  in `model3.log`. Moved to `methods/handoff.rs`, the same steps passed
  again with a second log through a saved method in `model4.log`.
  The combined model, method and direction suites passed all 23 cases
  in `models2.log`. The coordinator compared default and all-feature
  public surfaces for the provider, host and runtime to `456f5114`.
  The six reports have no differences in `api.diff`.
- Coordinator integrated the provider at `7d95a345`, the host and
  planner at `f782930c` and the method case at `6451c9a3`. In
  `strict1` Clippy rejected two canonical JSON comparisons. Independent
  review found the direct worker's extra instructions could hide model
  options. The coordinator reproduced this in `sibling-red.log` and
  tightened model inputs for both attached worker versions.
  In `focused2.log`, 26 host cases, four history cases, twelve model
  tool loops and focused Clippy passed. At `cedbc3db`, the six API
  comparisons again had no differences in `api2.diff` and all 33
  static checks passed in `strict2`. In `gate.log` 1,742 passed and
  ten manual cases were ignored. The coordinator compared test names
  with `gate-list.log`, counting the nested environment test once.
  All 1,752 matched. No physical two-machine test or new model trial
  was run. Eight repository and two CLI documentation cases passed
  in `docs.log`. Archive this assignment and recheck the final links.
