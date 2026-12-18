# Current contract versions

Owning constants, strict readers and golden fixtures define these versions. Unsupported versions
are refused except for the narrowly supported physical store adoption described below; it does
not revive graph readers or convert historical workflows. Task
definitions are covered by the control protocol; workflow snapshots also carry the runtime document
version and redb format below.

| Contract or durable family | Version | Read behavior |
| --- | --- | --- |
| Capability descriptor / resolved snapshot | 1 / 3 | Exact owning reader; incompatible input refused. |
| Invocation request | 3 | Exact owning reader; incompatible input refused. |
| Model document / endpoint profile | 1 / 2 | Exact owning reader; incompatible input refused. |
| Authority grant / authorization decision | 5 / 3 | Exact owning reader; incompatible input refused. |
| Administrative integrity cursor | 5 | Exact owning reader; incompatible input refused. |
| Peer hot record / compact tombstone | 5 / 3 | Exact owning reader; incompatible input refused. |
| Redb internal document format / physical schema | 22 / 20 | Current format, plus bounded adoption of physical 19 with internal format 22; other formats refused. |
| Runtime task workflow document | 4 | Reads version 3 conservatively. Older versions lack timing evidence and are refused. |
| Local-process profile / host materialization | 2 / 1 | Exact owning reader; incompatible input refused. |
| Daemon configuration | 14 | Existing version-14 files remain valid; optional `name` seeds absent metadata and defaults to `Milkdrift`. |
| CLI JSON output | 2 | Exact owning reader; incompatible input refused. |
| Managed resource request / inventory | 3 | Exact owning reader; incompatible input refused. |
| External control / authenticated cursor | 3.7 / 2 | Exact owning reader; incompatible input refused. |
| Peer protocol and catalog messages | 1.6 | Exact owning reader; incompatible input refused. |

Opening a physical-schema-19 store is supported only when its internal document format is exactly
22 and its original tables and required metadata pass validation. One transaction adds the two
daemon metadata/rename-receipt tables and advances the physical marker to 20. Existing workflow,
receipt and installation-identity rows are not rewritten. Interruption leaves either the original
format or the complete adopted table set; a later open can continue. The daemon then initializes
its absent name from configuration. This is an addition of bounded metadata to the current task
store, not a migration of obsolete graph or earlier task documents. Older executables that require
physical schema 19 cannot reopen the adopted store.

Control 3.2 adds required session name fields, naming routes and the explicit daemon-identity
mismatch code; daemon and clients upgrade together. Grant schema 5 is unchanged, but adding
`RenameDaemon` changes the Controller preset's grant content. Existing immutable grant claims are
not rewritten by store adoption. Follow the [authority upgrade guidance](../operations/daemon.md#configuration-and-startup)
before changing configured grant revisions or continuing work with an older frozen claim.

Control 3.7 distinguishes explicit pauses from policy holds and projects external entry in
task summaries. Model authoring choices identify support for proposals and tools. Absent flags
confer no permission. The daemon and clients upgrade together. Intermediate numbers were used on
a separate development branch. A version 3 task document with an unattributed question
retains a pause identified by the observed generation. The next accepted write saves version 4.
Earlier receipts keep their original bytes and comparisons. A new tool-using start records
its bounded step account at entry. Earlier starts have no such evidence and retain that absence.

Control 3.3 adds safe task-authoring contracts, permitted project-root choices, named published
outputs, bounded shared-source reads and an optional authoring-generation guard. Daemon and clients
upgrade together. Stored task definitions and descriptor digests are unchanged; existing canonical
requests and receipts remain exactly recoverable.
