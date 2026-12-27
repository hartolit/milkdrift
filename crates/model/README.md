# milkdrift-model

This crate defines provider-neutral model requests, messages, responses and tool exchange records.
It does not run inference or choose workflow context. Runtime constructs ordinary task requests from
frozen instructions and explicitly named inputs; the configured model-provider adapter owns endpoint
transport and feature negotiation.

`ModelTaskRequestDocument` encodes a bounded, versioned request as canonical JSON. Hosted invocations
supply that document as inline JSON or an immutable artifact under `MODEL_TASK_INPUT_NAME`.
Within the document, a message can contain text and selected image references. Generic
`file` and `artifact` parts fail decoding. Give captured text and previous answers their
own named inputs so the host can check access and preserve where each value came from.

The request's output allowance and the configured endpoint's supported token contract are distinct.
The adapter must establish an enforceable bound before a task can enter. Unsupported roles, tools,
images, reasoning or streaming refuse at the adapter boundary. Each request must carry the
version 1 fresh session marker. Leaving it out or naming a previous session fails decoding.
To continue from an earlier answer, bind its named output to a new task.

`ModelResponse` retains text, structured content, returned tool calls, finish reason, reported usage
and provider metadata. Tool calls are data until separately admitted through an authorized execution
path. Missing usage remains unknown. Loss of a response after external entry does not permit an
automatic retry.

The capability host appends exact assistant calls and bounded tool-result messages inside an
explicitly admitted task tool loop. That conversation never supplies workflow scheduling authority.
An actions-enabled task can return structured future-work data; the control owner independently
validates the immutable response and admits any resulting task batch.

The crate introduction contains a pure request construction example. [Contract tests](tests/contracts.rs)
cover canonical request/response envelopes and invalid content without an endpoint or credentials;
model-provider tests cover explicit materialization and real local HTTP failure boundaries.
