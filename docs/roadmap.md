# Roadmap

The order of work: what is done, and what comes next. Decisions are in
[decisions.md](decisions.md); planned work has an issue on
[GitHub](https://github.com/RomanEmreis/svir/issues).

## Done

In the order it was built, each step reviewable on its own:

1. **Conformance suite first.** Recorded fixtures and loopback-server scenarios, written as data
   before the code they test ([tests/conformance](../tests/conformance/README.md)). The runner is
   written with each component, in Rust.
2. **Types and errors.** Messages with parts, attachments, tool descriptors, calls and results,
   events and completions, usage and timing, the error taxonomy, `Limits`, `Mode`, and `Think`,
   with their serde form pinned against the conformance notation.
3. **Decoder.** `svir::openai::chat::Decoder`: SSE framing, tool-call assembly, limits, `<think>`
   splitting, live reasoning, strict and lenient modes, and timing.
4. **Encoder.** `svir::openai::chat::Encoder` and `Body`: the exact length, attachments from
   memory and from disk, tools, tool calls and results, reasoning sent back, and admission.
5. **Transport and compatibility.** `Client` and its builder, `EventStream`, the HTTP seam with
   the hyper backend, authentication, status mapping, timeouts, cancellation, optional-field
   learning, and model listing.
6. **Layers.** `svir::layer::{Layer, Next}`, `.layer(..)` and `.wrap(..)`, `Retry`, `Timeout`,
   and `Trace`, with the stream methods they use (D28).
7. **Tools.** The `Toolbox` trait and the `Tools` registry, with schemas from types behind
   `schemars`. The MCP bridge is neva's work, behind its `svir` feature (D18).
8. **Examples and live runs.** `examples/` for each level of use, and `tests/live.rs`, an opt-in
   run against a real model server. Runs against LM Studio, mlx-lm and mlx-vlm, llama.cpp, and
   vLLM led to D29-D31 and D43-D45; what each server does is in
   [wire-protocol.md](wire-protocol.md). HTTPS was exercised by hand against public endpoints.
9. **`testing`.** `svir::testing`, a scripted model server for callers' tests (P22), which the
   transport cases, the layers, and the tool loop run on.
10. **Anthropic Messages.** `Client::anthropic()` and `svir::anthropic::messages` (D50-D55, P18,
    P19). Run live against LM Studio and against the hosted API
    ([wire-protocol-anthropic.md](wire-protocol-anthropic.md#6-observed-servers)).
11. **OpenAI Responses.** `Client::openai_responses(url)` and `svir::openai::responses`
    (D57-D61, P20, P21). Run live against LM Studio and Azure OpenAI
    ([wire-protocol-responses.md](wire-protocol-responses.md#5-observed-servers)); not yet against
    OpenAI's own endpoint.

## Next

- **First consumer.** A chat backend moves over; its existing tests must pass unchanged. An agent
  engine follows when convenient.
- **A live run against the Responses API at OpenAI itself.**
- **The open questions** in [decisions.md](decisions.md#open), each settled in its issue before
  the code that depends on it.
