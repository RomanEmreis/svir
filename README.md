# svir

A small, composable Rust SDK for talking to large language models: the wire protocol between your
application and a model server, and nothing it does not need.

[![latest](https://img.shields.io/badge/latest-0.2.1-blue)](https://crates.io/crates/svir)
[![rustc](https://img.shields.io/badge/rustc-1.85+-964B00)](https://releases.rs/docs/1.85.0/)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-violet.svg)](#license)
[![CI](https://github.com/RomanEmreis/svir/actions/workflows/rust.yml/badge.svg)](https://github.com/RomanEmreis/svir/actions/workflows/rust.yml)
[![Release](https://github.com/RomanEmreis/svir/actions/workflows/release.yml/badge.svg)](https://github.com/RomanEmreis/svir/actions/workflows/release.yml)

> **Status**: svir is in preview. The public API may still change between `0.x` releases; what
> changed is in the [changelog](CHANGELOG.md), and why it is the way it is in [docs/](docs/).

[API Docs](https://docs.rs/svir/latest/svir/) | [Examples](examples/) | [Design record](docs/)

## The name

The Svir is the river that joins Lake Onega to Lake Ladoga; the Neva then carries that water from
Ladoga to the Baltic. svir sits in the same family as [volga](https://github.com/RomanEmreis/volga)
(HTTP) and [neva](https://github.com/RomanEmreis/neva) (MCP), and like its river it joins two
bodies of water that already exist: two independent, working implementations of the same
protocol, each strong where the other is weak.

## A first look

```toml
[dependencies]
svir = "0.2.1"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

```rust
use svir::prelude::*;

#[tokio::main]
async fn main() -> Result<(), svir::Error> {
    let client = Client::openai("http://127.0.0.1:1234").build()?;
    let request = Request::new("qwen3-27b")
        .system("Be precise.")
        .user("Why do rivers meander?");

    let mut stream = client.stream(&request).await?;
    while let Some(event) = stream.next().await {
        match event? {
            Event::Text(piece) => print!("{piece}"),
            Event::Completed(done) => println!("\n{:?}", done.usage),
            _ => {}
        }
    }

    Ok(())
}
```

`client.complete(&request)` returns the whole answer instead. Dropping the stream cancels the
request.

The same request goes to the Anthropic Messages API through `Client::anthropic()`, once it sets
`max_tokens`, which that API requires:

```rust,ignore
let claude = Client::anthropic().api_key_env("ANTHROPIC_API_KEY").build()?;
let answer = claude.complete(request.max_tokens(4096)).await?;
```

And to the OpenAI Responses API through `Client::openai_responses(url)`, which stores nothing on
the server and sends the encrypted reasoning of earlier answers back with them:

```rust,ignore
let openai = Client::openai_responses("https://api.openai.com")
    .api_key_env("OPENAI_API_KEY")
    .build()?;
let answer = openai.complete(&request).await?;
```

Plain HTTP is all a server on loopback needs. For HTTPS, pick a crypto provider for rustls:
`features = ["tls-ring"]`, or `["tls-aws-lc"]` for a build that has aws-lc-rs already. Without
either, an `https` URL is refused when the client is built.

## What it covers

Three wire APIs, behind the same types: OpenAI-compatible Chat Completions streaming, as served by
LM Studio, mlx-lm, llama.cpp, vLLM, and hosted endpoints, the OpenAI Responses API, and the
Anthropic Messages API.

- **Types**: messages with text, image, and file parts; tool descriptors, calls, and results; a
  tool call required or forbidden; an answer as JSON, or JSON to a schema; usage; finish reasons;
  a typed error.
- **Encoder**: the request body streamed from disk, attachments included, with an exact
  `Content-Length` known before the first byte. That length is also the context estimate, with
  each image capped at what a model may charge for one.
- **Decoder**: SSE framing, tool calls assembled across deltas, reasoning from
  `reasoning_content`, `reasoning`, inline `<think>` tags, signed thinking blocks, or encrypted
  reasoning items, usage,
  errors inside the stream, and hard limits. Strict by default, lenient on request. An answer
  keeps its blocks in order, so it goes back to the server as it came.
- **Transport**: HTTP, and HTTPS through rustls with ring or aws-lc-rs, with optional Bearer
  authentication and headers of the caller's own, typed status mapping, timeouts, and
  cancellation by drop.
- **Compatibility**: a server that rejects optional fields such as `reasoning_effort` is detected
  once and remembered, unless the caller turns that retry off. What the answer must meet, a tool
  choice or a response format, is never dropped.

On top of that core, opt-in:

- **Layers**: middleware around every call, with `Retry`, `Timeout`, and `Trace` built in.
- **Tools**: a `Toolbox` trait for anything that describes tools to a model and answers its
  calls, and `Tools`, a plain registry of typed handlers. No macros: tools defined for MCP with
  neva can be handed to a model through neva's side of the bridge.
- **Testing**: a scripted model server for the application's own tests (feature `testing`), on
  loopback or as an HTTP backend with no socket, with answers, tool calls, stalls, and errors
  written as each wire API streams them.

Not covered, on purpose: an agent loop, session history, storage, and MCP. Those belong to the
application; svir gives it the pieces to build them.

## Examples

[examples/](examples/) has one short program per way of using svir. They take the server from
`SVIR_URL` (`http://127.0.0.1:1234` unless set) and the model from `SVIR_MODEL`:

```sh
cargo run --example models
SVIR_MODEL=<model> cargo run --example stream
```

| Example | Shows |
| --- | --- |
| `models` | The models a server has |
| `complete` | The whole answer, its token counts and speed |
| `stream` | An answer as it arrives: reasoning, then text |
| `chat` | A conversation; the caller keeps the history |
| `attachments` | An image read from disk and a text file in one message |
| `tools` | A `Tools` registry and the loop that feeds results back |
| `tools_typed` | Tool schemas derived from types (feature `schemars`), calls shown as they stream |
| `structured` | An answer as JSON matching the schema of a type (feature `schemars`), parsed back into it |
| `toolbox` | A tool set of one's own, with shared state |
| `layers` | `Retry`, `Timeout`, a closure, and a layer of one's own |
| `relay` | A proxy: the server's bytes passed on unchanged and decoded on the way past |
| `codec` | The encoder and decoder alone, with no client and no server |

## Principles

- **Protocol at the core, building blocks on top.** svir fits under a chat backend and under an
  agent engine without either bending around it; layers and tools are opt-in.
- **Nothing is lost silently.** Tool-call IDs, reasoning, and provider continuation data survive
  a round trip. A feature an adapter cannot represent is an explicit error, not a dropped field.
- **Wire types stay in adapters.** Shared types describe what the caller needs, not the union of
  every provider's JSON.
- **Complete before executable.** A partially streamed tool call is display data only, and so is
  a call the output limit cut off.
- **Strict and bounded by default.** Unknown input is an error unless the caller asks for
  leniency. Bytes, events, and tool calls always have limits, and reaching one is a typed outcome.
- **Credentials stay out of the record.** Keys and header values never reach errors, events,
  or logs.
- **Testable without a model.** Recorded fixtures and a loopback server by default; live model
  tests are opt-in.

## Documentation

- [Architecture](docs/architecture.md) -- boundaries, components, events, strictness, errors
- [Wire protocol](docs/wire-protocol.md) -- Chat Completions facts and observed server behavior
- [Decisions](docs/decisions.md) -- accepted, proposed, and open
- [Roadmap](docs/roadmap.md) -- order of work and what is left to write
- [Conformance suite](tests/conformance/README.md) -- behavior vectors as data, independent of
  the API
- [Agent Skill](https://romanemreis.github.io/svir-docs/docs/agent-skill) -- svir for coding agents: the API, its traps, and code
  that compiles

## Contributing

Contributions are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md) and the
[Code of Conduct](CODE_OF_CONDUCT.md). To report a vulnerability, follow
[SECURITY.md](SECURITY.md) instead of opening an issue. Releases are listed in the
[changelog](CHANGELOG.md).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without
any additional terms or conditions.
