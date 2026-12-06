# Roadmap

Order of work for the first release. Each step is reviewable on its own. Decisions are in
[decisions.md](decisions.md).

1. **Conformance suite first.** Done: recorded fixtures and loopback-server scenarios, written as
   data before the code they test. The runner is written with each component, in Rust.
2. **Types and errors.** Done: messages with parts, attachments, tool descriptors, calls and
   results, events and completions, usage and timing, the error taxonomy, `Limits`, `Mode`, and
   `Think`. Their serde form is pinned against the conformance notation.
3. **Decoder.** Done: `svir::openai::chat::Decoder` with SSE framing, tool-call assembly,
   limits, `<think>` splitting, live reasoning, strict and lenient modes, and timing. All 87 decoder
   cases pass in `tests/conformance_decoder.rs`.
4. **Encoder.** Done: `svir::openai::chat::Encoder` and `Body`, with the exact length,
   attachments from memory and from disk, tools, tool calls and results, reasoning sent back, and
   admission. All 45 encoder cases pass in `tests/conformance_encoder.rs`, at every block size
   and from memory.
5. **Transport and compatibility.** Done: `Client` and its builder, `EventStream`, the HTTP seam
   with the hyper backend, authentication, status mapping, timeouts, cancellation, optional-field
   learning, and model listing. All 59 transport cases pass in `tests/conformance_transport.rs`;
   the `Retry-After` date case (O7) is pending.
6. **Layers.** Done: `svir::layer::{Layer, Next}`, `.layer(..)` and `.wrap(..)`, `Retry`,
   `Timeout`, and `Trace`, with the stream methods they use (D28). Tested against a scripted
   backend in `tests/layers.rs`.
7. **Tools.** Done: the `Toolbox` trait and the `Tools` registry, with schemas from types behind
   `schemars`. `tests/tool_loop.rs` runs the loop that feeds results back. The MCP bridge is
   neva's work, behind its `svir` feature (D18).
8. **Examples and live runs.** Done: `examples/` for each level of use, and `tests/live.rs`, an
   opt-in run against a real model server: a whole answer, a stream, a conversation, a tool call,
   an image and a text file, an output limit, cancellation, a deadline. Run against LM Studio, it
   found the `event: error` event (wire-protocol 3.5) and led to D29-D31. Run against mlx-lm
   and mlx-vlm, it found reasoning sent twice and errors reported in `detail`, and led to D43
   and D44. Run against llama.cpp, it confirmed how D30 reads its overflow. Run against vLLM, it
   found a call of a named function finished with `stop`, and led to D45. HTTPS was exercised by
   hand against public endpoints.
9. **First consumer.** A chat backend moves over; its existing tests must pass unchanged. An agent
   engine follows when convenient.
10. **`testing`.** Done: `svir::testing`, a scripted model server for callers' tests (P22):
    `MockServer` on loopback and `Scripted` as a backend, playing the same `Reply` script, and
    `Answer`, written for each wire API and tested against its decoder. The transport cases run
    on `MockServer`, and `tests/layers.rs` and `tests/tool_loop.rs` on `Scripted`.
11. **Anthropic Messages.** Done in code: `Client::anthropic()` and `svir::anthropic::messages`,
    with signed and redacted thinking, a completion that keeps its blocks in order, effort as
    adaptive thinking, and the paged model listing (D50-D55, P18, P19). All 38 decoder, 30
    encoder, and 10 transport cases in `tests/conformance/anthropic/` pass. Run live against LM
    Studio (`SVIR_API=anthropic` in `tests/live.rs`): with Qwen3.8, 11 of 13 pass, the tool loop
    with thinking sent back included; the two that fail ask for a named tool and a schema,
    which LM Studio's Messages endpoint ignores. With inkling-2-mini, 10 of 13, as LM Studio
    does not parse that model's format (wire-protocol-anthropic 6.1). Two answers are recorded
    as fixtures. Against the hosted API with Haiku 5.5, all 13 pass (wire-protocol-anthropic
    6.0).
12. **OpenAI Responses.** Done in code: `Client::openai_responses(url)` and
    `svir::openai::responses`, stateless with `store: false`, function tools only, encrypted
    reasoning items sent back with their IDs, and effort alone, with no summary asked for
    (D57-D61, P20, P21). All 38 decoder, 29 encoder, and 7 transport cases in
    `tests/conformance/responses/` pass. Run live against LM Studio with Qwen3.8
    (`SVIR_API=responses` in `tests/live.rs`): 11 of 13 pass, the tool loop with reasoning sent
    back included; the two that fail ask for an output limit, which LM Studio reports as a
    completed answer, and a schema, which its Responses endpoint drops
    (wire-protocol-responses 5.1). Two answers are recorded as fixtures. Not yet run against the
    hosted API.

## Conformance suite

The suite is data: see [tests/conformance](../tests/conformance/README.md) for the format. It is
written for all three components:

- `decoder/`: 87 cases. Framing, reasoning and `<think>` splitting, refusals, tool-call assembly,
  usage, limits, errors inside the stream, and strict and lenient outcomes for each.
- `encoder/`: 45 cases. Content layout, attachments at every size around the block size, exact
  length and repeatability, declared escaped lengths, reasoning and tool round trips, failed tool
  results, tool choice and response format, admission.
- `transport/`: 59 cases. Authentication, the caller's headers, status mapping, the stream,
  timeouts, cancellation, base URLs, model listing, and compatibility learning, against a
  scripted loopback server.
- `responses/`: the same three for the Responses API. 38 decoder cases on output items,
  encrypted reasoning and its summaries, tool calls, how a response ends, usage, and unknown
  events and items; 29 encoder cases on the items, reasoning sent back, effort, tool choice,
  response format, and admission; 7 transport cases on the endpoint, `store: false`, status
  mapping with no lean retry, and the model listing.
- `anthropic/`: the same three for the Messages API. 38 decoder cases on blocks, signed and
  redacted thinking, tool calls, stop reasons, usage, and unknown events; 30 encoder cases on the
  layout, thinking sent back, effort, tool choice, response format, and admission; 10 transport
  cases on the version and key headers, status mapping, and the paged model listing.

Cases that depend on an open decision name it in `open`. Not expressible as data:

### Timing (unit test, needs a clock)

- Tokens per second only with more than one visible token over at least 50 ms (P7).

### Live (opt-in)

`tests/live.rs`, never part of the default run:

```sh
SVIR_MODEL=<model> cargo test --test live -- --ignored --test-threads=1
```

It includes a bounded session with a tool-capable model: at least one tool call before the final
answer, with the reported usage counted.
