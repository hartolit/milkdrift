# milkdrift-blueprint

For tasks in a [project](../../docs/reference/control-api.md#project-folders),
`TaskExecution` distinguishes a request for the current defaults from a complete
explicit choice. An accepted binding records the folder identity, generation,
scopes and tools. A standalone task needs no project.

This crate defines ordinary task workflows. A task names an external capability, instructions,
explicit inputs, dependencies, output promises, and optional native filesystem access. It contains
no scheduler and grants no authority. [ADR 0051](../../docs/decisions/0051-daemon-task-workflows.md)
owns the task-workflow replacement.

For a [reusable comparison](../../docs/decisions/0054-continuous-workflows.md),
save the calibration tasks once and call them from the comparison. If a call
named `clock` exports `offset` from its task `read` and output `trace`, a
measurement requests `clock/offset` and states its dependency predicate on
`clock`. [Expansion](src/method.rs) rewrites both the input and the predicate
to use the real producer `clock:read` and its `trace`. A call has no separate
completion state. A named instruction can tell the reviewer to report clock
error. Enforcing a verification requirement still needs a protected check.

Use `method::validate_template` with the proposed save visible to its own
lookup. Use `method::expand` with a single library snapshot for each preview
or activation. Calls forward parameters by name and must preserve their kind.
Bind each parameter to inline text or a required supplied name. The daemon
checks `Text` at activation. A `LateText` binding may still be waiting for
its first value when the children join the workflow. Control and runtime
admit the expanded tasks under the same checks as other additions. The
[method tests](tests/methods.rs) follow a comparison through two measurements
and a review and exercise the limits on references, content and tasks.

New task requests name a predicate for each dependency. A required
publication still needs success. `TaskDefinition::predicate` also reads the
effective outcome for definitions accepted before explicit predicates.
`WorkflowDecision` describes a person's requested change. Control and
runtime check who can accept it and which earlier facts still apply.

`TaskDefinition::validate` checks one bounded definition. `validate_task_set` also checks that
producer references and corrective origins exist and that dependencies and correction lineages
cannot cycle. Inline text, captured UTF-8 files, supplied values, immutable task outputs and settled
outcomes have explicit variants. Missing required inputs keep a task queued; optional absence is a
value only after the producer settles. Captured files retain their exact bytes, digest and upload
origin rather than reopening the source path when work starts. Each instruction or supplied text,
captured file or JSON value is limited to 16 KiB. Before admission, the combined instructions and
known input content must fit 24 KiB after JSON escaping; oversized submissions and edits return a
refusal that asks the caller to shorten or split the task.
`TaskInputValue::rendered_bytes` counts one slot using that same escaping rule.
If a task uses a supplied name twice, both slots count toward its limit.

`WorkflowCreate` accepts client-local task aliases. Runtime allocates durable identities and returns
the complete alias mapping in the accepted receipt. Within the batch, refer to new tasks by
their declared aliases. A predicted identity cannot stand in for one. `validate_task_additions`
checks new tasks together with their direct producers from the accepted graph. Runtime supplies
those producers and their retained outputs at one generation. Use `validate_task_edits`
for revisions, removals and corrections. Include the consumers that could lose a producer
or an output. Only omit predecessors of an unchanged terminal task when the caller
has verified that those paths cannot lead back to the edit.

`TaskBatch` changes future work under the exact workflow generation. Revisions and removal require the observed task version; started definitions
remain immutable. A correction names the task it addresses, and adoption separately identifies any
unstarted consumer bindings to redirect. Original results remain evidence.

`actions` explicitly enables a model task's structured future-work proposals; its `automatic_repair`
policy separately permits ordinary feedback tasks. Neither field grants capabilities.
After enrollment, only an owner's [assessment decision](src/task/direction.rs)
can authorize new automated reviews. Select an external reviewer, named
sources and finite round and stall limits for the chosen check.
Runtime refuses action policies on a resolved capability outside the model category, before
accepting any part of a create or future-work batch. Configured process tasks remain ordinary work.
`tools` selects bounded native text read/write operations or exact configured process capabilities
for a model's conversation. File tools require declared path claims. Every producer-output binding must name a
declared output, including optional bindings; optional changes readiness, not reference validity.

`WorkflowLimits` bounds cumulative task/model admission and active execution, consecutive rejected
responses, failed corrective lineages, simultaneous tasks and calls within one task. Runtime and
control enforce those limits against durable facts and current scoped grants. Removing work or
resuming a pause does not refund its account. Clients may present these types but must send changes
through the daemon's shared command path.

A workflow starts with at most 4,096 admissions. Separately, at most
4,096 tasks can be live at once. This includes work awaiting input
and attempts whose outcomes are uncertain. Settling an attempt frees
a live slot while its admission still counts against the allowance.

`WorkflowAccount::initial` captures the accepted limits at creation or
offline adoption. `check` compares a proposed policy to that account.
`renew` adds a bounded increment to both the account and policy together.
A renewal can leave those amounts unchanged when the reviewer selects a
newly issued owner grant by its exact reference.
The runtime owns the spending, authority and decision record.

The [task contract tests](tests/tasks.rs) exercise invalid references, cycles, captured-byte integrity
and output declarations. Runtime tests cover admission races, execution and persistence.
