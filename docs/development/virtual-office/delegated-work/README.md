# Delegate a goal and keep work in context

The owner asked for independent agent chats, a simpler path from goal to workflow
and shorter context for local models. This direct assignment ends with checked
local changes. It opens no successor sprint. Keep existing grants, controls,
review semantics, history and required evidence. Add no inference or providers.

The original base on `codex/revival-implementation` is
`2aa4e740426e23ad117c0b69abe3209ae96e3b7e`. Current checkpoint `b838ac7c` includes the
context change `d5f92e23` and both clients. Use the
[workflow](../../workflow.md) and the [orchestration](../../practices/orchestration.md),
[implementation](../../practices/implementation.md) and
[documentation](../../practices/documentation.md) practices.

## Current handoffs

- CLI chat returned local changes in `apps/cli`. Coordinator verified 90 CLI
  tests. The CLI refused an unsupported model before submission.
  A supported start reached completion with eight retained tasks, the
  original failure retained, three accepted batches and byte-identical
  receipt replay. See `integration.log`, `refusal.log`, `show.log` and `replay.json`.
- Browser chat returned local changes in `apps/web`. Chromium verified the
  delegated workflow and four review cases. One of 44 connected cases
  failed when a live update overtook an explicit refresh. Three delayed
  reads reproduced this in `conflict-before.log`. Coordinator updated the
  editor and tests. Lint, type checks, all 370 unit tests and the build
  passed in `web-client-final.log`. All 44 connected cases and four ongoing
  reviews passed in `web-final.log` and `review-final.log` on a fresh setup.
  Both fixtures exited successfully.
- Guide chat returned the root README, daemon operations and local model
  guide. Coordinator verified eight documentation contracts, two CLI
  documentation tests and unchanged default and all-feature public API
  inventories for runtime and model-provider in `contract.log`.
- Context and integration reviewers identified inherited actions, stale start
  state, retry preference and out-of-scope correction IDs. Coordinator made
  the changes in runtime, control tests and adapter. The provider and control
  suites passed before final prompt edits. Focused checks on the final edits
  passed in `tighten.log` and `final-bytes.log`. Both passed the full rerun.
- Coordinator owns shared Cargo jobs, fixtures and Git. Private evidence for
  these local changes on the original base is in `target/delegate-2GZJZfDy/`.
  The first static run failed the size check for the operations test file.
  Splitting revisions from operation entry retained all cases. Both groups
  passed together (21 cases in `split.log`). All 33 static checks passed
  in `strict-2.log` before the conflict fix. The workspace test build
  passed. The first fixtures stopped cleanly. The repeat uses private
  copies of the workspace binaries with separate ports and CPU sets.
  All 33 static checks passed again in `strict-3.log`. The workspace run
  (`full.log`) hit the five-second daemon readiness limit before one peer
  restart case connected. The four review cases passed in `review-final.log`.
  With the browser fixtures stopped, the workspace completed discovery.
  The first run passed 1,637 automatic cases, failed one on daemon
  readiness and listed ten manual cases. The peer case passed on its own
  with the original deadline (`peer.log`). The entire workspace repeated on
  unchanged executable files, two test threads, no CPU pinning and no
  concurrent browser daemons. All 1,638 automatic tests passed in
  `quiet.log` and matched all 1,648 names with the ten ignored cases in
  `quiet-list.log`. The [evidence](../../verification-evidence.md#delegating-one-goal-on-linux)
  records coverage and limits. Next preserve this packet and remove it,
  then rerun the documentation contracts.
