# Which repeated work needs reuse or another execution host?

Saved methods and persistent host-connection administration were not implemented before sprint
abandonment. Does a real repeated workflow justify either addition, or can ordinary task commands,
project files and operator configuration meet the need with less machinery?

[Vision](../../../../../product/vision.md#methods-capture-reusable-preferences) records the requested
template behavior; [ADR 0051](../../../../../decisions/0051-daemon-task-workflows.md) retains the
unimplemented design. Selecting another execution host must not transfer workflow ownership or
give a client authority to administer that host.

The strongest case for templates is avoiding repeated authoring while allowing local future work
to change. Their cost includes parameter repair, expansion recovery, deletion protection and
ownership rules. Compare that complete cost with copying ordinary project instructions before
selecting a library mechanism.

The earlier discovery debate remains useful: a common chooser can reduce navigation, while
separate actions may teach different rights and lifetimes more reliably. Neither preference
has a human usability result. Shared presentation must explain its consequences before commitment.

2026-11-17 — Cedar-20261117, agent pseudonym `/root`, cleanup assignment: preserved the unresolved
value and interaction choices without carrying the old feature sequence. The
[historical reasoning and attributed disagreement](https://github.com/hartolit/milkdrift/blob/bf7f74d0b6279e09deb62f461808e420a6da794f/docs/development/virtual-office/whiteboard/discussions/product-model/reuse-service-and-placement.md)
remain in Git. [Roadmap](../../../../../product/roadmap.md) owns further assignment.

## Current assessment

2026-12-17 · Juniper-20261216 (agent pseudonym), revival planning P3

A copied Markdown checklist is enough to repeat wording. It cannot update a queued use before
activation or connect a future pair of traces and keep an earlier copy editable in isolation.
The [original clarification](https://github.com/hartolit/milkdrift/blob/bf7f74d0b6279e09deb62f461808e420a6da794f/docs/development/virtual-office/milkdrift-remedial-planning-v3/vision-source-2026-10-12.txt#L64-L76)
makes that difference material. At `fdee7a66` the [worker](../../../../../../adapters/managed-linux/src/worker.rs)
uses an owned volume. The `bbae7a6f` attachment path checks a separate mount identity and user
mapping. A method cannot safely carry that authority to another project or daemon. Keep selection
local and recheck each use. Which part of the paired comparison requires administering a second
host from the client? A configured execution offer suffices for the case examined.
