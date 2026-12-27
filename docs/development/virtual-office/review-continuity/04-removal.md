# 04 · Remove impossible provider choices and unused public helpers

**Owner** · Contract maintainer, phase B after storage adoption settles.
Follow the [working agreement](README.md#working-agreement),
[implementation](../../practices/implementation.md), [documentation](../../practices/documentation.md)
and [unreleased API policy](../../../reference/public-api-policy.md).

## Make negotiation match execution

The [profile reader](../../../../adapters/model-provider/src/profile.rs)
rejects every profile advertising generic files. The
[adapter](../../../../adapters/model-provider/src/adapter.rs) still negotiates
`ModelFeature::Files` and maps it to `model.files`. Trace profiles, public
exports, descriptor generation, setup, examples and document readers. Remove
the impossible feature and unreachable advertisement. Reject unsupported
generic file requests explicitly before provider entry. Exercise the inline
and artifact paths including [direct serving](../../../../crates/capability-host/src/serving/direct.rs)
and [general admission](../../../../crates/capability-host/src/serving.rs).
Peer artifacts may become readable only after acceptance. Preserve the receipt
and require validation before the external call.

Retain supported model content, bounded captured text, native file tools,
named follow-up, the required fresh marker, tool exchange and exact historic
evidence. Demonstrate a valid request beside each refusal. Avoid adding a
new provider mapping to justify the obsolete choice.

## Limit historical inspection to actual users

Trace [runtime legacy projection](../../../../crates/runtime/src/tasks/legacy.rs)
through [storage administration](../../../../apps/daemon/src/storage_admin.rs)
and the [runtime regressions](../../../../crates/runtime/tests/durable_runtime.rs).
Remove `project_work_index` from the ordinary public surface. Migrate its tests
to the maintained operation or isolate the minimum required test support.
Drop its always-present optional result where redundant. Keep `inspect_legacy`
private to its production owner and exercise the real projector wherever
possible. Preserve the fault, historical lineage, inventory and proof checks.
Do not replace an unused public helper with a forwarding alias.

## Verify and stop

Run provider profile tests and [mock endpoints](../../../../adapters/model-provider/tests/mock_endpoints/direct.rs),
model contracts, capability host, daemon `configuration_cli`, `control_plane`
and `storage_admin`, runtime `durable_runtime`, adoption tests, affected
examples and repository contracts. Check zero HTTP entries on unsupported
input. Compare default and all-feature APIs with the baseline and trace all
remaining callers, feature gates and product dependencies. Update relevant
package introductions, examples and API guidance. Exit when no valid profile
offers the dead path and production exposes only the justified inspection
surface.
