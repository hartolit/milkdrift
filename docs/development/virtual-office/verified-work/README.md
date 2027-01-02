# Verified work

The owner asked for the three proposed work areas together, starting
from `283a3039`. A person should be able to submit an objective and
leave a local model to change and check a project within a fixed budget.
Use [orchestration](../../practices/orchestration.md),
[implementation](../../practices/implementation.md) and
[documentation](../../practices/documentation.md) throughout. The prior
[product review](../../practices/cohesive-review.md) identified lost
requirements, long tool turns and completion without checking the work.

## Assignments and checks

1. **Verify the work.** The coordinator owns host entry, command evidence,
   daemon and thin client integration. A checked task can pass only on
   the configured worker's actual check. Failures get a bounded chance
   to recover. Protect uncertain effects. Check host and CLI tests, client
   checks and a browser refusal and recovery. The handoff agent owns
   named workers and retries under control and runtime. Exercise admission,
   restart, refusal and goal preservation in model admission tests.
2. **Reduce local model work.** The project tools agent supplies a Rust
   worker program for inspection, precise editing, changes and checks.
   Exercise path, size, edit and check failures. The coordinator owns its
   model interface and compact feedback with process and request tests.
   Use ordinary scoped steps and the same call ceiling. No new inference.
3. **Consolidate and measure.** The coordinator removes unused acceptance
   exports after checking consumers and compares both API inventories.
   Keep live store readers. The benchmark agent supplies independent Rust
   cases in the evidence package with clean starts, real checks and
   negative controls. Check the example and use it in a disposable image.

**Final acceptance prompt · coordinator.** Compile combined callers, run
the [full gate](../../workflow.md#full-local-gate), then try five clean
Nightwatch starts with the same model, a single 65,536 token slot and
unchanged spending limits. Target four independently passing runs with
no intervention. Compare available local models and settings under the
same conditions where supported. Record failures, incomplete comparisons
and elapsed times. No deployment, push, live store conversion or changes
to the allowed model families. Stop after review and cleanup.

## Current handoffs

The integrated checkout at `978b2f2f` includes the tools and checker
(`bcd29155`), host boundary (`cd7bc8e2`), handoffs (`d5d54433`) and
clients. Seven worker tests, six checker tests, five host cases, 135 control
cases and the CLI suites passed in focused runs. All 376 web tests,
type checking, lint and build passed. No live model was involved in these.
The pinned image rejected a clean starter and passed a corrected control.
The initial static run found formatting and an oversized source file.
Both were addressed before the final build.

The [integrated evidence](../../verification-evidence.md#checked-project-work-on-linux)
records the full gate on the original and revised implementations,
the API comparison, browser and CLI coverage, controls and live outcomes.
The final diagnostics at `4a24db69` were checked again in a clean image.
The browser suite used real daemons with controlled models. The interactive
browser host was unavailable for a live checked task. Private evidence is
in `target/verified-Mhp52lFj`.

The performance target remains open at one independently verified pass
out of five. A separate delegated result passed after independent checking.
Keep the two paths separate in the evidence.

## Checked delegation

The owner authorized carrying the check through a finite delegated goal.
Start from `011e8448`. Follow the linked practices above and
[ADR 0054](../../../decisions/0054-continuous-workflows.md).

1. **Contracts and protection.** The coordinator owns blueprint,
   protocol, daemon mapping, planning context and generated bindings.
   The runtime agent owns durable protection, admission and settlement.
   Preserve existing requests and check refusal of unverified completion,
   replacement, lost responses and stale project choices.
2. **Handoff and clients.** The control agent owns expansion, project
   resolution and admission regressions. Exercise the original goal,
   retries, dependencies and independent worker evidence. The client
   agent owns both thin clients and checks accessible settings, preview,
   submission and honest evidence. Build against the shared policy.
3. **Final acceptance prompt · coordinator.** Compile combined callers,
   compare both API inventories, run the [full gate](../../workflow.md#full-local-gate),
   client suites and a live Nightwatch trial. Check the final project in
   a fresh container. Record actual behavior and limits. Run one model
   with one 65,536-token slot and no extra server prompt cache. Keep heavy
   builds separate from inference.

**Current handoffs.** The combined revision is `459f4d2b`. Logs live under
`target/delegation-G599C6cD`.

- Runtime and control returned the checked planner, worker and page
  protections. The coordinator confirmed all 13 checked admission cases
  in `budget.log`, including partial adoption, restart, the last affordable
  worker, stale settings, and method and review preview refusal. The
  coordinator also verified preview and rejection of an old project version
  through the CLI against the disposable daemon.
- Clients report 94 CLI and 388 web tests passed with both workflow
  fields, correction redirects, lint, type checks and production build.
  The coordinator confirmed all 51 Chromium journeys with the integrated
  binaries in `browser-suite.log`. Both fixture daemons are stopped.
- The coordinator confirmed protocol, blueprint and runtime unit tests.
  The first static run overlapped the new read field and flagged indexing
  and module size. The five correction and 30 repository cases passed
  after separating receipt handling and grouping the adoption tests.
  The coordinator reviewed both final API inventories and confirmed
  all 33 static checks in `strict2`, 1,708 passing cases and ten ignored
  from 1,718 listed in `gate.log` and `gate-list.log`. Both Nightwatch
  controls produced the expected results. The interactive browser host
  was unavailable. The coordinator submitted one CLI request, verified
  unattended completion and checked the final folder independently
  (`check1.log`). After restart the check result and receipt were readable.
- **Coordinator return.** The new read fields require coordinated protocol
  negotiation. At `b50339e4` the coordinator verified the same exact
  receipt, workflow, worker definition and check bytes under Control
  3.25. Web checks, lint, 388 unit tests, production build and all
  33 static checks passed. The coordinator confirmed 1,708 passing cases
  and ten ignored in `gate25.log` against `gate25-list.log` and 51
  Chromium journeys in `browser25.log`. Re-export matched. The test
  services are stopped and the disposable installation removed.
  [Evidence](../../verification-evidence.md#checked-delegation-on-linux)
  records one delegated success. The earlier reliability target remains
  open on the roadmap. Preserve this packet, close the assignment and
  repeat the documentation checks.
