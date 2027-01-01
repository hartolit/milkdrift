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
The assignment stops at review. Keep the two paths separate in the
evidence. The coordinator owns this handoff pending a scope decision.
