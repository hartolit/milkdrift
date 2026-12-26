# Executing through a peer

This package connects two configured Milkdrift hosts over authenticated HTTP. On the origin,
`PeerRegistry` turns a remote catalog into ordinary local capability registrations. On the serving
host, capability-host's `PeerService` durably accepts requests and runs them on its capability host. Workflow
scheduling remains with the origin's runtime; remote acceptance is a separate durable record.

Operators should start with [peer operations](../../docs/operations/peers.md). For a production
consumer trace, read the daemon's [peer construction](../../apps/daemon/src/host/peers.rs) and
[two-daemon tests](../../apps/daemon/tests/two_daemon_peer.rs). The
[protocol crate](../../crates/peer-protocol/README.md) explains the message meanings independently
of these HTTP and worker mechanics.

## Configure and connect

Each direction has an explicit endpoint, expected peer identity, credential source, and relationship
scope. The service expands relationship actions and resource filters into an ordinary authority
grant. Empty capability or operation allowlists expose no work. Allowed capabilities must also fit
the relationship's filesystem, network, secret, effect, and budget scope at execution entry.

`PeerHttpClient::new_with_credential_source` rereads the credential for each request. `new` wraps
the already resolved credential in a static source, which is useful for direct library callers and
tests. The service can likewise receive a request-time `PeerAuthenticator`; payload identity fields
never replace its result. HTTPS is required except for explicit loopback development. The router
itself supplies Axum routes under `/peer/v1`; deployment owns the listener and any TLS termination.

`PeerRegistry::connect` handshakes, verifies the catalog, and registers filtered remote generations
with the local host. Catalog renewal can create a new local generation even when remote executable
facts are unchanged, because the exact catalog/expiry changed. Replacement and disconnect drain
old registrations until their held permits leave. Expiry prevents new entry; it does not cancel
already accepted work. Connection management is explicit—there is no discovery or NAT traversal.

## Accept, execute, and reconnect

`PeerService` constructors create workers with admission closed. Register local adapters, then call
`recover` before exposing ready admission. Recovery requeues claims that never entered the adapter
and retains uncertainty for entered work without terminal evidence. A recovery continuation that
makes no progress is refused instead of looping indefinitely.

The origin's remote adapter remaps its local capability identity to the pinned remote descriptor
and constructs one `ServingInvocationRequest` with a peer delegation and real workflow origin.
It freezes the task's explicit artifact inputs before entry, then stages those exact references
against the final request before submission. Before staging, the adapter asks the runtime
reporter to save the peer, caller, invocation, catalog and selected local revision together
with the request key, deadline and digest. A refusal stops the handoff before any input
leaves the origin. The origin owns its cumulative task account. The
serving host independently enforces its accepted execution allowance. The server
first checks for exact replay. Fresh requests
must pass catalog and authority checks, then one store transaction binds acceptance, request digest,
relationship/catalog generations, capacity, and dispatch availability. An acceptance response means
that record is durable. The capability-host worker claims it, prepares the exact adapter, then
rechecks authority, cancellation, claim expiry and selection before committing entry. Only that
committed claim consumes the prepared handle. Adapter invocation and idempotency identities are
scoped to the host, authenticated caller and durable acceptance; observation IDs retain the
original accepted request identity.

The serving host claims any configured native working directory before preparation. Direct
clients, peers and local workflows on that host share the same conflict checks. A busy directory
refuses serving entry. An uncertain invocation retains its writer claim until settlement.
Selecting a peer process does not make an origin project directory available remotely.

If the acceptance reply is lost, `PeerHttpClient::submit` retries the same request up to three times
for transport/unavailable errors, then looks up the same key. It does not change the catalog or
deadline to manufacture a new submission. Once accepted, the remote adapter polls contiguous
observation pages from its last sequence and reports them through the origin's durable reporter.
HTTP also exposes SSE over the same service pages; keepalive comments carry no execution facts.
Each bounded stream cycle checks authentication and execution authority again.
SSE closure does not include an archived summary; use lookup or observation pages to recover that
disposition when detailed rows have been compacted.

Connection loss after acceptance triggers observation retries within the deadline. Missing records,
deadline expiry, and interrupted observation preserve uncertainty. A terminal observation already
committed by the serving worker outranks a later worker or persistence error. Shared submission
idempotency prevents another acceptance for the same request; it does not make arbitrary external
side effects globally exactly once.

Serving preparation checks that the adapter's enforced attempt duration fits the accepted
`duration_ms`. The origin reserves that delegated duration plus bounded transport cleanup and
polling waits. Staging, submission retries and output transfer share the existing deadline;
progress does not extend it. Expiry preserves uncertainty and does not prove remote termination.

## Check an uncertain handoff

After a worker or daemon exits, the runtime can ask `PeerRegistry::lookup_operation` about
that saved request. The registry authenticates again and looks up the original key, even
when no execution ID arrived. It needs a configured, enabled relationship. It can read
without registering the remote catalog or having a live cancellation handle. Recovery sends
no execution request. A miss can race an earlier submission, so a miss, an unfinished call
or an unknown outcome leaves the hold in place.

The registry checks the accepted digest before reading the execution. It follows contiguous
observation pages or uses the archived outputs and terminal event at their original sequence
numbers. If compaction happens between pages, retained outputs must agree with the pages
already read. A contradictory reply supplies a digest for investigation. The runtime compares
the proof with its own dispatch and earlier observations before accepting any resolution.

An expired execution deadline can no longer admit work. A terminal operation can still
offer retained output for one download lease under current inspection and artifact grants.
Each recovered output goes through the same metadata, range and core publication checks as
live delivery. If observation is authorized but the bytes are unavailable, the origin can
record the terminal evidence without making that result available to another task.

## Artifacts, cancellation, and retained history

Artifact exchange is explicit: `PeerService` verifies an accepted output execution or an exact
prospective input request, then `PeerArtifactStore` negotiates metadata and handles chunks. `CorePeerArtifactStore`
uses the ordinary core publication/read ports, preserving sensitivity, retention, and source
provenance while adding peer/execution origin. Uploads resume from exact offsets and become visible
only after content verification and publication. Downloads use verified ranges. The remote adapter
imports each durable output observation before forwarding it to the origin reporter. Metadata is
bound to the authenticated execution owner and exact observation; both transfer owners enforce
bounds and attempt to release staging on failure. Abort failures reach the caller alongside the
original transfer failure, while each staging owner retains failed cleanup for retry or expiry.
An input upload's `AlreadyPresent` response confirms publication and closure of its temporary
transfer; the origin does not abort that closed transfer. A resume offset alone does not establish
publication. Output downloads remain open until their explicit abort releases the read transfer.
Empty outputs commit without a data chunk. Input transfer
remains explicit. Origin artifact references do not imply a shared store.
Between output chunks the adapter renews the origin's durable execution lease and checks shutdown.
A refused renewal or shutdown stops the transfer and attempts staging cleanup; accepted remote work keeps
its existing uncertainty rules.

Serving publication consumes the durably entered request's remaining artifact allowance under an
execution-specific core accounting domain. The peer execution is its producer; origin-side causal
references are exact external commitments retained in that request. The serving daemon never
creates a fictitious local run to publish an output. Imported metadata adds the authenticated peer
and execution through the existing core provenance path.

Cancellation has its own authenticated route and request identity. Before entry, the service can
prevent invocation and durably complete cancellation. After entry, it forwards the request to the
owning generation and retains the acknowledgement separately from terminal observations. Closing
a socket or calling `PeerRegistry::disconnect` is not a substitute for cancellation.

Serving-worker shutdown closes durable claims and joins workers up to a deadline, reporting retained
handles when it cannot finish. Keep the store and capability host alive for final writes. The daemon's
[shutdown owner](../../apps/daemon/src/host/shutdown.rs) coordinates this with runtime workers.

Retention compacts eligible terminal/uncertain records into durable tombstones. Lookup, exact replay,
and conflict behavior survive. Intermediate progress is removed; at most 256 named output facts
retain their original remote sequences. An origin adapter downloads any missing outputs before
reporting the retained terminal result. Transfer still checks current relationship and artifact
authority, and failure remains uncertain without repeating execution. Core artifact retention
remains independently owned.

For implementation changes, `remote` owns catalog registrations and the origin adapter; `client`
and `http` own HTTP framing. Capability-host's [serving module](../../crates/capability-host/src/serving.rs)
owns authorization, execution, recovery, fixed workers and transfer decisions; its artifact bridge
uses ordinary core storage. The
[peer service suite](tests/peer_service.rs) and remote adapter conformance tests cover these boundaries
with local fixtures. They do not qualify arbitrary external peer deployments.
