# Design

Why svir's API and internals are the way they are. Each file covers one topic: what the caller
sees first, then the internals that keep it, with the decisions behind both. Read the topic
before changing it. A change to one of its rules updates the file, and the decision in
[decisions.md](../decisions.md), in the same pull request as the code.

| Topic | Covers |
| --- | --- |
| [The API](api.md) | One client over every wire API, the four levels of use, crates and features |
| [Types](types.md) | Requests, messages and their parts, attachments, completions, decoding options |
| [Encoder](encoder.md) | The body and its exact length, what goes into it for each wire API, admission |
| [Decoder](decoder.md) | Events and the completion, chunking, strict and lenient, each wire API's stream |
| [Reasoning](reasoning.md) | Every carrier, what goes back to which API, `<think>` splitting |
| [Transport](transport.md) | The adapters, the HTTP seam, defaults, error bodies, streams, compatibility |
| [Errors](errors.md) | The kinds, what raises each, `Retry-After`, what an error carries |
| [Layers](layers.md) | Middleware around a call, and the built-in layers |
| [Tools](tools.md) | `Toolbox`, `Tools`, and MCP tools through neva |
| [Security](security.md) | Credentials, plain HTTP, and the model's output as untrusted input |

For where the code lives and the path of a request, see [Architecture](../architecture.md).

## Principles

The principles in the [README](../../README.md#principles), and what keeps each:

| Principle | Kept by |
| --- | --- |
| Protocol at the core, building blocks on top | [Boundaries](../architecture.md#boundaries); D1, D6, D7 |
| Nothing is lost silently | IDs, reasoning, and parts kept in order ([Types](types.md)); a part an API cannot carry is `Unsupported` ([Encoder](encoder.md)); D22, D51 |
| Wire types stay in adapters | Each wire API's types private to its module ([Code style](../contributing/code-style.md#rust)) |
| Complete before executable | `Completed` only after the finish; cut calls never run ([Decoder](decoder.md)); D5, D47 |
| Strict and bounded by default | [Strict and lenient](decoder.md#strict-and-lenient), limits in both modes; D3, P8 |
| Credentials stay out of the record | [Security](security.md); D17, D19, D38 |
| Testable without a model | The conformance suite and the scripted server ([Testing](../contributing/testing.md)); P22 |

## Where the design comes from

Two independent, working implementations of the same protocol were studied. Each was built for a
different consumer, and each is strong where the other is weak:

| Concern | Chat backend | Agent harness |
| --- | --- | --- |
| Content | Text, images, and text files, streamed from disk | Text only; images rejected |
| Request body | Streamed, with an exact `Content-Length` | Serialized in memory; its length is the context estimate |
| Reading the stream | Lenient: unknown fields are ignored | Strict: unknown fields are errors; byte and event limits; `id` and `model` must stay constant |
| Reasoning | Streamed live, including `<think>` inside content | `reasoning_content` and `reasoning` kept opaque and sent back; `<think>` not handled |
| Tools | None | `tool_calls` assembled across deltas; calls released only after a finish reason and `[DONE]` |
| Errors | Upstream text relayed as-is | Typed: retryable, retry-after, context overflow, truncated stream, ... |
| Compatibility | Learns that a server rejects optional fields | Static setting (`include_usage`) |
| API shape | HTTP client plus a byte `Stream` | Stateful pull interface (`start`, `next_event`), safe to drop |

svir takes the stronger half of each. The consumers keep everything that is theirs.
