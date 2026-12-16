# Repeating a comparison and choosing where it runs

These are proposed decisions for [the same workflow](decision.md). The user should be able
to repeat a way of working without having to duplicate execution settings or authority.

## Inputs and reusable work

Keep one generic task. Instructions can be written before their inputs exist. A named input
can select supplied text, a captured file, an exact published output, a declared future output
or a settled outcome. A required missing value waits. Empty text and explicit absence differ.
Each edge states its predicate independently. An ordering edge carries no value. A required
successful output remains required beside an optional or settled binding from the same producer.
Check cycles, accepted producer contracts, publication, type, size and permission before use.
Pin selected sources and freeze resolved values at start. Refuse an unavailable historical source
without guessing a newer substitute.

For repeated investigations save **Compare delivery**. It accepts a report and a fixture choice,
calls a reusable calibration procedure, starts a pair of measurement tasks and passes their
named outputs to a reviewer. One rule can be a named instruction fragment such as “report clock
error” applied to an ordinary task. A rule requiring verification is a check on the workflow.
Pasting that text into the reviewer prompt cannot enforce it. For a one-off instruction prefer
a project Markdown file. Save a method when multiple users or queued uses need a later owner
correction or repeated wiring.

- The daemon stores a versioned template with typed parameters, ordinary task definitions,
  local names, nested references and named exports. Check save authority separately from use.
  A consumer cannot mutate shared content. Users can inspect the current content and affected
  queued uses. An authorized update creates a new generation. Protect references from queued
  uses and saved parents against deletion. Refuse cycles and report incompatible queued uses
  without rebinding them.
- Queue a use by stable ID with bindings, expected interface, purpose, permitted capability and
  effect envelope and explicit activation prerequisites. The use waits until those prerequisites
  and required entry parameters are available. Child-specific late inputs may remain open.
  A preview shows the present version and warns that activation uses current content. Activation
  competes with pause, redirect and edit under the workflow and template generation guards.
- At activation resolve the latest permitted root and nested definitions in one consistent
  snapshot. Recheck access, interfaces, defaults, project selection, cycles, permitted effects,
  protected checks, budgets and source pins. Start with depth 8, 256 visited references, 1 MiB
  combined content and 32 resulting tasks per activation to fit the ordinary batch. Check each
  bound while traversing. Reject hidden side effects, new permissions, recursion and partial
  expansion. If the interface changed, show which parameter to rebind, replace or withdraw.
  If a generation races, retry a bounded fresh resolution before any acceptance or wait for review.
- Use one deterministic activation identity per queued use. Commit the selected versions, content
  digests and immutable source snapshot, local alias map, exports, dependency rewrites, new tasks,
  charges and receipt together. A lost response or restart finds that acceptance before fetching
  current templates. The group has no scheduler, budget or authority. Downstream work waits on
  real child predicates. A later top-level use resolves again.
- Editing a copied unstarted task appends a local version and revalidates every affected export,
  check and future consumer. Keep original provenance and all prior accepted versions. A failed
  child requires real repair or a decision. A label such as “method complete” can never satisfy a
  failed check. Retain the snapshot as long as protected work needs it. Cross-daemon template
  distribution and a shared service are unnecessary here. Future sharing would require an explicit
  authorized copy with fresh local references and no grants or secrets.

## Project files and tools

One daemon owns the workflow. A text investigation can start without a folder. For continuing
work a project optionally registers a named existing permitted folder on that daemon and guarded
default execution settings. Group unassociated work visibly. An explicit association changes
organization and defaults for new work. It cannot change a queued selection or confer access.
Keep captured client text distinct from native paths. The owner can create folders outside
Milkdrift with ordinary tools. Defer in-product directory creation and its extra uncertain
filesystem operation until attaching a prepared folder proves inadequate.

Require actor-filtered discovery, explicit access, stable canonical directory identity and alias
checks including protected operator roots. Check before preparation and entry. A moved or replaced
root blocks. Unregister only unused registrations and preserve files. Distinguish inherit from
explicit empty tool access. On submission bind the reviewed project generation, effective access,
location and configured capability. Text edits preserve them. Recheck current permissions when
using them. A process with incompatible configured cwd refuses. Host processes capable of mutation
require writer claims even if the model lacks a write-file tool. Claims coordinate declared
Milkdrift work. They cannot exclude a person's editor or make a trusted process read-only.

Use the same canonical native claims across workflows and local environments. Another writer
or overlapping reader waits for a writer, including an uncertain one. Parallel alternatives can
use separately prepared worktrees. Never manage branches or merge files implicitly. A selected
external model can use permitted tools on the workflow daemon. Model location alone never grants
file access. The paired test needs read-only, isolated fixture operations. When the available
process cannot enforce those restrictions, refuse it and request an eligible fixture or a person.

Keep existing Podman owned-volume operation separate. For project-backed tools select a distinct
rootless attachment mode with a pinned source, matching access and verified working directory
at `/project`. Inspect actual mounts, mappings, propagation, generation, lifetime and cleanup.
No recursive ownership change, automatic relabel, engine socket or privileged fallback. Preserve
the installation's independent holds and owned volume. Missing platform evidence disables this
mode. A worker exit or lost client is insufficient evidence to delete or replace user files.
Keep generic lifecycle administration outside bounded task execution.

Use operator-configured authenticated host connections, exact catalog generations and scoped
delegation. Choose a remote location explicitly, using an authorized remote folder or verified
bounded artifact transfer. No local folder appears on another host by implication. Keep remote
credentials and installation administration there. Connection loss preserves the
[operation and proof obligations](continuity.md#sleeping-waking-and-restart). Do not build a
host-management UI, a proxy, remote workflow ownership or a network overlay for this journey.

## Subtraction

Retire the duplicated follow-up selectors, broad polling over workflow documents, implicit
resume, unconditional reuse of old feedback instructions and per-lifetime output reservation.
Drop descriptions of those behaviors from current guides as their replacements land. Keep
the historical ADR with an explicit supersession pointer where a new decision differs.
Remove the assumption of mandatory project setup from new-work guidance after acceptance.
Do not import saved position storage, empty-workflow and sketch compilation paths, an advanced
search service, specialized splitter or reviewer types, or a permanent memory system. Bounded
retained search, the result reader and optional graph already serve distinct needs. Remove
temporary sprint instructions at closure and keep the first-workflow handoff separate.
