# Project tool assistant

Base `0c2c14cb`. A project owner can choose a model once for read-only
inspection. A single-goal planner can assign an inspection without
guessing the model's name or delegating the final check. No implicit
inference calls, automatic replacement, remote setup or elevated access.
Follow [orchestration](../../practices/orchestration.md),
[implementation](../../practices/implementation.md) and
[documentation](../../practices/documentation.md).

## Assignments

1. The coordinator owns the optional typed selection, wire changes,
   daemon and CLI. The web owner implements the project choice and
   review. Check default and stale settings, access, preview and replay.
2. The runtime owner offers an affordable assistant step and verifies
   its model generation, read-only scope and checked plan boundaries.
   The control owner resolves the reviewed selection and expands the
   step. Exercise ordinary, checked, denied and changed selections.
   Start these in parallel with the clients using the shared contract.
3. **Final acceptance prompt · coordinator.** Check controlled endpoints
   in the daemon, compare public surfaces, run the web checks and
   Chromium journeys and the [full local gate](../../workflow.md#full-local-gate).
   Record coverage and any limits on real model or hardware comparisons.
   Close the assignment without another sprint.

## Handoffs

Shared checkout. The coordinator owns Cargo, generated clients and
commits. Evidence goes under `target/tool-assistant-cmFB9fJ7`.
- **Coordinator, shared settings and clients.** Control 3.26 and the
  optional selection passed 57 contract and client cases in `wire.log`.
  The first CLI case exposed a generic error. The second showed that
  the planner retains its own tools. After adding recovery guidance
  and checking the actual file exchange, all eight cases passed in
  `daemon3.log`. The coordinator verified the same eight cases with
  replay conflicts and smaller main-model request totals, byte-identical
  generated TypeScript and ten documentation checks in `check-final.log`.
  Client and endpoint work landed at `261facd6` and `72714c3c`.
- **Runtime and control owners.** The coordinator confirmed 20 runtime
  tests in `runtime-focused.log` after the test borrow fix and typed
  batch compatibility correction. All 14 control unit and 149 admission
  tests passed in `daemon3.log`. Both crates landed at `261facd6` and
  passed again as part of the full workspace gate.
- **Web owner.** The first full run passed in `web.log`. The two-client
  recovery and clearing case passed in `browser1.log`. The coordinator
  confirmed type checking, lint, all 393 unit tests and an identical
  production build in `web-final.log` for `1870f111`. All 51 Chromium
  cases passed using private executable copies. The coordinator stopped
  both daemons through the harness. See `serve1.log` and `browser1.log`.
- **Coordinator, integration.** Default and all-feature comparisons in
  `api2.diff` show only the two project selection types, settings fields
  and blueprint helpers. Static checks passed in `strict1` during the
  final test edits. All 33 checks passed again on `645f28a6` in
  `strict2`. The workspace gate in `gate.log` and `gate-list.log`
  reconciled 1,752 passes and ten ignored manual cases with 1,762 listed.
  The coordinator reviewed the [evidence](../../verification-evidence.md#project-tool-assistant-on-linux).
  After the documentation checks, preserve this packet and remove it from
  the active office. The [whiteboard](../whiteboard/discussions/product-model/authoring-and-control.md)
  keeps the real two-host comparison open. No successor sprint is assigned.
