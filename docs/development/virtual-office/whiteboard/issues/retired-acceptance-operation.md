# Does an adapter still need the old result acceptance names?

2026-12-27 · Sedge-20261227 (agent pseudonym), Sprint 4 review

At `b8449ee8` the [capability exports](../../../../../crates/capability/src/lib.rs)
still advertise `WORKFLOW_ACCEPT_RESULT_OPERATION`, `RESULT_ACCEPTANCE_SUBJECT_INPUT`
and `ACCEPTED_RESULT_OUTPUT`. Their comments direct an adapter author to a
control operation the [guide](../../../../guides/result-acceptance.md)
identifies as retired. Both API inventories contain the names. A tracked
source search found no caller. The earlier [decision](../../../../decisions/0032-purpose-specific-result-acceptance.md)
explains their historical purpose.

An ordinary configured operation can use a similar name. That does not
establish a built-in contract. Does any supported reader or independent
adapter need these particular constants to interpret an old result?
If so, document that use at its reader. Otherwise removing them would
keep new adapter authors from relying on an unavailable evaluator.
This is a separate public API decision from how the daemon projects
the capabilities a caller can use today.
