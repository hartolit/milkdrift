# 06 · Unattended assessment and Linux pickup

**Complete through `e8b2a6e3` on Windows.** The
[focused evidence](../../verification-evidence.md#unattended-assessment-and-return)
covers both unattended runs, a direct browser return and CLI decision checks.
Control 3.18 and physical 44 are current. Use the
[offline procedure](../../../operations/daemon.md#convert-a-stopped-task-store)
for earlier stores. The measurements cover terminal refresh only.

## Resume on the disposable Linux machine

> Continue Milkdrift Sprint 2 as sole orchestrator on
> `codex/revival-implementation`. Follow [AGENTS.md](../../../../AGENTS.md)
> in order, then the [orchestrator instructions](orchestrator.md), the
> [packet rules](README.md#rules-for-each-prompt) and [07](07-project.md).
> Start 07 now. Finish 07, [08](08-method.md), [09](09-podman.md) and
> [10](10-acceptance.md) in order with their assigned verification.
> The owner superseded the pause after 03. Defer the broader crate review
> until after Sprint 2. Skip general planning and approval rounds. Keep
> commits local for the owner to transfer. Stop only for a genuine blocker or the end of this sprint.

Check Git status and history first. Preserve newer work. Expect the handoff
commit above the tested revision. Check that `git show -s bbae7a6f` resolves
the historical project implementation for comparison in 07 and 09. Keep
the active branch checked out. Rebuild tools and recreate private fixtures
under ignored `target/`. No Windows state is needed.

Delegate independent implementation to parallel agents in fresh contexts
with exclusive paths. The orchestrator owns shared contracts, coordinates
changes, runs Cargo serially and commits reviewed changes regularly. Exercise
the clients directly. Preserve the simple first task and ordinary follow-up.
Keep decisions on the shared daemon path and require explicit scope for
new access. Use release builds for large storage inspections and cost evidence.

The owner confirmed a disposable Linux host. Start by tracing folder
resolution through selection, preview, preparation and entry for both
manual and automatic work. Verify against real disposable directories.
Check the [managed prerequisites](../../verification-evidence.md#managed-linux-installations)
before 09, including user systemd, rootless Podman and the approved local
image. Keep live resources out of the tests. Follow up the non-Unix
process lint and Windows managed warnings recorded in [05](05-handoff.md)
in their owning assignments. Only 10 owns the full gate and integrated journey.
