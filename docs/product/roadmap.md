# Roadmap

The daemon-workflows implementation sprint is **abandoned at the user's request on November 17,
2026**. Keep the implemented changes. Its remaining assignments and execution order are withdrawn.
The later [first-workflow assignment](../development/virtual-office/handoff.md)
covers connection, a first useful result and continuing from that answer in the same workflow.
The earlier remedial program is also superseded. Their committed records remain in Git, linked from the
[virtual office](../development/virtual-office/README.md).

[Status](status.md) describes the retained implementation and its limits. [Vision](vision.md) records
the intended experience; [ADR 0051](../decisions/0051-daemon-task-workflows.md) explains the preceding
design choices. Neither existing code nor an unimplemented design makes a feature compulsory in the
next plan. Abandoning the sprint does not establish product acceptance or complete its missing
integrated verification.

## What needs a new decision

Before more implementation, reassess which useful outcome Milkdrift should deliver and how much
machinery it needs. Use the [cohesive review practice](../development/practices/cohesive-review.md):
begin with recognizable user work, challenge the premise early, and compare retaining the current
approach with a smaller complete solution and a materially different alternative where warranted.
The aim is fewer concepts, decisions and maintenance obligations while preserving the behavior and
protections the product actually needs. A smaller product or a redefined premise is a valid result.

The next review needs to resolve these questions in order:

1. What ordinary useful task, and what demanding variation, should justify the product? The earlier
   user reviews rejected repeated interaction designs; a successful substantive journey has not
   been reported. Establish that outcome before extending the feature list.
2. Which current mechanisms serve that outcome, and which can be removed, combined or replaced?
   Trace the actual daemon/client path and its failures. Projects and execution settings, saved
   methods, connection administration, retention and richer search are unfinished candidates,
   not a queued implementation program.
3. What coherent implementation, removal and verification work follows from the chosen design?
   Assign complete responsibilities only after the product premise and ownership hold. Include
   real user review and the full integrated checks needed for the resulting executable state;
   earlier focused passes do not supply that acceptance.

The [whiteboard](../development/virtual-office/whiteboard/README.md) retains the relevant questions
and prior disagreements. The user authorized [revival planning](../development/virtual-office/README.md#current-sprints)
and preparation of a separate implementation sprint for review. Implementation requires a new
explicit assignment. Cleanup of the retained implementation does not start a successor product sprint or
authorize unrelated features, deployment, spending or data reset. Its executed checks belong in
[verification evidence](../development/verification-evidence.md).

Ordinary work continues to use the shared daemon command path. Preserve scoped authority, durable
accepted facts, exact replay, truthful uncertainty and independent execution-host/managed-resource
protections while evaluating simplification. Inference, new provider families, remote workflow
ownership, network infrastructure and unrelated workflow primitives remain outside the authorized
scope. Existing stores, services and preservation checkpoints remain intact.
