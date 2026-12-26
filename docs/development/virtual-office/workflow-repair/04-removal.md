# 04 · Remove obsolete operations and their dependencies

**Owner** · Contract maintainer in phase B. The coordinator applies the support boundary
from the start of A. Follow the [sprint rules](README.md#rules-for-every-assignment),
[implementation](../../practices/implementation.md), [documentation](../../practices/documentation.md)
and [cohesive review](../../practices/cohesive-review.md). Use the
[architecture findings](../whiteboard/discussions/architecture/owners-and-browser.md#what-can-disappear-after-the-task-cutover).

## Support boundary

Use the [unreleased API policy](../../../reference/public-api-policy.md). Record the baseline
from [versions](../../../reference/versions.md) and actual readers. Physical 47 can contain
manual document 7 as well as document 8. The [offline reader](../../../../adapters/redb-store/src/store/schema.rs)
admits 19 and 20 with internal 22, and matching 25 through 46. Preserve these explicit
obligations and current accepted work. If the sprint changes storage, use one coordinated
adoption from supported sources into the final representation. Do not chain converters
through sprint builds. Keep incompatible experimental files distinguishable and disposable.

Consolidate repeated conversion logic where checks establish identical meaning. Delete
unused readers, intermediate writers and fallback branches. Retain a difference only for
a concrete accepted format, authority rule or physical check, with a test demonstrating it.
Make the prospective rule explicit in the API policy and record changed reader contracts
in an ADR. Require a named supported data or recovery need before adding another conversion
path. A development checkpoint alone creates no obligation. A reduction in explicitly
supported stores requires an owner decision. Continue independent deletions meanwhile.

## Remove both obsolete paths

1. **Managed editing transfers.** Trace [CLI](../../../../apps/cli/src/main.rs) and
   [bootstrap](../../../../apps/daemon/src/managed_bootstrap.rs) through
   [capability](../../../../crates/capability/src/managed.rs), [host](../../../../crates/capability-host/src/managed.rs),
   [persistence](../../../../crates/persistence/src/managed.rs) and the
   [refusing implementation](../../../../adapters/redb-store/src/managed/uses.rs).
   Remove handoff and return from authoring, new grants, public dispatch, traits,
   implementations, examples and help. Preserve old grant bytes and all genuine editing,
   evaluation, resource, generation and physical protections.
2. **Graph conversation history.** Remove the builder (`crates/model/src/continuation.rs` at `008bc523`),
   unused document and exports, stale session claims, event fixtures, `RunSequence` and the
   [model dependency on persistence](../../../../crates/model/Cargo.toml). Tighten the
   [dependency policy](../../../../tools/evidence/tests/repository_contracts/dependency_policy.rs).
   Align [adapter negotiation](../../../../adapters/model-provider/src/adapter.rs) with actual
   execution. Preserve [named follow-up](../../../guides/model-continuation.md), fresh direct
   requests and the bounded tool conversation inside one invocation.

Reject obsolete new requests before effect or mutation. Retain only necessary data readers
for supported evidence and scoped [receipt verification](../../../../apps/daemon/src/host/tasks/commands.rs).
A missed lookup cannot execute. Remove duplicate mappings and obsolete visibility throughout
these paths. No deprecated aliases, feature switches, replacement stubs or new wrapper crates.

## Verify and stop

Run capability, authority, capability-host, model, provider `mock_endpoints`, managed Linux,
persistence, redb `contracts`, `daemon_schema_adoption`, `application_state`, daemon
`configuration_cli`, `control_plane`, `storage_admin` and CLI tests. Exercise real grant
generation, direct refusal with zero provider entries, named follow-up and a tool step.
Verify interrupted conversion, unsupported input untouched, source integrity, exact replay,
changed-key conflict, old grants, held installations and peer proof. Recheck the product
dependency graph, lockfile, examples, protocol fixtures and all affected API inventories.
Exit only after a repository search reconciles every remaining reference with a tested
obligation. Historical decisions can still explain what was removed.
