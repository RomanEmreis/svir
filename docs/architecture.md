# Architecture

What svir is, where its boundaries are, the path a request takes, and where its pieces live.
Why they are built the way they are is in [Design](design/README.md); decisions referenced as
`D<n>`, `P<n>`, and `O<n>` are in [decisions.md](decisions.md).

## What svir is

svir is the wire protocol between an application and a language model server, packaged as a Rust
library: request and response types, an encoder, a decoder, a transport, and compatibility
handling. On top of that core sit opt-in building blocks: layers and tool sets (D1).

It speaks three wire APIs behind the same types (D13):

- OpenAI-compatible Chat Completions streaming (D9), as served by LM Studio, mlx-lm, llama.cpp,
  vLLM, and hosted endpoints. Its facts are in [wire-protocol.md](wire-protocol.md).
- The Anthropic Messages API (D50), hosted, and on servers with a Messages endpoint. Its facts
  are in [wire-protocol-anthropic.md](wire-protocol-anthropic.md).
- The OpenAI Responses API (D57), spoken without state on the server (D58). Its facts are in
  [wire-protocol-responses.md](wire-protocol-responses.md).

## Boundaries

In svir:

- **Types**: messages with content parts, tool descriptors, tool calls, tool results, usage,
  finish reasons, and the typed error ([Types](design/types.md)).
- **Encoder**: a request becomes a byte stream with an exact length known before the first byte
  is sent; the length doubles as the context-admission estimate, with each image capped (D10,
  D49) ([Encoder](design/encoder.md)).
- **Decoder**: SSE framing, deltas or content blocks, tool-call assembly, every reasoning
  carrier, usage, mid-stream errors, and limits ([Decoder](design/decoder.md),
  [Reasoning](design/reasoning.md)).
- **Transport**: the HTTP request, authentication, status mapping, timeouts, and cancellation
  ([Transport](design/transport.md)).
- **Compatibility**: learning which optional fields a model refuses, once per model (D11, D69).
- **Client**: one type over every wire API, with requests, messages, and streams (D13)
  ([The API](design/api.md)).

Opt-in, on top of the core:

- **Layers**: middleware around the provider-neutral call, including `Retry`, `Timeout`, and
  `Trace` (D15, D16) ([Layers](design/layers.md)).
- **Tool sets**: the `Toolbox` trait and `Tools`, a plain registry without macros (D18)
  ([Tools](design/tools.md)).
- **Testing**: `svir::testing`, a scripted model server for the application's own tests (P22).

Not in svir, and owned by the application:

- the agent loop that feeds tool results back, effect journal, replay, budgets, context
  compaction, workspace tools (D6);
- an MCP client and its policy (allow lists, configuration), and tool definitions for MCP; the
  bridge from MCP tools to a `Toolbox` lives in neva (D7, D18);
- conversation storage, a registry of running generations, attachment storage, authentication
  of end users;
- retry policy beyond the opt-in `Retry` layer (D16).

## The path of a request

1. The caller builds a `Request` of `Message`s and their parts, and calls `client.stream`.
   `client.complete` collects the same stream into a `Completion`.
2. The layers run, the first one added outermost (D15); the last calls the wire API's adapter.
3. The adapter's encoder writes the request as a `Body`: JSON fragments, serialized up front, and
   attachments, encoded as the body is read. Attachments held as file paths are measured first,
   so the length is exact, and admission is checked against the context size when one is set.
4. The HTTP backend, hyper unless the caller gave another (D25), sends it with `Content-Length`,
   reading the files through a `BodyStream` as it goes.
5. A status that is not a success becomes an error of a typed kind. A 400 or 422 to a Chat
   Completions request with optional fields is retried without them, one more at a time, and what
   the model refused is remembered (D11, D69).
6. The response body becomes a `RawStream`, which fails if the server goes silent for too long.
   `client.send` returns it as it is, for a proxy (D20).
7. Otherwise the wire API's decoder reads it inside an `EventStream`: text, reasoning, and pieces
   of tool calls as they arrive, then the `Completion`, last. Dropping the stream closes the
   connection.

## Where things live

| Piece | Where |
| --- | --- |
| Re-exports, the prelude, the feature flags | `src/lib.rs` |
| `Request`, `Effort`, `ResponseFormat`, `Schema` | `src/request.rs` |
| `Message`, `Part`, `Image`, `TextFile`, `ToolResult` | `src/message.rs` |
| `Event`, `Completion`, `Reasoning`, `FinishReason`, `Usage`, `Timing` | `src/response.rs` |
| `Tool`, `ToolCall`, `ToolChoice` | `src/tool.rs` |
| `Toolbox`, `Tools`, `ToolOutput` | `src/tools.rs` |
| `Error`, `ErrorKind` | `src/error.rs` |
| `Mode`, `Limits`, `Think`; tool calls settled at the finish | `src/decode.rs` |
| `Body`, `BodyStream`, `escaped_len`; JSON escaping | `src/body.rs`, `src/body/stream.rs`, `src/body/escape.rs` |
| What the encoders share: segments, measuring attachments, admission, tool choice | `src/encode.rs` |
| SSE framing; `<think>` splitting; overflow messages | `src/sse.rs`, `src/think.rs`, `src/overflow.rs` |
| Chat Completions: encoder, decoder, names in its JSON | `src/openai/chat.rs`, `src/openai/chat/` |
| OpenAI Responses | `src/openai/responses.rs`, `src/openai/responses/` |
| Anthropic Messages | `src/anthropic/messages.rs`, `src/anthropic/messages/` |
| The names of the error object every wire API shares | `src/wire.rs` |
| `Client`, `ClientBuilder`, `Model`; compatibility learning (`client`) | `src/client.rs`, `src/client/refused.rs` |
| Status mapping and `Retry-After`; HTTP dates (`client`) | `src/status.rs`, `src/date.rs` |
| `EventStream`, `RawStream` (`client`) | `src/stream.rs` |
| The HTTP seam: `Backend`, `HttpRequest`, `HttpResponse`; the hyper backend (`client`) | `src/http.rs`, `src/http/hyper.rs` |
| `Layer`, `Next`, `Retry`, `Timeout`, `Trace` (`client`, `tracing`) | `src/layer.rs` |
| `MockServer`, `Scripted`, `Reply`, `Answer` (`testing`) | `src/testing.rs`, `src/testing/`; `src/testing/answer/` writes an `Answer` for each wire API |
| Tests and the conformance suite | `tests/`, see [Testing](contributing/testing.md#where-tests-go) |
| One program per way of using svir; where they find a server | `examples/`, `examples/common/` |
| A small image for the attachment example and the live tests | `examples/data/` |

All optional functionality is behind Cargo features, listed with what each enables in the
[crate documentation](https://docs.rs/svir/latest/svir/#feature-flags).
