# Virtual office

Sprint directories hold temporary plans and handoffs for work that needs several assignments.
The [whiteboard](whiteboard/README.md) retains broader issues and discussions across sprints.

[Workflow](../workflow.md) governs assignment scope, findings, completion, and verification.
[Practices](../practices/README.md) provide the development guidance selected for each assignment.
[AGENTS.md](../../../AGENTS.md) identifies the owners of lasting product facts and decisions.

The [first-workflow handoff](handoff.md) preserves earlier observations.

## Current sprints

None.
The [roadmap](../../product/roadmap.md) records the open reliability target.

## Prepared assignments

None.

## Preserved history

Git checkpoint `c666d332` preserves the project tool assistant assignment
and checked handoffs. The [Linux evidence](../verification-evidence.md#project-tool-assistant-on-linux)
compares one delegated goal with the assistant off and on, including
which model received the log and how the browser recovered a lost reply.

Git checkpoint `67a9aac0` preserves the tool selection assignment and
checked handoffs. The [Linux evidence](../verification-evidence.md#tool-selection-and-command-history-on-linux)
covers a tight command budget, a separate build action and two controlled
model endpoints using a saved method.

Git checkpoint `45d7850a` preserves the temporary build assignment and
checked handoffs. The [Linux evidence](../verification-evidence.md#temporary-builds-and-recovery-on-linux)
distinguishes the installed command checks from Qwen's own copies and
the independent pass from a workflow blocked before verification.

Git checkpoint `ec5838d4` preserves the repeated input assignment and
checked handoffs. The [Linux evidence](../verification-evidence.md#repeated-model-input-on-linux)
distinguishes prompt reuse from successful completion and the submitted
tree from a separate diagnostic copy.

Git checkpoint `60f16d3e` preserves the verified work assignments and
checked handoffs. The [Linux evidence](../verification-evidence.md#checked-delegation-on-linux)
distinguishes the five direct runs from one unattended delegated goal
with a passing worker receipt and an independent rebuild.

Git checkpoint `08d2efa6` preserves the budget-aware planning assignment
and checked handoffs. The [Linux evidence](../verification-evidence.md#planning-within-the-grant-on-linux)
distinguishes affordable worker plans from verified completion in two
unattended Nightwatch workflows.

Git checkpoint `2675d143` preserves the simple planning assignment and
checked handoffs. The [Linux evidence](../verification-evidence.md#planning-by-name-on-linux)
covers project choices, direct dependencies, command checks and the
execution grant that stopped the last unattended Nightwatch workflow.

Git checkpoint `fa2bef83` preserves the adaptive context assignment and
checked handoffs. The [Linux evidence](../verification-evidence.md#adaptive-context-on-linux)
covers request limits, retained command output and Qwen’s unattended
Nightwatch attempts.

Git checkpoint `d14fa5f9` preserves the delegated work assignment and checked
handoffs. The [Linux evidence](../verification-evidence.md#delegating-one-goal-on-linux)
covers a single start from each client, scoped context, recovery and request sizes.

Git checkpoint `bcd0ca48` preserves the Sprint 4 assignments and checked
handoffs for the eight additional review findings. The
[Linux qualification](../verification-evidence.md#review-authority-and-recovery-on-linux)
covers commissioned definitions, cumulative spending, durable comparisons,
access changes, preview consequences and the shared runtime and client contracts.

Git checkpoint `d0a823b0` preserves the reopened Sprint 4 packet and
its checked handoffs. The [repeated qualification](../verification-evidence.md#reopened-review-on-linux)
covers review recovery, client access, reservations and timing. The
[frontend discussion](whiteboard/discussions/implementation/production-frontend.md)
keeps unassisted use open.

Git checkpoint `a6becdd2` retains the completed Sprint 4 packet and
the six checked handoffs. The [Linux review checks](../verification-evidence.md#review-continuity-on-linux)
cover the two clients, review decisions, stopped copies, interrupted
investigation, growth and timing limits.

Git checkpoint `23424083` retains the completed Sprint 3 packet and
the six verified handoffs. The [Linux evidence](../verification-evidence.md#workflow-repair-on-linux)
records the tested revision, the interrupted investigation, the growth
results and the limits of client testing.

Git checkpoint `3dc6b209` retains the completed revival implementation
packet and its handoffs. The [integrated Linux checks](../verification-evidence.md#integrated-linux-verification)
record the tested revision and limits. [Status](../../product/status.md)
distinguishes local verification from user acceptance.

The approved planning packet is preserved at `fd290c0a`. Its accepted design, with the
owner's clarification on autonomy, is in [0054](../../decisions/0054-continuous-workflows.md).

Git checkpoint `bf7f74d0b6279e09deb62f461808e420a6da794f` retains the
[abandoned implementation packet](https://github.com/hartolit/milkdrift/tree/bf7f74d0b6279e09deb62f461808e420a6da794f/docs/development/virtual-office/daemon-workflows-implementation)
and the [superseded remedial investigation](https://github.com/hartolit/milkdrift/tree/bf7f74d0b6279e09deb62f461808e420a6da794f/docs/development/virtual-office/milkdrift-remedial-planning-v3),
including primary user accounts, design references, disagreements and tested checkpoints. Their
temporary directories are removed from current documentation. These records explain prior work;
they are not instructions to resume it. The earlier preservation branch/tag remain intact.

## Start a sprint

Use [sprint orchestration](../practices/orchestration.md) to plan the work,
schedule checks and coordinate execution. Link that practice from the sprint
README and record only the assignments and decisions specific to this sprint.

Review the whiteboard overview for topics relevant to the sprint's purpose. Use the
[preparation prompt](whiteboard/prepare-sprint.md) when a topic needs investigation before planning.
The board may be empty, and unrelated topics may remain open.

Give the sprint a README with its outcome, exclusions, work areas, acceptance criteria, and
current assignments. Each assignment needs an owner, a coherent responsibility, expected result,
relevant sources, checks, and a stop condition. Likely files help coordinate edits. Use ordinary
prose or a small table; derive routine details from the user's request instead of requiring a
completed form. Add phase prompts only where they make repeated assignments easier to execute.
Reference the applicable practice files directly in each assignment. Choose their combination and
order for the work; a practice does not require its own phase or a separate agent.

Give an assignment enough scope to finish a useful outcome across its related packages or documents.
Treat internal iterations as work steps, not separate assignments that each require a fresh setup
and handoff. Split where responsibilities, actual coordination conflicts, or explicit constraints
require it. A phase number or file count does not require another handoff or prevent independent
work from proceeding.

## Assign, execute, and review

The coordinator maintains assignments and accepted coverage. A worker completes the assigned
outcome, then hands back the result, reviewed scope, checks, and unresolved findings. The same
agent can coordinate and execute when no delegation is needed. An instruction to execute a phase
assigns its stated scope unless the user narrows it. Continue through that scope without requesting
another assignment for each package or internal milestone; start further areas only within the
work the user has authorized.

When delegation is explicitly assigned, [coordinate parallel work](../practices/orchestration.md#coordinate-parallel-work).
Keep one short entry per assignment in the sprint directory. Follow the
[handoff schedule](../practices/orchestration.md#keep-handoffs-current) throughout
planning and execution. On [resumption](../practices/orchestration.md#start-or-resume)
check the live work against the handoffs before reassigning it. Link broader
findings on the whiteboard. Raw logs and generated inventories belong under
ignored `target/` or in CI artifacts.

Reviews assess the result against its acceptance criteria and the
applicable practices and workflow requirements. If review stalls, state the unresolved question
and seek a concrete decision or a better-scoped assignment; do not continue an open-ended polishing loop.

## Close and remove a sprint

1. Check accepted coverage and the integrated result using the verification policy. A remaining
   acceptance gap needs a fix or an explicit scope decision; record any accepted deferral as
   unfinished work with an owner and destination.
2. Put lasting explanations and decisions in their existing owners. Preserve useful broader
   findings on the whiteboard, with enough context to survive removal of sprint notes. Update
   affected overview rows and replace links to temporary files.
3. Preserve the checked handoffs before removal. When commits are assigned, record the
   packet commit in [preserved history](#preserved-history).
   Remove the completed sprint directory and its entry here. Keep this README, the whiteboard,
   and other active sprints. Run documentation link checks after removal.
4. Report the result, evidence, and accepted follow-up work. Git retains committed history; do not
   paste the sprint log into product documents or create another sprint automatically.

Use the same steps for an abandoned sprint, identifying what remains unfinished.
