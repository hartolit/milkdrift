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
