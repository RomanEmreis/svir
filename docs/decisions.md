# Decisions

The design record. Each entry is **Accepted** (agreed; change it only deliberately and record the
change here), **Proposed** (the working default until someone objects), or **Open** (needs a
decision before the code that depends on it).

## Accepted

### D1. A protocol core with opt-in building blocks, not an agent framework

svir is the protocol between an application and a model server: types, encoder, decoder,
transport, and compatibility handling. On top of that core sit opt-in building blocks: layers
(D15) and tool sets (D18). The core does not depend on them. There is no agent loop and no
session state (D6).

svir should be small, composable, and pleasant to use, fit both a chat backend and an agent
engine without either bending around it, and be useful to anyone with a similar job.

*Revised 2026-09-29: originally "a wire-protocol SDK" only; layers and a tool router were added
with the API design (D13-D19). Revised 2026-09-30: the router lost its `#[tool]` macro (D18).*

### D2. A standalone repository

svir has consumers in more than one repository and none of them owns it. It lives on its own, is
versioned independently, and is published on crates.io. Consumers develop against a local
checkout through `[patch]` with a path. Consumers adopt it incrementally: existing
implementations are not thrown away; what is appropriate from them moves into svir, and each
consumer switches over when convenient, keeping its own tests green.

### D3. Strict decoding by default

Strictness is a decoder policy, not two decoders. Strict (unknown means error) is the default,
with generous limits. Lenient (unknown means skip) is an explicit opt-in, for example for a chat
UI that prefers a partial answer to an error. The byte, event, and tool-call limits are on in both
modes; only their values change. See [Decoder](design/decoder.md#strict-and-lenient).

### D4. The core is a Stream of events

The decoder produces a `Stream` of `Result<Event, Error>`. A consumer that needs a pull interface
(scripted tests, replay) keeps its own trait and implements it over the stream. No such trait in
svir.

### D5. Tool calls are released only on completion

`ToolCallDelta` events exist for display. Executable calls appear only in `Completed`, after a
finish reason and `[DONE]`. A stream that ends earlier is `TruncatedStream`; partial arguments
are never executable. Neither are the calls of an answer the output limit cut off: they are kept
apart from the executable ones (D47).

### D6. No agent loop, for now

An engine that journals intent before effects and never repeats an effect with an unknown outcome
must not have to compete with a simpler loop in the library it depends on. Feeding tool results
back is a few lines of caller code (see [The API](design/api.md#four-levels)). A
small optional loop helper may be reconsidered later (O9).

### D7. MCP stays outside

svir provides tool descriptors, calls, and results, and the `Toolbox` trait (D18). svir does not
depend on an MCP SDK. The bridge from MCP tools to a `Toolbox` lives on the MCP side: in neva,
behind a `svir` feature (D18). MCP policy (allow lists, configuration, credentials) is always the
consumer's.

*Revised 2026-09-30: the bridge was "in the consumer or behind an optional svir feature".*

### D8. License: MIT OR Apache-2.0

Dual-licensed, the Rust ecosystem default. See `LICENSE-MIT` and `LICENSE-APACHE`.

### D9. First protocol: OpenAI-compatible Chat Completions streaming

It is what local servers (LM Studio, mlx-lm, llama.cpp, vLLM) and many hosted endpoints speak.
Other wire APIs come through their own client constructors (D13); which ones is O6.

### D10. A streamed body with an exact length

The encoder produces a body stream plus its exact length before the first byte, sent as
`Content-Length`. Attachments are read from disk block by block. The same length serves as the
conservative context-admission estimate, so admission needs no body in memory.

### D11. Compatibility learning is part of the transport

A 400 or 422 to a request carrying optional fields is retried without them, and what turns out to
be refused is left out of later requests through the same handle. The order of the attempts and
what is remembered are in D69. The retry can be turned off (D48).

*Revised 2026-12-24, for 0.2.5: one refusal left both fields out of every later request, for
every model behind the URL (#43).*

### D12. A typed error taxonomy

Errors are typed kinds with a `retryable` flag and an optional retry delay. See
[Errors](design/errors.md).

### D13. The API

Resolves O1. Shown whole in [The API](design/api.md).

**Client.** One `Client` type, not generic over the wire API, so the API can be chosen from
configuration at run time. It is generic over the HTTP backend, `Client<B = Hyper>` (D27): with
the built-in backend it is written `Client`, with no parameter. A constructor per wire API returns
a builder:

- `Client::openai(url)` for OpenAI-compatible servers. The URL is required: compatible servers
  live anywhere.
- `Client::anthropic()` for the Anthropic Messages API (D50): the hosted API by default,
  `.base_url()` to override. Others later (O6).

`.build()?` validates the URL (P4), resolves the key (D17), and assembles the layers (D15), once.
Builder methods have plain names (`api_key`, `layer`, `wrap`); `with()` is reserved for adding
parts to a message.

**Calls.** `client.complete(request)` returns one `Completion`; it collects a single answer and is
not a loop. `client.stream(request)` returns an `EventStream`: a `Stream<Item = Result<Event,
Error>>` that is `Send + Unpin + 'static`, so it can be moved into a spawned task, and that has its
own `next()`, so reading it needs no extension trait. `client.list_models()` lists models. Calls
accept a `Request` or a `&Request`.

**Requests.** `Request::new(model)`, then:

- `.system(text)`: the system prompt is a field of the request, not a message; each adapter puts
  it where its API expects it (first message, or a top-level field); an instruction given later
  is a `Message::system` (D72);
- `.user(text)` as a shortcut, `.message(Message)` in general;
- `.assistant(completion)` adds a model answer with its text, tool calls, and reasoning, so
  nothing needed for the next turn can be lost; `.tool_result(id, content)` and
  `.tool_results(results)` answer calls;
- `.tools(&toolbox)` with anything implementing `Toolbox` (D18), or `.tool(Tool)`;
- `.tool_choice(ToolChoice)` and `.response_format(format)`: what the answer must meet (D40);
- `.reasoning(Effort)`, `.max_tokens(n)`, `.temperature(t)`, `.send_reasoning(bool)`;
- `.cache(Cache)` and `.cache_system(Cache)`: what the Messages API caches (D71).

`Effort` is `Off`, `Minimal`, `Low`, `Medium`, `High`, `XHigh`, or `Max` (D46). Each adapter
maps it explicitly: Chat Completions sends `reasoning_effort` (`Off` as `none`); an API that takes
a thinking budget uses a documented, tested table. The Messages API takes adaptive thinking and an
effort level instead (D52).

**Messages.** `Message::user(text).with(part)`, parts kept in the order given (P12). Attachments do
no I/O when created: `Image::path(p)` and `TextFile::path(p)` record the path, and the size is
measured when the body is built and verified while it streams (P13). The media type comes from the
extension or `.media_type(..)`. In memory: `Image::bytes(buf, media_type)`,
`TextFile::text(name, text)`. An empty text next to images is left out. A text file's escaped
length can be declared, `.escaped_len(n)`, so the file is not read before it is sent (D39).

**Advanced use.** `svir::openai::chat::{Encoder, Decoder, Body}` for a custom transport or a proxy;
`Decoder::strict()` and `Decoder::lenient()` with `.limits(..)` and `.think(..)`.

Everyday imports come from `svir::prelude`.

### D14. One crate, no procedural macros

`svir` is one crate with features. It has no procedural macros and no `svir-macros` crate (D18).

| Feature | Adds |
| --- | --- |
| none | Types, the codec, and tool sets (`Toolbox`, `Tools`); attachments in memory only |
| `client` (default) | `Client`, `EventStream`, layers, the hyper and tokio transport (D25), attachments from disk |
| `tls-ring` | HTTPS in the built-in transport: rustls with the ring provider and the webpki roots (D34) |
| `tls-aws-lc` | HTTPS in the built-in transport: rustls with the aws-lc-rs provider and the webpki roots (D34) |
| `schemars` | `Tools::add`: tool input schemas derived from the types of handlers' arguments |
| `tracing` | The `Trace` layer |
| `testing` | `MockServer` and `Scripted`: a scripted model server on loopback or as a backend (P22) |

A crate family is for later, when a second wire API or a heavy optional part justifies it. A
wire API is not a feature unless it brings dependencies of its own (D56).

*Revised 2026-09-30: `svir-macros` and the `macros` feature were dropped with `#[tool]`. Revised
2026-09-30: the transport is hyper, not reqwest, and `tls` is its own feature (D25). Revised
2026-11-25, for 0.2: `tls` is `tls-ring`, and neither TLS feature is on by default (D34).
Revised 2026-12-06: scripted event streams became `Scripted`, a backend, so that tests without
a socket still run through the client (P22). Revised 2026-12-20, for 0.2.2: the TLS features
are for the built-in transport; a backend of the caller's own brings its TLS (D25, D34).*

### D15. Layers and middleware

A client is a stack of layers around the adapter. A layer wraps the provider-neutral call,
`Request -> Result<EventStream, Error>`, not HTTP, so the same layer works for every wire API.
Status mapping and compatibility learning sit below the layers, in the adapter; HTTP-level
settings go through a caller-supplied HTTP backend (D25).

- `.layer(L)` adds a reusable layer; `.wrap(|req, next| async move { ... next.run(req).await })`
  adds a closure, in the style of volga's middleware.
- The first layer added is the outermost.
- A layer may wrap the returned stream as well as the call: first-token and idle timeouts, usage
  metrics, and logging of whole answers need the events, not just the response headers.
- svir's own trait, friendly to closures and `async`; a tower adapter can come later as a feature.
- Built in: `Retry` (D16), `Timeout::first_token`, `Timeout::idle`, `Timeout::total`, and `Trace`
  (feature `tracing`). A `Fallback` to another client is a natural later addition.

### D16. Retries are opt-in, and only before the first event

Supersedes P3. svir does not retry by default: an engine that accounts for retries in its own
budget and journal must not have them happen underneath it. The `Retry` layer adds them:

- `Retry::connect(n)` retries connection failures, where the request never reached the server;
- `Retry::transient(n)` retries retryable kinds, honoring `Retry-After`, with backoff.

Neither retries once an event has been delivered, or the caller would see the same text twice.
In practice a retry covers a call that failed before the response started: a connection that could
not be made, a timeout waiting for it, or an error status. A failure inside the stream is never
retried, even one before its first event. The compatibility retry (D11) stays in the adapter:
nothing was generated.

A retry waits as long as the server asked (`Retry-After`), or else 500 ms, doubling each time
(`.backoff(..)` sets the start), and never more than 30 seconds. "Never reached the server" is a
mark on the error, `error.is_unsent()`, which a backend sets for a connection it could not make.

### D17. API keys

`.api_key(key)`, `.api_key_env(name)` (read at `build()`, with a clear error when unset), or
`.api_key_file(path)` (size-bounded, trimmed). The key is held as a `Secret`: redacted in `Debug`,
sent as a sensitive header, never in errors or events. svir never reads environment variables or
`.env` files implicitly; loading `.env` (for example with dotenvy) belongs to the application.

### D18. Tool sets: a trait, a plain registry, and no `#[tool]`

A tool is one concept wherever it is served: a name, a description, a JSON Schema for the input,
and a handler. An MCP tool and a function-calling tool match almost field for field. neva already
defines tools well: its `#[tool]` macro, schemas through schemars, argument names, sync and async
handlers, and dependency injection kept out of the schema. A second `#[tool]` in svir would be a
second implementation of the same thing, and a function served both over MCP and to a model would
carry two attributes. So svir has no tool macro.

**`Toolbox`.** svir defines the trait for anything that can describe tools to a model and answer
its calls:

```rust
pub trait Toolbox {
    fn tools(&self) -> Vec<Tool>;
    fn call(&self, call: &ToolCall) -> impl Future<Output = ToolResult> + Send;
}
```

`Request::tools(&toolbox)` takes the descriptors from it, and `toolbox.call(&call)` answers one
call. `toolbox.call_all(&calls)`, provided by the trait, answers several in order. Feeding the
answers back to the model is the caller's (D6).

**`Tools`.** A plain registry for callers without MCP, built explicitly and never from a global
registry, since different requests and agents use different tool sets:

```rust
let tools = Tools::new()
    .add("lookup", "Look up a value.", |args: Lookup| async move { lookup(args.value) });
```

`add(name, description, handler)` derives the input schema from the type of the handler's
arguments and needs the `schemars` feature; `add_tool(tool, handler)` takes a `Tool` that carries
its own schema and is always there. A tool added under a name already registered replaces the
earlier one.

Validating the arguments is deserializing them into the handler's type with serde: arguments that
do not fit never reach the handler. There is no separate JSON Schema validator, which would be a
heavy dependency for what the type already says. `tools.call(&call)` runs one handler; a failure
(an unknown tool, arguments that do not fit, an `Err` from the handler) becomes a tool result for
the model, flagged as a failure (D37), not an error of the request. A handler
returns a string, a JSON value, or a `Result` of either. `call.parse::<T>()` parses raw arguments
for callers without a registry. Resolves O8.

**The MCP bridge lives in neva**, behind a `svir` feature, and implements `Toolbox` twice:

- for neva's own tools, so a function written once with `#[neva::tool]` is served over MCP and
  handed to a model in the same process. Calling a tool in-process without an MCP session needs
  neva's internals, which is why the bridge belongs there;
- for `neva::Client`, so the tools of a remote MCP server are handed to a model: `list_tools`
  becomes the descriptors, `call_tool` forwards each call.

neva depends on svir optionally; svir never depends on neva. What the bridge has to settle, in
neva:

- tools that need an MCP session (elicitation, progress, sampling) get a detached context or a
  clear error when called in-process;
- an MCP result is content blocks and structured content, while a `ToolResult` is a string (P12):
  text is joined, structured content is sent as JSON text, and images or resources are an explicit
  error, not dropped silently;
- only tools visible to the model are offered to it.

The same pieces also compose without any bridge: an MCP tool whose handler calls svir, for
example one `ask(model, prompt)` tool that routes to different models by its arguments, needs only
`#[neva::tool]` and a `Client` injected through neva's dependency injection.

*Revised 2026-09-30: was "a tool router, with explicit registration" with svir's own `#[tool]`.*

### D19. The server's own message behind an accessor

Resolves O4. `error.server_message()` returns the server's text (bounded), so a chat UI can show
"Model not loaded". It is excluded from `Debug` and `Display`, so it does not reach logs or
journals by accident.

Two ways around that are closed:

- **A transport failure can quote the server.** HTTP/2 lets a server close a connection with a text
  of its own, and the error for it prints the text. What svir says of a failure comes only from
  causes whose words are not the server's: once the connection is open, hyper's own description
  and the system's. A refused certificate is told by the reason, without the names in it. The
  HTTP/2 error code is lost with the text; reading it would take a dependency on `h2`.
- **The message can quote the request.** A server may repeat the key it refused, and a UI may show
  the message. The API key and the values of the caller's headers are taken out of the message of
  an error response, each as a whole and only from 16 characters on: a shorter one is a
  placeholder, which may be a word of the message. A key the server masked itself stays as it is.

*Revised 2027-01-01, for 0.2.7.*

### D20. Raw passthrough for proxies

`client.send(request)` returns the server's bytes unchanged, as a `RawStream`, after status mapping
and compatibility handling; a `Decoder` can read them on the way past. A proxy that relays the stream to a browser
keeps its wire format. Whether a given proxy should relay svir events instead is its own choice.

### D21. Usage is requested by default

`include_usage` is on unless the client or the request turns it off. Nearly every caller wants
usage, and compatibility learning (D11) drops it on servers that reject it. The default lives in
the client: the `Encoder` on its own sends the field only when asked.

### D22. Public types are `#[non_exhaustive]` and serializable

They can grow without breaking callers, and consumers can store messages and completions. The
serde form is then a public contract: changing it is a breaking change.

### D23. `<think>` is split by default and never sent back

Resolves O2. `Think::Split` is the default: servers without a reasoning parser put the model's
reasoning inside the answer text, and without splitting it is shown as the answer and sent back
to the model on every turn. A caller whose answers legitimately contain the tag uses
`Think::Keep`.

Reasoning split out of `<think>` tags is not sent back, even with `.send_reasoning(true)`. Servers
that inline the tags read no reasoning field in a request, and the chat templates of such models
drop earlier reasoning from the history anyway; putting it back into the text would only spend
context. This is a documented rule, not a silent loss.

A `</think>` with no `<think>` before it is text. A chat template that opens the tag in the
prompt leaves only the closing marker in the answer, after the reasoning; by then the reasoning
has been delivered as text, and events are not taken back. Such a server needs its own reasoning
parser (wire-protocol 4).

*Revised 2026-10-09: the closing marker alone, seen from vLLM without its reasoning parser.*

### D24. An assistant message with tool calls and no text has empty-string content

Resolves O11. `"content": ""`, not `null`. The chat templates of many local models join `content`
as a string and fail on `null`, while an empty string is accepted everywhere.

### D25. The transport is hyper, behind a seam

The built-in transport is hyper with hyper-util's pooled client, not a full HTTP client library.
svir needs one POST and one GET, and P4 wants off nearly everything such a library adds:
redirects, proxy discovery, retries. hyper simply lacks them. Measured on a minimal program, the
dependency tree and the clean build are about a third of the alternative's (46 crates against 89
with TLS), and the TLS build needs no cmake.

- `client`: HTTP/1.1. `tls-ring` and `tls-aws-lc`: HTTPS through rustls with the ring or the
  aws-lc-rs provider and the webpki roots, and HTTP/2 by ALPN. Neither is on by default (D34).
  Without either, the built-in transport has no HTTPS, and an `https` URL for it is a `Config`
  error when the client is built.
- What hyper does not give, a caller brings: `svir::http::Backend` is the little of HTTP svir
  uses (a request with a body of known length in, a status, headers, and a byte stream out), and
  `.http(backend)` on the client builder replaces the built-in transport. A proxy, client
  certificates, or other roots are an implementation of that trait over a client that has them.
  Such a backend brings its TLS too, so an `https` URL needs no TLS feature with it; the rest of
  the URL is checked as for the built-in transport (P4). The seam is static (D27).
- Timeouts, status mapping, compatibility learning, and decoding sit above the seam, so they hold
  for any backend.
- Host names are ASCII: there is no IDNA conversion.

*Revised 2026-12-20, for 0.2.2: without a TLS feature, an `https` URL was refused whatever the
backend, so a backend with TLS of its own needed a feature that the client never used (#40).*

### D26. No compatibility retry for a context overflow

Resolves O3. A 400 or 422 whose `error.code` says the context overflowed is not about the optional
fields, so it is reported at once, without the lean retry of D11. The same holds for an overflow
recognized by its type or its message (D30), and for a prompt the content filter blocked (D36).

### D27. Nothing on the request path is boxed or dispatched dynamically

The types between a request and its answer have names, and the client is generic over its
backend:

- `Backend` has an associated `Body` type, the response's bytes, and
  `fn send(&self, request) -> impl Future<..> + Send`. An implementation writes an `async fn`; no
  future is boxed. One whose HTTP client gives a stream it cannot name uses the `BoxBody` alias
  for its `Body`, and pays for that itself.
- `Client<B = Hyper>`, `EventStream<B = Hyper>`, and `RawStream<B = Hyper>`. The default keeps
  the parameter out of sight for everyone on the built-in backend.
- The streams are state machines written by hand, with `poll_next`: `EventStream`, `RawStream`
  (the idle timeout), `HyperBody` (the response body), and `BodyStream` (the request body,
  reading attachments from disk).
- The one allocation left is the idle timer, a `Pin<Box<Sleep>>`: a box, not a trait object. It
  is what keeps the streams `Unpin`, so `stream.next().await` needs no pinning by the caller.

This buys no measurable speed: a request costs a network round trip and a model's generation. It
buys a request path with no hidden indirection, and backends that are plain `async fn`s.

Layers (D15) are a separate matter. A closure passed to `wrap` has a type no one can write, so a
client with layers needs its types erased somewhere to be stored in a struct. D28 decides where,
and leaves the path without layers as it is here.

*Revises D13 (the client was not generic) and D25 (the seam was a trait object), 2026-09-30.*

### D28. Layers are erased at their boundary, and shape the stream through its own methods

A client has the same type whatever its layers: `Client<B>`, storable in a struct. That is worth
more than a static stack, whose type grows with every layer and cannot be written at all once a
closure is in it.

- A layer is `Layer<B>`: `fn call(&self, request: Request, next: Next<B>) -> impl Future<..>`.
  An implementation writes an `async fn`. The client keeps its layers as trait objects and boxes
  one future per layer per request. A client without layers takes the path of D27 and boxes
  nothing.
- `Next<B>` is the rest of the stack. It owns what it needs, so a closure passed to `wrap` has no
  lifetimes to name, and it is cheap to clone, so `Retry` can run it again.
- A layer cannot change the type of the stream it passes on, so `EventStream` has the methods a
  layer needs: `first_token_by(deadline)`, `complete_by(deadline)`, `idle_timeout(limit)`, and
  `inspect(|item| ..)`, which watches every item without changing it. The timers and the
  inspectors are allocated only when a layer asks for them.
- "First token" is anything of the answer: text, reasoning, or a piece of a tool call. An answer
  that opens with a tool call has started.
- Layers work on events. `client.send()`, which returns raw bytes, and `client.list_models()` do
  not pass through them.
- `.http(backend)` comes before the layers, which are tied to the backend they were added for.
  Calling it after them is a `Config` error from `build()`, not a silent loss of the layers.
- With layers, a call clones its request once on the way in, since a layer owns the request it
  is given and may change it.

### D29. An error inside the stream is `Server`

Resolves O13. A server that reports a failure inside an open stream, as an error object in a
chunk or as an `event: error` event, has failed while answering. That is not a malformed stream,
so it is its own kind, `Server`, in strict and lenient mode alike, with the server's message
behind `server_message()`. It is not retryable: svir cannot tell a crash that will pass from a
request the server will refuse again, and part of the answer may already have been delivered. A
caller who knows its server better reads the message and decides.

An `error` event fails the stream whatever its data is: an error object, an object with a
message, or plain text.

### D30. A context overflow is recognized by code, type, or message

Resolves O15. Servers agree on no single sign of an overflow, and the application has to know:
it is the one failure answered by shortening the conversation. So an error the server reports
is `ContextOverflow` when any of these holds:

- `error.code` or `error.type` is `context_length_exceeded`, `context_window_exceeded`, or
  `exceed_context_size_error`;
- the message speaks of the `context length`, the `context size`, the `context window`, or the
  `context budget`, or of `compacted context`, or says the `prompt is too long`, in any letter
  case.

This applies to the body of a 400, 413, or 422, and to an error inside the stream (D29), which is
how LM Studio reports an overflow. On any other status the body does not change the kind: a 500
that mentions the context is still a transient failure.

Matching words is looser than matching a code, on purpose. The lists live in one place
(`openai/chat/overflow.rs`) and grow as servers are observed. A false match turns one
non-retryable error into another, and the server's own message is kept either way.

*Revised 2026-10-09: `context budget` and `compacted context` added, as mlx-vlm words its
overflows (wire-protocol 5); its message is its `detail` (D44). Revised 2026-11-26: `prompt is
too long` added, as the Messages API words a 400 for a prompt over the context window (D50).*

### D31. The answer text is what the server sent

Resolves O16. svir does not trim or otherwise tidy the text. A server that separates reasoning
itself may start the answer with the line breaks that followed it; a proxy has to relay them, and
a stored answer has to equal what was streamed. Trimming for display is the caller's choice.

### D32. The default wire limit is 64 MiB

The wire limit bounds the bytes of one response as they arrive, and a Chat Completions stream
spends a few hundred of them on every token: each event repeats the ID, the model, and the
choice around a delta of a few characters. Observed against a local server, that is about 250
bytes a token, so the first default, 4 MiB, cut off an answer after some 16,000 tokens. A
reasoning model passes that on a hard question, and the first application built on svir met it
at once.

The limit is there to stop a server that never ends, not to hold memory down: the decoder keeps
the answer, not the wire bytes, and the answer is a small fraction of them. 64 MiB is about a
quarter of a million tokens. The limits on one event (256 KiB) and on tool calls (64) are
unchanged.

### D33. An error carries the HTTP status

`error.status()` is the status of a response that was not a success, and `None` for every other
failure: a connection that could not be made, a timeout, an error inside a stream that began with
`200`. It is for a proxy that answers with the upstream's status. Everything else acts on the
kind, which means the same whatever the server; the status is kept beside it, not in place of it.

### D34. The crypto provider is the build's choice, and always passed explicitly

rustls has two providers, ring and aws-lc-rs, and picks a process default only when exactly one
of them is compiled in. A build that has both, because another dependency brings the other one,
has no default, and any code that calls `ClientConfig::builder()` without a provider panics. svir
passed its provider explicitly from the start, but a TLS feature on by default compiled ring in,
and that alone took the default away from a build that had aws-lc-rs already. Turning svir's
default features off avoided it, but only for a build that knew to.

- Neither TLS feature is on by default. HTTPS is a choice the build makes, and only the provider
  it chose is compiled in. `client` alone speaks plain HTTP, which is all a model server on
  loopback needs (P4).
- `tls-ring` uses ring: it builds without a C toolchain on every platform. `tls-aws-lc` uses
  aws-lc-rs, for a build that has it already or wants it. With both on, aws-lc-rs is used.
- Whichever it is, svir passes it to rustls explicitly and never depends on the default.
- `tls-aws-lc` prefers a post-quantum key exchange, `X25519MLKEM768`; ring has none. rustls
  deprecated its ring provider for that in 0.23.48, with nothing in its place. `tls-ring` stays,
  and stays the one the docs show first, because it builds everywhere. It lasts as long as rustls
  0.23 has the provider; the question comes back with the next rustls.
- An `https` URL for the built-in transport without either is `Config` when the client is
  built, and the error names both features.
- A backend of the caller's own (D25) brings its TLS, so its `https` URL is not refused. A
  feature turned on only to pass the check would compile a provider in for nothing, or bring in
  the second provider this decision keeps out of a build.

*Revised 2026-11-25, for 0.2: `tls` was on by default and meant ring. It is now `tls-ring`, and
neither TLS feature is on by default. The names say which provider each one is, and a manifest
that names `tls` fails to resolve rather than quietly losing HTTPS. Revised 2026-12-20, for
0.2.2: an `https` URL without a TLS feature was refused whatever the backend (#40). Revised
2026-12-22, for 0.2.4: what the choice means for the key exchange, and how long `tls-ring` lasts
(#51).*

### D35. A filtered answer is its own finish reason; other answer-changing anomalies fail

A content filter that stops the answer is an outcome, not a malformed stream: the server says why
it stopped, and the text before that point was sent. It is `FinishReason::ContentFilter` in both
modes, and the completion keeps that text as the server sent it (D31), so a caller can show it
and say why it ends. That text may hold what the filter flagged: an asynchronous filter vets it
only after streaming it, and even without one Azure was recorded streaming a blocklisted word
before the block. A caller that shows the text withdraws it on this finish. Tool calls with it
are `Protocol`, as with `stop`: the filter may have cut a call short, or flagged it, and a call
is released only whole and clean (D5).

An asynchronous filter streams the answer unvetted and reports on it afterwards, in annotations:
a choice with `content_filter_offsets` and no delta, in a chunk with an empty `id` and `model`.
An annotation carries nothing of the answer, so it is not content, and its `id` and `model` are
not the stream's. Annotations interleave with the answer and follow its finish, and a block is
the answer's finish, `ContentFilter`, wherever it comes:

- an annotation whose `content_filter_results` mark a category or a blocklist `filtered: true`
  is a block, with or without a finish reason. Recorded, a blocklisted word the filter caught
  only after the model's `stop` came this way, with `finish_reason: null`, and the answer that
  held it ten times would otherwise complete as clean. The verdict is kept, not its place, so
  content after it is not content after the finish;
- `content_filter` as an annotation's finish reason is a block too, as the filter sends it while
  the answer is still streaming, and the stream ends there;
- `detected: true` without `filtered` is what a filter set to annotate only reports, and blocks
  nothing; an annotation that blocks nothing is skipped, before the finish or after it;
- any other finish reason in an annotation is `Unsupported`.

The filter's verdict on text already sent is the stronger statement: a block turns the model's
`stop`, `length`, or `tool_calls` into `ContentFilter`. The offsets are not passed on. They are
documented to count characters from the start of the prompt as the server rendered it, which
svir cannot map onto the answer's text, and recorded they do not behave as documented (see
[wire-protocol.md](wire-protocol.md#37-content-filtering)).

Any other finish reason svir does not know, and content after the finish reason, are
`Unsupported` in both modes. An unknown reason may mean the answer is not what it looks like;
content after the finish is a server that contradicts itself about where the answer ends. Lenient
mode does not produce an answer that may be wrong (P8). Resolves O12.

*Revised 2026-10-02: annotations were `Unsupported` in both modes, until they were read (#12);
the text before a `ContentFilter` finish was said to have passed the filter in Azure's default
mode, until a recording showed otherwise.*

### D36. A prompt the content filter blocked is its own error kind

A content filter that blocks the prompt rejects the request with 400 and `error.code` of
`content_filter` (Azure OpenAI). That is not a server that cannot do something, so it is not
`Unsupported`: it is `ContentFilter`, not retryable, since the same prompt is blocked again. It
sits next to `FinishReason::ContentFilter` (D35), the filter stopping an answer.

It is told by the code alone, in the body of a 400, 413, or 422, as an overflow is (D30); the
code is specific, so a match cannot be false. The words of the message are not read, and the
code means nothing on any other status.

Such a rejection is not about the optional fields, so it is reported without the compatibility
retry (D11), as an overflow is (D26). Otherwise the blocked prompt is sent twice, and its
evaluation billed twice. More generally, the retry follows only a rejection whose body explains
nothing, `Unsupported`.

### D37. A failed tool result is flagged

Resolves O14. `ToolResult` has `is_error`, set by `ToolResult::error(call_id, message)`. `Tools`
sets it for an unknown tool, arguments that do not fit, and an `Err` from a handler, and the
content is then what went wrong, with nothing added.

Each wire API tells the model as it can. Chat Completions has no field for it, so its encoder
writes `error: ` before the content. That is the text `Tools` sent before the flag existed, so
nothing changes on the wire for its users, and the flag is not dropped for a result the caller
built. An API with a field of its own sets that field and sends the content as it is, with no
prefix.

It is a field now, before a second wire API exists, because it changes the serde form of a public
type (D22), which only gets more expensive. The change is additive: `is_error` is written only
when it is true.

### D38. The caller's headers are set on the builder

`ClientBuilder::header(name, value)` adds a header to every request the client sends, the model
listing included: for a gateway or a hosted endpoint that asks for attribution, an organization or
a project, or a key under a name of its own. Names are not case-sensitive and are sent lowercase;
setting a name again replaces the earlier value.

`build()` validates them, `Config` otherwise: a name must be a header name; a value must be ASCII
with no control character but a tab, so it cannot end the header early and start another; and the
headers svir writes itself, or that frame the request, are refused: `authorization`,
`content-type`, `content-length`, `accept`, `host`, `transfer-encoding`, `connection`, and
`anthropic-version` (D50). The API key stays with `api_key` (D17), where it is checked and
withheld.

Any value may be a credential, so every one is treated as one: withheld from the `Debug` output
of the client and of an `HttpRequest`, and sent as a sensitive header by the built-in backend.
Only `content-type` and `accept` are shown. An error names the header, never its value.

Not part of this: a public constructor for the built-in `Hyper` backend, so that a caller's
backend could wrap it, and headers per request, which a layer cannot add since layers work above
HTTP. Each is its own decision, when it is needed. The headers are validated and kept with the
`http` crate's types, which hyper brings, and handed to the backend as text, as the seam carries
them (D25); whether the seam should carry those types instead is O17.

### D39. A text file's escaped length can be declared

The length of a text file once escaped into a JSON string takes a read of the whole file to
measure, before the file is read again to be sent. An application that keeps files, a chat
backend for one, can measure it once, as the file arrives, and store it.
`TextFile::escaped_len(n)` declares it, and `svir::body::escaped_len(bytes)` measures it as svir
escapes, summed over the blocks the file is read in. With it, `encode_files` looks up the file's
size and reads nothing. The declared length is checked where it is used:

- a length the size rules out (every byte escapes to 1, 2, or 6 bytes) fails when the body is
  built;
- otherwise the body stream counts what the file encodes to, as for any attachment, and fails
  with `Attachment` rather than send a body that disagrees with its `Content-Length` (P13);
- the stream checks that a text file is UTF-8 as it reads it, since nothing may have read it
  before. Without a declared length the file is checked twice, when measured and when sent,
  which also catches a file replaced in between by one of the same lengths that is not text;
- text in memory is measured anyway, and a declared length that disagrees fails when the body is
  built.

### D40. A tool choice and a response format are requirements, never dropped

Resolves the first two questions of #4. A request says whether the model may call a tool, and
what shape its answer takes, in types that fit every wire API with tool calling and structured
output, not in the Chat Completions JSON (O6):

- `ToolChoice` is `Auto` (the model decides; the default), `None` (no call), `Required` (a call
  of any tool offered), or `Tool(name)` (a call of that tool). Chat Completions and the Responses
  API have the four as `auto`, `none`, `required`, and a named function; Anthropic Messages as
  `auto`, `none`, `any`, and `tool`.
- `ResponseFormat` is `Text` (the default), `Json` (a JSON object of any shape), or a `Schema`:
  a JSON Schema the answer must match, with a name, which Chat Completions and the Responses API
  require, and `strict` (D41). `Schema::of::<T>()` derives it from a type under the `schemars`
  feature and names it after the type, as `Tools::add` derives a tool's input (D18). How an API
  with no mode for JSON of any shape maps `Json` is settled with its adapter (O6).

The body carries what the request sets (P11). `Auto` and `Text` are every server's default and
are not sent; neither is `None` in a request that offers no tools, which has nothing to forbid
and which a server may reject for a tool choice without tools. A requirement that cannot be met
is not sent at all: a call required of a request that offers no tools, or of a tool it does not
offer, is `Unsupported` when the request is encoded, as a part a role cannot carry is. It is
told from the request alone, so it fails before any attachment is read from disk.

They are not optional fields in the sense of D11. `reasoning_effort` and `stream_options` can be
left out without changing what the answer is: the effort is a hint, and usage is reported or
not. A tool choice and a response format are what the answer must meet. Without them it is not
what was asked for, and the caller acts on it as if it were: it runs the tool it required, or
parses the JSON it asked for. So the lean retry keeps them, later requests to a model that refused
an optional field still carry them, and their presence alone triggers no retry. A server that does
not take them rejects the request, `Unsupported` with its message, and the caller decides what to
ask instead.

A server may also take a requirement and not keep it: LM Studio accepts `required` and answers
without a call. svir does not check the answer against the tool choice, as it does not check it
against a schema (D41). The completion says what the model did: the caller reads its `calls` as
it parses its text.

### D41. Structured output is parsed, not validated

Resolves the last question of #4. The decoder does not check an answer against the schema it
was asked to match. That takes a JSON Schema validator, a heavy dependency for what a type
already says (D18), and only the caller knows whether an answer that does not fit is an error
or a reason to ask again. `Completion::parse::<T>()` reads the text into `T` with serde, as
`ToolCall::parse` reads arguments; an answer the type does not fit is serde's error.

Only a whole answer is parsed, one that finished with `Stop`; any other finish is an error before
the text is read. Valid JSON is not enough. An answer the output limit cut off can be valid, a
number at the root cut short for one, and the guidance for structured output is to treat
`length` as incomplete before reading anything; a refusal (D42) or a filtered answer (D35) is
not the answer asked for, nor is the text beside tool calls. The error is a serde error too,
made with `de::Error::custom`, so `parse` keeps `ToolCall::parse`'s signature. A caller that
wants such text anyway reads it with `serde_json` itself.

Whether the answer keeps to the schema is the server's part. Local servers constrain sampling to
it. OpenAI and Azure OpenAI guarantee it only in strict mode, which also asks more of the schema:
every property required, and `additionalProperties: false` on every object. So `strict` is the
caller's to set, `Schema::strict(true)`, and is sent only then. Always on, it would make a schema
derived from a type fail on those servers unless the type is written for it; rewritten by svir
to fit, the schema would no longer say what the type says.

`parse` reads the text alone, never the reasoning. LM Studio holds a reasoning model's reasoning
to the schema too, and with reasoning on sends the whole JSON as reasoning and no text. Reading
the reasoning when the text is empty would work there, and would take reasoning for the answer
everywhere else; implying `reasoning_effort: none` with a format would send what the request did
not set (P11). The text stays what the server sent (D31), and a caller of such a server asks for
`Effort::Off` with the format.

*Revised 2026-10-08, in review: `parse` read the text whatever the finish, and an answer the
output limit cut off was said never to parse.*

### D42. A refusal is its own finish reason, and its text is the answer's

A model may refuse to answer, and say why. Chat Completions sends that in `refusal`, in pieces as
`content` comes, with `content` null and the finish `stop`; OpenAI does, above all for a
structured answer it will not give (D40). A refusal is the answer, not input outside the
protocol: strict mode failed it as `Unsupported`, and lenient mode dropped it and completed with
no text at all.

It is `FinishReason::Refusal`, and the refusal's text is the completion's `text`, streamed as
`Event::Text`, as the text before a `ContentFilter` finish is kept (D35). A chat UI shows it with
no code of its own, and a caller that asked for a format learns from the finish that the text
does not have it; `parse` fails on it. Anthropic Messages ends a refused answer with a stop
reason of `refusal`, and the Responses API has a refusal part of its own, so the finish is
neutral (O6).

- A refusal makes the finish `Refusal` whether the model stopped or the output limit cut it off.
  A content filter's block is still `ContentFilter`, the stronger statement (D35).
- Content and a refusal in one answer, in either order, are `Protocol` in both modes: the server
  contradicts itself about what the answer is (P8). So is a refusal with tool calls. On the
  Messages API a refusal is a stop, not a kind of content, and may come after a call or inside
  one: there the calls are cut calls, never to run (D47), and the finish is `Refusal`.
- An empty or null `refusal` is no refusal: Azure sends `"refusal": null` on every first delta.

Added to the next request, the refusal is the model's text and goes back as `content`; the
`refusal` field of an assistant message is not written.

*Revised 2026-12-22, for 0.2.4: a Messages refusal with calls was `Protocol`, and its text and
usage were lost.*

### D43. One reasoning text under both keys is one piece

mlx-vlm sends every piece of reasoning under `reasoning_content` and again under `reasoning`, its
alias for it, in the same delta. Read as two carriers (P5), the reasoning arrived twice: two live
events for every piece, and two copies in the completion.

The same text under both keys in one delta is one piece of reasoning, emitted and kept once under
`reasoning_content`, and sent back under it (2.2 in wire-protocol); a server that sends both
takes either. Different texts in one delta are two carriers, as before: no server was seen to
send them, and nothing would tell which one to drop. The comparison is per delta, so it does not
depend on chunking (P9).

### D44. A body with no `error` is read for its `detail`

D19 keeps the server's own message. mlx-vlm reports no `error`: its errors are
`{"detail": "<message>"}`, and a body it cannot read is 422 with a list of validation errors,
each with its message under `msg`. Read for `error` alone, its errors had no message at all, and
an overflow it reported only in words was not recognized (D30).

When a JSON body has no `error`, its `detail` is the server's message: the string, or the first
validation error's `msg`. The first error is the one a person reads first; the rest stay on the
server's side. An `error`, when present, wins. The message is then held to D30 like any other,
on the same statuses.

### D45. Calls with a `stop` finish are an answer of calls

wire-protocol 3.3 has a server finish with `tool_calls` exactly when there are calls, and svir
held it to that: calls with a `stop` finish were `Protocol` in both modes. OpenAI and vLLM finish
with `stop` when the request named the function to call (`ToolChoice::tool(name)`, D40), and with
`tool_calls` for `auto` and `required`. A call required by name failed against exactly the
servers that keep the requirement.

Calls with a `stop` finish are an answer of calls: the completion carries them, and its finish is
`ToolCalls`, in both modes. The calls are complete, since the finish and `[DONE]` both arrived,
and a caller's loop goes on telling an answer of calls by its finish. The finish is a fact about
the answer, not about the server's wording of it. A `tool_calls` finish with no calls, and calls
with a `content_filter` finish, are still `Protocol`: the first has nothing to run, and in the
second a filter may have cut a call short (D35).

### D46. Effort has every level Chat Completions names

OpenAI's reasoning guide names seven levels of `reasoning_effort`: `none`, `minimal`, `low`,
`medium`, `high`, `xhigh`, and `max`, the most; which of them a model takes is the model's.
`Effort` had five. A caller with `minimal` or `max` in its settings could not ask for them, and
`XHigh` was said to be as much as the model offers, which `max` is.

`Effort` is `Off`, `Minimal`, `Low`, `Medium`, `High`, `XHigh`, and `Max`. Chat Completions sends
each by its name, `Off` as `none` (D13). `Max` is as much as the model offers; `XHigh` is the
level between `High` and `Max`. The serde form of the five there were is unchanged (D22); the new
ones are `minimal` and `max`.

A level is sent as the request sets it, never moved to a nearby one the server is thought to take
(P11). Which levels a model takes is not known before it answers, and a level the caller did not
ask for is a setting it did not choose. A server that does not take one rejects the request: vLLM
with Qwen3.8 rejected `high` with 400 (wire-protocol 2.5). The lean retry then leaves the effort
out (D11), unless it is turned off (D48). The Messages API maps six of them to its own levels and
has none for `Minimal` (D52).

### D47. Calls the output limit cut off are kept apart, and never run

A `length` finish says the output limit stopped the model. Any call it had begun may be cut
short: its arguments, its name, even its ID may not have arrived. Nothing on the wire tells a
whole call from a cut one. Pieces of different calls interleave (wire-protocol 3.3), and
arguments cut short can still be valid JSON, a number cut short for one (D41).

svir put the calls of such an answer in `calls` once each had an ID and a name, where they look
executable. Added to the next request, they went back as calls the server expects results for. A
call with no ID or no name failed the whole answer as `Protocol`, and its text and usage with it,
which a caller wants: to show what arrived, to record it, or to ask the model to go on.

With a `Length` finish, `calls` is empty, and every call the answer began is in
`Completion::cut_calls`, in index order, with what arrived of it. A cut call is a
`ToolCallDelta`: its index, its ID and its name when they arrived, and its arguments as
received. It is the shape a display already builds from the pieces, and it is not a `ToolCall`,
so a tool set cannot be handed it (D18). In both modes:

- a call with no ID or no name is no error with a `Length` finish; with any other finish it is
  `Protocol`, as before;
- indices that are not contiguous, and two calls with one ID, are still `Protocol`: the server
  contradicts itself, which no cut explains;
- the tool-call limit holds as before.

Added to the next request, the answer is its text and its reasoning. Cut calls are not sent back,
so the server waits for no results; a caller that wants the model to go on says so in the next
message.

A server may contradict itself about how the answer ended. The word that keeps a call from running
counts:

- on the Messages API, a second stop reason other than the first is `Protocol`, and a block after
  the stop reason is `Unsupported`, as content after the finish is on Chat Completions (D35);
- on the Responses API, `response.completed` for a response whose own `status` is `incomplete`, or
  that has a reason to have stopped, ends as `response.incomplete` does; one that carries an error,
  or has the status `failed` or `cancelled`, fails as `response.failed` does. A call whose own
  status is `incomplete`, in a response that completed, is `Protocol`.

*Revised 2026-12-22, for 0.2.4: the calls of a Messages answer that ended with a refusal (D42) or
short of its schema (D67) are cut calls too. Revised 2027-01-01, for 0.2.7: of two stop reasons the
later one counted, and only the type of the event said how a response ended.*

### D48. The lean retry can be turned off

The retry of D11 suits a chat: the answer comes either way, and a server learned to be strict
costs nothing more. It does not suit a caller that records the settings it asked with, or counts
its attempts itself. The retry is a request it did not make, with settings it did not choose, and
the client keeps them for every later request. With vLLM and Qwen3.8, `high` was rejected, and the
retry got the template's default, `xhigh` (wire-protocol 2.5): the caller asked for less reasoning
and got more, and its later requests lost the effort and usage too, with nothing said.
Only the refused level is left out since 0.2.5 (D69), and the answer says so (D70), but the retry
is still a request the caller did not make.

`ClientBuilder::lean_retry(false)` turns it off. A 400 or 422 to a request with optional fields is
then reported as any other, `Unsupported` with the server's message, and nothing is learned: the
next request carries its fields again, and the caller decides what to ask instead. It is on by
default, so D11 holds for everyone else, and it applies to `stream`, `complete`, and `send` alike.
What an answer went without is on the answer (D70).

### D49. An image counts for no more than a set number of tokens in admission

Resolves O5. Admission (P14) measures a request by its body length in bytes, which never
underestimates text: a token is at least one byte. An image is different. Its base64 is a third
longer than the file, and a model charges it by its dimensions, not its bytes: a 3 MB photo
counted as 4 million tokens where a model charges a few hundred to a few thousand, and a request
with one large image was refused though it fit.

- An image counts as its base64 length, but no more than `image_tokens`: 16384 by default,
  settable on the encoder and on the client builder. The rest of the body, the data URL's prefix
  included, still counts by its bytes.
- 16384 is the most the common open vision encoders make of one image at their default
  resolution limits: a token for every 28 or 32 pixels square, up to 16384 of them. It keeps
  admission from underestimating for them. Hosted APIs charge far less, roughly 1,500 to 5,000
  at most; a caller that knows its model gives its own figure.
- The cap is per image, and never raises an image's count: a thumbnail counts as its bytes.
- No dimensions are read and nothing is decoded. An image from a file is measured by its size,
  as before (P2).

Not chosen: a fixed cost per image, which counts a thumbnail as much as a photo, and an estimator
the caller supplies, which is a new public contract for what a caller with a tokenizer can do
already, by leaving `context_tokens` unset and checking on its own.

### D50. Anthropic Messages is the second wire API

Resolves O6 for the Anthropic Messages API; the OpenAI Responses API is still open. Models
served through the Messages API were reachable only through a compatibility endpoint, which
loses what the API has of its own: signed thinking, effort, typed stop reasons and errors.

- `Client::anthropic()` builds a client for `https://api.anthropic.com`, and `.base_url(url)`
  points it elsewhere, such as a local server with a Messages endpoint (D13). The URL follows
  P4, with or without `/v1`.
- The codec is `svir::anthropic::messages::{Encoder, Decoder}`, behind the same `Request`,
  `Event`, and `Completion`. Its wire types stay private to it.
- It posts to `/v1/messages` with `stream: true` and `anthropic-version: 2026-10-21`, the
  current version, which svir writes and a caller cannot replace (D38).
- The API key goes as `Authorization: Bearer`, as for Chat Completions (D17) and as the current
  Anthropic SDKs send it. A gateway that reads `x-api-key` gets it with
  `.header("x-api-key", key)`, withheld like any header of the caller's (D38).
- There is no lean retry (D11): the encoder writes only what the request set, so a 400 is the
  server's answer to the request itself.
- Model listing is `GET /v1/models?limit=1000`, following `has_more` with `after_id`; a model's
  `display_name` is its name.

The layout of a request and the reading of the stream are P18 and P19; what the API does on the
wire is in [wire-protocol-anthropic.md](wire-protocol-anthropic.md).

### D51. A completion keeps its parts in the order they arrived

The Messages API answers in content blocks, and wants them back unchanged: within the latest
assistant message, the thinking blocks must be the ones the model produced, in their order, and
the newer models reject a conversation whose earlier blocks were edited. A completion held its
text joined, its reasoning, and its calls apart, and `Message::from(Completion)` rebuilt them as
reasoning, text, calls: a reordering that changes the history.

- `Completion::parts` holds the answer's text, reasoning, and tool calls as `Part`s in wire
  order, each text block its own part. `Message::from(Completion)` takes them as they are.
- `text`, `reasoning`, and `calls` stay, as views of the same answer: what a caller reads.
- Empty `parts` means reasoning, then text, then calls: the order Chat Completions always has.
  The Chat decoder leaves it empty, so its completions carry nothing twice, and one stored by
  0.1 goes back as it did.
- Calls the output limit cut off are not in it, as they are not in `calls` (D47).
- It is left out of the serde form when empty (D22).

### D52. Effort on the Messages API

The Messages API dropped thinking budgets on its current models for adaptive thinking, whose
depth `output_config.effort` sets: `low`, `medium`, `high`, `xhigh`, or `max`. Opus 4.7 and 4.8
do not think unless adaptive thinking is asked for, and the Claude 5 models return thinking
blocks with empty text unless a summary is asked for.

- A level from `Low` to `Max` sends `thinking: {type: "adaptive", display: "summarized"}` and
  `output_config: {effort: level}`. Reasoning then runs where it is off by default, and is shown
  live where the default hides it (P5). The display changes what is returned, not what is
  billed.
- `Off` sends `thinking: {type: "disabled"}`, as set; a model that cannot turn thinking off
  answers with a 400 (D46).
- `Minimal` has no level here: `Unsupported`, before anything is sent.
- No effort sends neither field, and the model's default applies.

### D53. The Messages API needs `max_tokens`

The API requires `max_tokens`, and `Request` leaves it optional because Chat Completions does. A
request without it is `Unsupported` before anything is sent, rather than given a value nobody
chose (P11): any constant is too high for some model and too low for some answer.

### D54. Signed and redacted reasoning

A thinking block carries a `signature`, and a `redacted_thinking` block carries encrypted `data`
and no readable text. Both go back to the API unchanged, and neither means anything to the
caller.

- `Reasoning::signature` is what the server needs back with the reasoning, unchanged. It is left
  out of the serde form when absent, so reasoning stored by 0.1 reads as it was.
- `ReasoningSource::Thinking` is a thinking block: its text, empty when the display omits it, and
  its signature. `ReasoningSource::RedactedThinking` is a redacted block: empty text, and its
  data in `signature`. A redacted block emits no live event, as there is nothing to show; it is
  kept in the completion.
- Each block is its own `Reasoning` in the completion, not joined per source as the Chat
  carriers are, since each goes back as the block it was.
- Reasoning from the Messages API always goes back to it, whatever `send_reasoning` says: the
  API asks for it, and drops without billing what the model cannot read. Reasoning from any
  other source never goes to the Messages API, which takes no unsigned thinking, and Messages
  reasoning never goes to Chat Completions, which has no key for it.

### D55. Unknown Messages events are skipped

The Messages API's versioning policy adds event types, and asks clients to skip those they do
not know. Failing on them in strict mode (D3) would break a strict client the day one is added.

- An event type svir does not know is skipped in both modes, as `ping` is.
- A content block type or a delta type it does not know may carry the answer: `Unsupported` in
  strict mode, skipped in lenient mode (P8).

### D56. A wire API is a feature only when it brings dependencies

Chat Completions and Messages are always in the crate. A wire API that needs nothing but what
svir has already, the body, SSE framing, and `serde_json`, costs a few seconds of compiling and
little else, and a binary that uses only a codec loses the other at link time. Behind a feature,
it would cost more than it saves:

- `Client` is one type so that the wire API can be chosen from configuration at run time (D13);
  a feature moves that choice back to the build.
- The types an adapter adds to are shared and serializable (D22): reasoning from one API is
  stored, read, and sent on by builds that may lack it. Only the codec and the constructor could
  be gated, a boundary that explains nothing.
- Every feature adds Clippy and test rows to CI, and a `cfg` to every `match` over the wire API.
- Putting an API that is always there behind a feature later breaks every build that turns the
  default features off.

A feature is for an adapter or a part that brings dependencies, such as request signing or a
cloud provider's sign-in, the way the TLS features choose a crypto provider (D34). It comes with
the adapter, from its first release.

### D57. The OpenAI Responses API is the third wire API

Resolves O6 for the OpenAI Responses API. Some hosted models and features are offered only
there: function calling on some models, and reasoning that carries from one turn to the next.
Local servers serve it too, beside Chat Completions.

- `Client::openai_responses(url)` builds a client for it, the URL written with or without `/v1`
  (P4), as for `Client::openai` (D13). The hosted API is `https://api.openai.com`; there is no
  default URL, as there is none for Chat Completions.
- The codec is `svir::openai::responses::{Encoder, Decoder}`, behind the same `Request`,
  `Event`, and `Completion`. Its wire types stay private to it.
- It posts to `/v1/responses` with `stream: true`. The key goes as `Authorization: Bearer`
  (D17).
- There is no lean retry (D11): the encoder writes only what the request set, so a 400 is the
  server's answer to the request itself.
- Model listing is `GET /v1/models`, as for Chat Completions.

The layout of a request and the reading of the stream are P20 and P21; what the API does on the
wire is in [wire-protocol-responses.md](wire-protocol-responses.md).

### D58. Responses are not stored, and only function tools are sent

svir keeps no conversation state, on the server or anywhere else (D1, D6): the caller holds the
history and sends it whole. The Responses API stores every response for 30 days unless told not
to, which keeps on the server what the caller never asked to keep.

- Every request carries `store: false`, and a caller cannot change it. Reasoning goes back as
  the encrypted items the API returns for this (D59).
- What needs server-side state is out of scope: `previous_response_id`, `conversation`,
  `background`, compaction (`context_management`), and stored prompts.
- Only function tools are sent, as `Tool`s are. The built-in tools (web search, file search,
  code interpreter, MCP, shell, and the rest) run on the server and return items of their own,
  which an application that wants them reads with a client of the API's own.

### D59. Encrypted reasoning

A reasoning item carries an ID, a summary when one was asked for, the reasoning's text on servers
that return it, and `encrypted_content`: the reasoning itself, which only the API can read.
Without `store`, it reaches the next turn only if the item goes back, and the API asks for every
item an answer had to go back with the tool results, a call's reasoning included.

- `ReasoningSource::Encrypted` is a reasoning item of the Responses API. Its `text` is the
  summary, its parts joined by a blank line, or, when there is no summary, the item's
  `reasoning_text` content, joined the same way; its `signature` is the encrypted content.
- `Reasoning::id` is the item's ID, which the API requires on a reasoning item it gets back. It
  is left out of the serde form when absent, so reasoning stored before reads as it was.
- Each item is its own `Reasoning`, in `Completion::parts` in the order the items came (D51).
- Reasoning from the Responses API always goes back to it, whatever `send_reasoning` says, as
  Messages reasoning does (D54). Reasoning from any other source never goes to the Responses
  API, and Responses reasoning never goes to Chat Completions or to the Messages API. Reasoning
  from another model the API drops itself.
- An item with encrypted content goes back with it and with its summary, as one part. One
  without, from a server that returns the reasoning in the clear, goes back with its text as
  `reasoning_text` content and an empty summary. The parts of a summary are not kept apart.

### D60. Reasoning summaries are not asked for, and `phase` is not kept

- A request sets `reasoning.effort` alone. A summary is asked for with `reasoning.summary`,
  which the latest models refuse to an organization that has not been verified: sending it
  whenever effort is set would fail requests that are otherwise fine (P11). Without a summary,
  the hosted API's reasoning shows nothing live, and is kept, encrypted, for the next turn.
- An assistant message carries `phase`, `commentary` or `final_answer`, which the API asks to be
  sent back with it and does not require. Keeping it needs a mark on text, a public contract
  (D22), so it is neither kept nor sent; see O21.

### D61. Unknown Responses events are skipped

The Responses API adds event types often, and most of those it has belong to the built-in tools,
which svir does not send (D58). Failing on them in strict mode (D3) would break a strict client
the day one is added, as D55 says of the Messages API.

- An event type svir does not know is skipped in both modes.
- An output item type or a content part type it does not know may carry the answer:
  `Unsupported` in strict mode, skipped in lenient mode (P8).

### D62. `Retry-After` as an HTTP date

Resolves O7. A `Retry-After` is a number of seconds or an HTTP date (RFC 9110 Section 10.2.3).
svir reads both, and caps either delay at 30 seconds.

- The delay of a date is counted from the response's `Date` when it has one that parses, and
  from the local clock otherwise. Both dates then come from the server's clock, so the wait does
  not depend on the client's and the server's clocks agreeing. An origin server with a clock
  sends `Date` on every 4xx response, a 429 among them, and may on a 5xx (RFC 9110 Section
  6.6.1).
- A date already past is no wait at all, a delay of zero, as `Retry-After: 0` is: the server
  allows a retry now. It is not `None`, which would leave the `Retry` layer to its own backoff.
- Only the IMF-fixdate is read, `Sun, 06 Nov 1994 08:49:37 GMT`, the one form a sender
  generates. RFC 9110 Section 5.6.7 asks a recipient to accept the two obsolete forms as well,
  RFC 850 and asctime; no model server is known to send them. A value svir cannot read is
  ignored, as before.
- svir parses the date itself: the form is fixed, and one header does not justify a date
  library.

### D63. An attachment error says which case, and which attachment

`Attachment` covers every way an attachment can fail to go out (P13), so its description says
only what is true of all of them: "an attachment could not be sent". The detail says which case
it was, and `error.part()` which attachment.

- `error.part()` is `(message, part)`: the index of the message in `request.messages` and of the
  part in that message's `parts`, both from 0. It is the part's place in the request, not in the
  body, where Chat Completions writes a message's files before its images (P12). svir sets it on
  every `Attachment` error it raises, whether building the body found it or the body stream.
  An application can then find the attachment and name it to the person itself. Which one
  failed matters even with one file per message: a chat backend sends the attachments of earlier
  turns again with every request.
- `Display` stays the kind's description and the detail; `Debug` shows the part as well.
  `Error::with_part` sets it, like the other builders.
- The error carries neither the file's path nor a text file's name. A path may be private; a
  name is text from the person, which `Display` would carry into a log; and an image has none.
- The body stream tells apart what it can. A file that is no longer the size it had when the
  body was built changed. A file of that size that does not encode to the escaped length the
  caller declared (D39) is reported as not being that length, and only that: the length may be
  wrong, or the file may have changed and kept its size, and svir cannot tell which. A file of
  that size that does not encode to the length svir measured changed. The first difference
  found is the one reported.

### D64. The server's word on retrying

The OpenAI and Anthropic APIs say more about retrying than the status does, and the official
clients act on it. svir reads it into the error, so that `is_retryable()` and the `Retry` layer
answer what the server said.

- `x-should-retry: true` or `false`, case ignored, is the server's verdict for this response,
  whatever the status. `error.is_retryable()` returns it in place of the kind's; the kind stays
  what the status says, since that is what the caller acts on otherwise. Any other value is
  ignored. `Error::with_retryable` sets it.
- It widens only `Retry::transient`. `Retry::connect` promises to resend only a request that
  never reached the server, and a response with the header did reach it.
- `retry-after-ms`, a number of milliseconds, a decimal one too, is read before `Retry-After`,
  so that a delay under a second is not rounded up to one or lost. It is capped at 30 seconds,
  as `Retry-After` is (D62). One that is not a non-negative number leaves the choice to
  `Retry-After`.
- HTTP 409 is `Transport`: on these APIs a conflict is a lock or a concurrent update on the
  server's side that passes, and the official clients retry it. It was `Unsupported`, which
  never passes. 408 was `Timeout`, retryable, already.
- The `Retry` layer shortens a backoff of its own by a random share of up to a quarter, so that
  many clients turned away at the same moment do not all come back at the same moment. A wait
  the server asked for is kept as it is. It is on by default; `Retry::jitter(false)` turns it
  off, for a test that pins the waits. The randomness comes from the standard library's hasher
  keys, which are seeded per process and differ for every hasher: enough to spread retries, and
  no reason to add a dependency.

### D65. The provider's request ID is kept

Every answer from the hosted APIs carries an ID that the provider's support asks for when
something went wrong: `request-id` from the Messages API, `x-request-id` from the OpenAI APIs,
and from vLLM when it is started to send one. svir keeps it where the caller has the answer or
the failure in hand.

- `Error::request_id()`, set on every error after a response arrived: a status that is not a
  success, and a failure inside a stream that began with `200`, a stream cut short or timed out
  included. A failure before any response has none.
- `Completion::request_id`, absent from the serde form when unset (D22), so that an answer
  stored with the history can still be traced, and completions stored before read as they were.
  The client sets it; a decoder alone has no headers to read it from.
- `EventStream::request_id()` and `RawStream::request_id()`, known once the headers have
  arrived, before the first event: for a caller that logs as the answer streams, and a proxy.
- The headers are read in a fixed order, `request-id` then `x-request-id`, not set by the
  caller. An ID that is not visible ASCII, or longer than 256 bytes, is not kept.
- The ID names a response and reveals nothing of the request, so unlike the server's message
  (D19) and header values (D38) it is shown: in `Debug`, and in `Display` after the detail, as
  `(request req_...)`, so that a logged error already holds what support asks for. That is
  also why it has to be printable and short. The `Trace` layer records it.
- With a `Retry` layer, the ID is that of the attempt whose answer or failure the caller gets.

### D66. A tool is strict only when asked, on every API

`Tool::strict(true)` asks the server to keep the arguments of a call to the schema, as
`Schema::strict` asks it for an answer (D41), and for the same reasons it is the caller's to set.
All three wire APIs have the flag. On the newest Claude models it is also what is left of a
forced call: they refuse `any` and a named tool (P18), and the API's advice is a strict tool, with
the call asked for in the prompt. svir knows no model names, so a required call there stays the
server's 400.

- Off is the default, and is absent from the serde form (D22). A `Toolbox` sets it on the `Tool`s
  it describes; `Tool::of::<T>(name, description)`, under `schemars`, is a tool with a derived
  schema to set it on.
- Chat Completions and the Messages API are not strict unless told, so the flag is sent only when
  on (P11). The Responses API makes a schema strict where it can when the flag is left out:
  optional properties become required, which the caller did not ask for and could not see. There
  svir sends `strict: false` for a tool that is not strict, so that the flag means one thing
  everywhere. It is an exception to P11, as D21 is.
- The schema is sent as given. One that strict mode does not take is the server's 400: rewritten
  by svir, it would no longer say what the caller's type says (D41).

Resolves #45.

### D67. An answer that never matched its schema is its own finish reason

The Messages API ends an answer with `schema_enforcement_failed` when the model could not keep to
the schema of a strict tool or of the response format. The response is a `200` and is billed; the
text may be JSON cut short, and a call may stop inside its block. The API's advice is to discard
the answer, run none of its calls, and send the request again, which can succeed.

svir failed it as an unknown stop reason, `Unsupported` (D35): an error that says the request
cannot work, and loses the usage of an answer that was paid for. It is an outcome the server
names, as a filter's stop and a refusal are, so it is a finish, `FinishReason::SchemaMismatch`, in
both modes. The text, the reasoning, and the usage are kept. Every call the answer began, a whole
one included, is in `cut_calls` (D47), and `parse` fails on the finish (D41). Sending the request
again is the caller's: the answer had started, and nothing is retried after that (D16).

### D68. Cached tokens are shares of the input

`Usage::input` is the whole prompt on every API, and stays so. `Usage::cache_read` and
`Usage::cache_write` say how much of it the server read from its prompt cache and wrote to it, for
a caller to see whether caching works and what the prompt cost. All three APIs report both: Chat
Completions and the Responses API within their input count, the Messages API beside it, where svir
adds them up (P19).

They are optional, absent from the serde form when unset (D22), and hold what the server said: a
reported zero is `Some(0)`, and a count a server does not send is `None`. The split by the
lifetime of a cache entry, which two of the APIs report, is not kept. Admission (P14) does not
change: cached tokens fill the context as others do.

Resolves the first half of #44; asking for caching on the Messages API is the other.

### D69. What was refused is learned, one field at a time, per model

A 400 does not say which field it is about. It may come from a server that knows neither
`reasoning_effort` nor `stream_options`, or from a model whose template does not take this level:
vLLM with Qwen3.8 refuses `high` and takes `medium` (wire-protocol 2.5). One flag for both turned
the effort and the usage off for every level and every model, after one request (#43).

- **Fields are given up one at a time**: the request goes again without the effort, and if that is
  refused with 400 or 422 too, without `stream_options` as well. The effort is first because
  every server seen takes `stream_options`. That is three requests at most, none of which
  generated anything before it was refused. The order needs no knowledge of the server;
  recognizing the field in the error's text would be a guess for each one, and breaks when the
  text changes.
- **Only what the answer proves is remembered**: the field given up last. When the third attempt
  succeeds, `stream_options` is refused and the effort may not be, so the next request carries it.
- **A refusal is of one level, or of `stream_options`, by one model.** The template belongs to the
  model, and behind a gateway so may the server. A server that does not know a field costs one
  refused request for each model and level.
- **It lasts as long as the client.** A model loaded later under the same name, or a server
  upgraded, is met by a new client. A refusal that lapsed would send a request known to fail, on
  a period with nothing to base it on, and a refusal is now small and visible (D70).
- At most 256 refusals are remembered: a server may answer to any model name, and the names may
  come from a caller's users. A request past that is answered all the same, and its refusal is
  found out each time.
- An attempt that fails in any other way is the last. Whatever happens after it, the error the
  caller gets is the first one.

A 400 with another cause, such as a message the template does not take, now costs three requests
where it cost two. The refusals sit in a list behind a lock, held for a lookup and never while a
request is sent. Few models refuse anything, so a list is enough. Nothing on the path is boxed or
dispatched dynamically (D27).

Resolves #43.

### D70. An answer says what its request went without

`Completion::left_out`, `EventStream::left_out()`, and `RawStream::left_out()` say which optional
fields the request set and the client did not send: in the attempt that was answered, or from the
start, once the refusal was known. They sit where the request ID does (D65), and for the same
reasons: known before the first event, seen by layers, and stored with the answer.

- `LeftOut` has a flag per field, `reasoning` and `usage`, named for what the caller set rather than
  for the wire. It is `#[non_exhaustive]`, and absent from the serde form when nothing was left out
  (D22).
- A field the request did not set is not left out.
- It says what was not sent. What the server applied instead, such as a template's default effort,
  is not on the wire, and svir does not claim to know it.
- The decoder leaves it empty: it has no request. The `Trace` layer records it.

Resolves O20 (#27).

### D71. A cache mark asks the Messages API to cache, and writes nothing elsewhere

The Messages API caches only what a request asks it to, up to a `cache_control` mark, and bills a
long prompt in full on every turn otherwise. There are three places to ask from, by what stays the
same between requests:

- `Request::cache(Cache)`: the whole request, for a conversation. It is the API's top-level
  `cache_control`, which moves with the last block, so nothing has to be moved by the caller.
- `Request::cache_system(Cache)`: the tools and the system prompt, for conversations that share
  them. The mark is on the prompt, which becomes a block; the tools come before it. With no
  prompt, or an empty one, it is on the last tool.
- `Message::cache(Cache)`: everything up to the end of a message, for a document asked about
  again. The mark is on the message's last block that can carry one, which thinking cannot.

`Cache` is `Short`, the API's default of 5 minutes, or `Long`, an hour, sent as `ttl: "1h"`.
Named for what they are to the caller, since another API's lifetimes differ. The marks are absent
from the serde form when not set (D22). `Cache` is not in the prelude: the name is a common one.

**On Chat Completions and the Responses API a mark writes nothing**, and is not an error, though a
field with no layout is `Unsupported` elsewhere. Those APIs cache on their own, so what the mark
asks for happens without it, and the answer is the same either way. OpenAI has a field for a
boundary of the caller's choice, `prompt_cache_breakpoint`, but only from GPT-5.6 on: earlier
models answer it with 400, and local servers do not know it. A request that caches on one API has
to work on the others; a field that chooses the boundary on OpenAI can be added when it is needed.

**The limits are the server's to enforce**: four marks in a request, the long lifetime before the
short one, a minimum length under which nothing is cached. The first two are a 400 that says so
and bills nothing; the last shows in the usage (D68). svir would have to follow each change of
them, and a compatible server may have others.

Resolves #44.

### D72. A system message inside the conversation

`Role::System` and `Message::system(text)` are an instruction that applies from its place in the
conversation on. A change to `Request::system` rewrites the start of every later request, which
loses what the server cached, and a user message is read as the user's words.
`Request::system` stays the system prompt.

- All three APIs get the role as `system`, where the caller put the message. `developer` is
  OpenAI's name for the same, which a local chat template may not know, as Qwen3.8's does not.
- It carries text alone: anything else is `Unsupported` before anything is sent.
- **Where it may stand is the server's to say.** The Messages API takes it after a user message or
  tool results, and before a model message or last; Qwen3.8's chat template takes it only first.
  A message the server refuses is its 400, as with an effort level (D46). It is never moved, nor
  turned into a user message: that would change who said it.
- An older svir cannot read a stored conversation that has the role. `Role` is
  `#[non_exhaustive]`, so the variant itself breaks no code.

Resolves #46.

### D73. A client can be told to read no files

An attachment is a path or bytes, and both have a serde form (D22), so that an application can
store a conversation. The same form reads JSON from anyone: an application that takes a `Message`
from a browser lets the browser name any file the process can read, and its content goes to the
model.

`ClientBuilder::attachment_paths(false)` makes a client refuse every attachment held as a path, as
`Attachment` and before any file is looked at, on all three wire APIs. Attachments in memory are
sent as before. It is on by default: paths are the usual way to attach a file, and stored
conversations have them.

- Leaving the path out of the serde form, or refusing it by default, would break those
  conversations.
- A root folder that paths have to stay in was considered. It has to answer for symbolic links, and
  for a file exchanged between the check and the read; an application that needs it can check the
  paths itself, and knows its folders.
- The encoders need no switch: `encode` takes no paths, and `encode_files` is asked for by name.
- A role is read from JSON as it is, too, `system` among them since D72. svir cannot tell who wrote
  a message, so the docs of `Message` say what to check.

### P1. Edition 2024; MSRV 1.85

For a library meant for others, the lower the better, as long as nothing newer is needed. 1.85 is
the lowest version edition 2024 allows. Clippy's `incompatible_msrv` checks standard library use
against it; a CI job on 1.85 itself should confirm it.

### P2. The decoder does no I/O; the encoder touches files only behind `client`

The decoder takes bytes and gives events, so it works with any transport and can decode a stream
that is being forwarded elsewhere.

`Encoder::encode` does no I/O either, and takes attachments held in memory; `Body::into_bytes`
gives the whole body. Attachments held as file paths need the `client` feature (D14):
`Encoder::encode_files` measures them first (an image by its size, a text file by one read that
also checks it is UTF-8, or by its size when its escaped length is declared, D39), and
`Body::into_stream` reads them again, a block at a time, as the body is sent.

### P3. Superseded by D16

### P4. Hardened transport defaults

No redirects, no retries of a request that reached the server, no environment proxy discovery.
Connecting takes at most 10 seconds: finding the address, the TCP connection, and the TLS handshake
together. Within that, the time for TCP is divided between the addresses of a host, so that a dead
one does not use it up. A request that got no connection by then never reached the server, and is
marked so (D16). One case is held to the limit for TCP alone: a request that hyper had put on a
pooled connection, and moves to a new one because the server closed the first just then. The server
may send nothing for at most 5 minutes, before the response headers and between pieces of the body;
both are settable, and the idle timeout can be turned off. It is generous because a local model can
take minutes over a long prompt; first-token and total limits are `Timeout` layers (D15).
`text/event-stream` required. Plain HTTP only on loopback (`localhost` or a loopback address) unless
the caller opts in with `.allow_http()`; a LAN model server is a legitimate reason. A caller can
supply its own HTTP backend (D25).

An error response's body is read for the server's message (D19), up to 64 KiB. It is waited for
only briefly, 300 ms, unless the kind of the error depends on it (400, 413, 422): an error is not
held up by a body that never comes.

The base URL is accepted with or without `/v1` and trailing slashes, since both habits are common.
A base URL with credentials, a query, a fragment, or a port that is not one is refused.

*Revised 2027-01-02, for 0.2.8: only the TCP connection was held to the 10 seconds, and a port past
65535 was taken for none.*

### P5. Reasoning is both live and kept

Every reasoning carrier is emitted as a live `Reasoning` event tagged with its source, and also
kept in the completion. Sending it back is decided per request (`.send_reasoning(..)`).

### P6. `ToolCallDelta` carries the call index

So a UI can attribute interleaved argument fragments to the right call.

### P7. Timing in the completion

The completion records when the first and last visible tokens arrived, so a caller can compute
tokens per second without its own clock. A `<think>` marker alone is not a visible token.

### P8. What lenient relaxes

Lenient skips unknown input (SSE fields, unparseable `data`, unknown delta keys, extra choices,
empty `choices` chunks) and tolerates inconsistent metadata (`id` or `model` changes, usage
reported twice or without its required fields). It never relaxes answer integrity: limits,
truncation, and tool-call consistency are enforced in both modes. A chat UI can still show the
partial text that arrived before such an error. Anomalies that change the answer itself fail in
both modes, except a filtered answer, which is its own finish reason (D35).

What lenient skips or replaces because it cannot be read does not say what it was: data that is not
a JSON object, invalid UTF-8, an event of the Messages or Responses API with no type, and a delta of
an unknown type inside a `tool_use` block. It may have been a piece of a call, whose arguments can
be valid JSON without it. An answer that has such a gap and calls to run fails, wherever in the
answer the gap was, with the error strict mode fails with at once: `Unsupported` for the delta,
`Protocol` for the rest. An answer of text alone completes, and so does one whose calls are cut
calls, which never run (D47). Unknown input that can be read, such as a key a server adds to its
deltas, leaves no gap.

Of several choices, the one seen first is read, by its index, and the others are skipped: a piece of
another would be mixed into this one's text and calls.

*Revised 2027-01-02, for 0.2.8: a call with a gap in it was handed out to run, and the first choice
of each chunk was read, whatever its index.*

### P9. The outcome does not depend on chunking

Events are delivered in wire order, and an error after every event decoded before it, even within
one chunk. `Completed` at `[DONE]` is final: bytes after it are not read. Without this, the same
bytes can complete when read one at a time and fail when read at once, or lose the text before an
error.

### P10. A tool-call ID may repeat, but not change

Repeating a call's `id` on later pieces of the same call is consistent and loses nothing, so it is
accepted rather than risking a rejected answer from a server that does it. An `id` that differs from
the one already seen for that index is `Protocol`. So is a finished call of the Responses API that
says otherwise than its stream did (P21).

### P11. The body carries what the request sets, and nothing implied

`model`, `messages`, and `stream: true` always; everything else (`max_tokens`, `temperature`,
`reasoning_effort`, `stream_options`, `tool_choice`, `response_format`, `n`) only when the
request sets it. Server defaults already cover what is left out, and every extra field is one
more thing a strict server can reject. A tool choice or a response format set to the default is
not sent either (D40). The exceptions are D21, and `strict: false` on the Responses API (D66).

### P12. Message layout

- Content is a plain string unless the message has an image.
- Text and text files are joined into one text in the order given, separated by a blank line;
  each file is wrapped in `<file name="...">` tags with `"` in the name written as `&quot;`.
- With images, content is an array: that one text part (if there is any text), then the images
  as data URLs, in the order given.
- A system message is laid out as a user message of text (D72).
- A tool result's content is the caller's string. svir does not wrap or serialize outcomes; a
  failed result (D37) has `error: ` before it.
- Reasoning goes back only when the request asks for it, under the key it arrived with;
  reasoning split out of `<think>` tags never goes back (D23).

### P13. Attachment failures are their own error kind

An attachment that cannot be read, is not a regular file, no longer has its recorded size, does not encode to its
recorded or declared length, or is a text file that is not UTF-8, fails the body stream with
`Attachment`, which is not retryable. It is a local failure, not something the server did. The
detail says which of these it was, and `error.part()` which attachment (D63).

What is not a regular file, such as a directory, a pipe, or a device, is refused before it is
opened: it has no size to hold it to, may never end, and can block the thread that opens it.

### P14. Admission

With a context size configured, a request is admitted when its estimate plus `max_tokens` fits
in it and `max_tokens` is not 0; otherwise it fails with `ContextOverflow` before a byte is sent.
A request without `max_tokens` reserves nothing for the answer. The estimate is the body length
in bytes, which never underestimates text, with each image counted as no more than
`image_tokens` (D49).

### P15. Accepted as D20

### P16. Accepted as D21

### P17. Accepted as D22

### P18. Messages layout

- `model`, `max_tokens` (D53), `stream: true`, and `system` as a top-level string.
- Every part is a block of its own, in the order given: text as a `text` block, a text file as
  a `text` block wrapped as in P12, an image as an `image` block with a base64 source.
- A model message's parts go back in order: text as `text`, Messages reasoning as `thinking` or
  `redacted_thinking` (D54), a tool call as `tool_use` with the arguments as its `input`. The
  arguments must be a JSON object, or empty, which is `{}`; anything else is `Unsupported`.
- A tool message becomes a user message of `tool_result` blocks, the caller's string as
  `content`, and `is_error: true` for a failed result (D37), which the API has a field for.
- A system message is a message of role `system` with its texts as blocks (D72).
- Messages of one wire role in a row are joined into one, as a tool message and the user message
  after it are.
- A cache mark is `cache_control: {type: "ephemeral"}`, with `ttl: "1h"` for the long lifetime, at
  the top level or on a block; with one, `system` is a list of one `text` block (D71).
- Tools are `{name, description, input_schema}`, with `strict` only when on (D66). A tool choice
  is `{type: "none"}`, `{type: "any"}` for a required call, or `{type: "tool", name}`; `auto` is
  not sent (D40).
- A schema response format is `output_config.format: {type: "json_schema", schema}`; the API
  always holds to it, so the schema's name and `strict` have no field. A JSON format without a
  schema has no layout here: `Unsupported`.
- `temperature` is sent as set. The API version svir speaks rejects it on hosted models;
  compatible servers take it.
- Usage is always streamed: `include_usage` writes nothing. Admission is as for Chat (P14, D49).

### P19. Reading a Messages stream

- `message_start` opens the answer, `content_block_start`, `content_block_delta`, and
  `content_block_stop` carry its blocks, `message_delta` its stop reason and usage, and
  `message_stop` completes it. `ping` is skipped (D55); `error` fails the stream as D29 and D30
  say.
- Blocks: `text` (`text_delta`, split for `<think>` as Chat content is, D23), `thinking`
  (`thinking_delta`, `signature_delta`), `redacted_thinking` (whole, D54), and `tool_use`
  (`input_json_delta`; its arguments are the pieces joined, or its starting `input` when none
  came).
- Stop reasons: `end_turn` and `stop_sequence` are `Stop`, `max_tokens` and
  `model_context_window_exceeded` are `Length`, `tool_use` is `ToolCalls`, `refusal` is
  `Refusal`, the text before it kept (D42), and `schema_enforcement_failed` is `SchemaMismatch`
  (D67). Any other, `pause_turn` included, is `Unsupported`: svir sends no server tools.
- A block may still be open at the end of an answer that stopped early: `Length`, `Refusal`, or
  `SchemaMismatch`. With any other finish it is `Protocol`.
- Calls with a `Stop` finish are an answer of calls, `ToolCalls` (D45). A call's index in
  `ToolCallDelta` is its place among the calls, not among the blocks.
- Usage: input is `input_tokens` plus the cache's `cache_creation_input_tokens` and
  `cache_read_input_tokens`, the API's own total of the prompt, and the two on their own are
  `cache_write` and `cache_read` (D68); output is the last
  `output_tokens`, which `message_delta` reports as a running total; reasoning is
  `output_tokens_details.thinking_tokens` when reported. No total is reported.
- Fields added to the objects of known events are read past in both modes, under the versioning
  policy of D55. What makes the answer ambiguous is `Protocol` in both modes (P8): a delta for a
  block that is not open, a delta of the wrong type for its block, a block index out of order. A
  second `message_start`, or blocks before the first, are `Protocol` in strict mode and read past
  in lenient mode, as metadata is.
- A block may start before the ones before it stop, in both modes: older builds of llama.cpp stop
  every block at the end of the answer. Every event names its block by index, so nothing is
  ambiguous, and the blocks of an answer keep the order of their indexes, whatever order they stop
  in. What a later block does not allow is more text or thinking for an earlier one, which is
  `Protocol` in both modes: `Event::Text` and `Event::Reasoning` do not say which block they are
  from, so the pieces of two would run together on a screen. The pieces of a call do say, and a
  signature shows nothing: both may still come.
- A second stop reason other than the first is `Protocol`, and a block or a delta after the stop
  reason `Unsupported`, in both modes (D47). The same stop reason again is not: `message_delta`
  may come more than once, with new counts.
- `message_stop` before a stop reason, and the end of the input before `message_stop`, are
  `TruncatedStream`.

*Revised 2027-01-02, for 0.2.8: a block that started before the one before it stopped was
`Protocol`, so any answer of more than one block from those builds failed.*

### P20. Responses layout

- `model`, `stream: true`, `store: false` (D58), and the system prompt as `instructions`.
  `max_tokens` is `max_output_tokens`; `temperature` is sent as set.
- `input` is a list of items. A user message is a `message` item of role `user` whose content
  holds every part in the order given: text as `input_text`, a text file as `input_text` wrapped
  as in P12, an image as `input_image` with a data URL. Empty text is left out, and a message
  that leaves nothing writes no item. A system message is the same item with role `system` (D72).
- A model message's parts go back in order, each an item of its own: text as a `message` item of
  role `assistant` with the text as its content, Responses reasoning as a `reasoning` item
  (D59), a tool call as a `function_call` item with its ID as `call_id` and its arguments as
  they came.
- A tool result is a `function_call_output` item with the caller's string as `output`, and
  `error: ` before it for a failed result (D37), as the API has no field for it.
- Tools are `{type: "function", name, description, parameters, strict}`, with `strict` always
  sent (D66). A tool choice is `"none"`, `"required"`, or `{type: "function", name}`; `auto` is
  not sent (D40).
- Effort is `reasoning.effort`, `Off` as `none` and every other level by its name (D46).
- A schema response format is `text.format: {type: "json_schema", name, schema}`, with
  `strict` only when set (D41); a JSON format is `{type: "json_object"}`.
- Usage is always streamed: `include_usage` writes nothing. Admission is as for Chat (P14, D49).

### P21. Reading a Responses stream

- `response.created` opens the answer. `response.output_item.added` and
  `response.output_item.done` bracket each output item; `response.completed`,
  `response.incomplete`, or `response.failed` ends it. `error` fails the stream as D29 and D30
  say, and so does `response.failed`, with its `response.error`.
- Items: `message` (`response.output_text.delta`, split for `<think>` as Chat content is, D23;
  `response.refusal.delta`), `reasoning` (`response.reasoning_summary_text.delta` and
  `response.reasoning_text.delta`, shown live; its ID and encrypted content from the item, read
  again when it is done, and its summary or text from the finished item when none streamed),
  and `function_call` (`call_id` and `name` from the item,
  `response.function_call_arguments.delta`; its arguments are the pieces joined, or the
  finished item's when none came).
- A finished call that contradicts what streamed is `Protocol` in both modes: another `call_id`,
  another name, or other arguments, where the finished item has them. Arguments are compared as
  JSON, since a server may write them anew with other spacing, and the call keeps what streamed;
  those longer than one event may be are compared as text, since JSON takes many times its size in
  memory.
- A message that streamed nothing is read from the finished item, part by part, as if it had
  streamed. Text that did stream is not compared with the finished item.
- Each content part of a message is its own text part. Live reasoning puts the blank line that
  joins two summary parts before the second, so the pieces add up to the text kept.
- `response.completed` is `Stop`, an answer of calls `ToolCalls` (D45), and a refusal `Refusal`,
  with the refusal as the text (D42). `response.incomplete` is `Length` for `max_output_tokens`,
  and for llama.cpp's `context_limit`, which its Chat Completions call `length`; it is
  `ContentFilter` for `content_filter`, and any other reason is `Unsupported`. Text and a refusal
  in one answer are `Protocol` in both modes, as for Chat.
- A `response.completed` whose response says otherwise, by its `status`, its `error`, or its
  `incomplete_details`, is read as what the response says (D47). A status that is neither, such as
  `in_progress`, and one left out, say nothing.
- Usage is the terminal event's `response.usage`: `input_tokens`, which counts the cached
  tokens, `output_tokens`, `total_tokens`, `output_tokens_details.reasoning_tokens`, and
  `cached_tokens` and `cache_write_tokens` of `input_tokens_details` (D68).
- A call's index in `ToolCallDelta` is its place among the calls, not among the items.
- Fields added to the objects of known events are read past in both modes (D61). What makes the
  answer ambiguous is `Protocol` in both modes (P8): a delta for an item that is not open, a
  delta of the wrong type for its item, an output index out of order, a summary or text part
  index other than one begun already or the next. A second `response.created`, or items before the
  first, are `Protocol` in strict mode and read past in lenient mode, as metadata is. An item
  still open at the end is `Protocol`, unless the answer stopped short (`Length` or
  `ContentFilter`).
- An item may be added before the ones before it are done, in both modes, as on the Messages API
  and for the same reason (P19): llama.cpp ends every item at the end of the answer. Text or
  reasoning for an item after the next one was added is `Protocol` in both modes, and so is a
  message that did not stream and is done that late with text in it.
- The end of the input before the answer ends is `TruncatedStream`.

*Revised 2027-01-02, for 0.2.8: a finished call was not compared with its stream, and the text or
the refusal of a message that did not stream was lost. An item added before the one before it was
done was `Protocol`, and `context_limit` was `Unsupported`.*

### P22. The `testing` feature

`svir::testing`, behind `testing` (D14), is for a caller's own tests: the model server played from
a script, over a socket or without one. It brings no dependency of its own, only tokio's `net`.

- A `Reply` is what the server does with one request: a status, headers, and a body in pieces,
  with waits between them; then the end of the response, or a stall that keeps it open until the
  client closes it. `Reply::hang` never sends the headers, and `Reply::refuse` stands for a
  request that never reached the server.
- One script, two players. `MockServer` is an HTTP server on loopback: it answers the requests it
  receives with the replies in order, each on its own connection, with `connection: close` and no
  `Content-Length`, and a request beyond the script with a 500. `Scripted` is a `Backend` (D25)
  that plays the same replies with no socket, its body a named stream (D27). Both record the
  requests they receive, the body read whole, and the responses the client closed before they
  were over, so a test can check what was sent and that a cancelled answer was let go. The
  server cannot refuse one connection of many: it closes the connection without reading it.
- An `Answer` is a common answer in neutral terms: text, reasoning, tool calls, waits, usage, and
  how it ends (finished, cut off by the output limit, failed with an error inside the stream, or
  truncated). `Reply::openai`, `Reply::openai_responses`, and `Reply::anthropic` write it as the
  client of the same name reads it: the decoders are the judge, and each writing is tested
  against them.
- The conformance runner plays its transport cases on `MockServer`, and the layer and tool-loop
  tests on `Scripted`, so the published API is the one the suite runs on.
- Replies, answers, and recorded requests are fixtures, not protocol data: they are
  `#[non_exhaustive]` but have no serde form (D22), like `HttpRequest`.

### P23. A model listing has limits of its own

A listing passes through no layer, so no `Timeout` covers it, and on the Messages API the server
says when it ends. Comparing each cursor with the one before it stopped a page that does not move
on, and not two that point at each other: such a listing was followed for good.

- All the pages together take at most 5 minutes, 100 requests, and 8 MiB, or `wire_bytes` when that
  is less. More is `ResponseLimit`, and the time `Timeout`.
- It is read into types with the fields svir keeps. A JSON value takes up to a hundred times the
  memory of its text, and `wire_bytes` is set for a stream of which little is kept (D32).
- The limits are not settable. They are far from what a listing needs: 100 pages hold up to 100,000
  models, and 8 MiB is 8 KiB for each of a thousand.

For the same reason the Messages encoder checks that the arguments of a call are an object without
reading them into a value: they are the server's, and go back with every later request.

### P24. An answer has a limited number of parts

On the Messages and Responses APIs an answer keeps its parts in wire order (D51). The wire limit
does not hold them down: `a<think>b</think>` is 17 bytes, and the two parts it begins take about
two hundred, so 64 MiB of it kept some 700 MiB. An answer with more than 16,384 parts is
`ResponseLimit` in both modes.

It is counted once an event is read, so one event may go past it by what it holds. It is not a
field of `Limits`: a part is a whole block or item, or takes a tag to begin, so an answer that
reaches the limit is tens of thousands of tokens of little but tags.

Blocks and items that are open at once are held to the same number, since one with no part yet takes
memory too.

## Open

- **O6. Other wire APIs.** The client shape is settled (D13), the Anthropic Messages API is the
  second (D50-D55), and the OpenAI Responses API the third (D57-D61). Open: others, and how each
  maps the neutral types.
- **O9. An optional loop helper.** See D6.
- **O10. Model listing.** Is the non-chat model filter part of svir or of the application?
- **O17. The HTTP seam on `http` types.** `HttpRequest` and `HttpResponse` carry headers as
  `(String, String)` pairs, so a backend converts them both ways. `HeaderMap` would pass straight
  through hyper or another client built on `http` 1.x, and keep the sensitive mark, but changes a
  public type and ties svir's public API to `http`'s major version. A change for 0.2 at the
  earliest.
- **O18. Binary attachments beyond images.** Audio, PDF, video, and whatever comes next. The
  working idea: one part for a binary attachment with its media type, of which `Image` is a
  case, rather than a type per kind, since the caller gives the same for each (bytes or a path,
  and a media type) and only the wire layout differs, which the encoder derives from the media
  type. `TextFile` stays its own part: sending a file as text inside the message is the caller's
  choice, not a kind of file, and a media type says too little about text. A media type an API
  has no layout for is `Unsupported` before anything is sent; converting formats (a PDF to text,
  a video to frames) is the application's. Open: the name (`Part::File` is the text file), the
  layout per wire API (Chat Completions `input_audio` and `file` parts; Anthropic's `document`
  and the Responses API's `input_file`, with O6), what servers accept, seen live, and admission
  for large media (D49 covers images only).
- **O19. A structured answer in one call.** `client.complete(&request).await?.parse()?` takes two
  steps and two error types, and nothing ties the type given to `parse` to the schema in the
  request. A helper that sets the format from a type and reads the answer back into it would
  keep the two from disagreeing; that is its worth, not saving `.parse()`. Not added with D40
  and D41, for what it has to settle first: an error kind for an answer that is not a whole `T`
  (cut off, filtered, refused, or JSON the type does not fit), which is a public contract (D12,
  D22) and fits none of the kinds there are; how a refusal's text reaches the caller once it is
  an error rather than a finish (D42), since `server_message()` holds the server's words;
  returning the `Completion` with the value, so usage and the next turn are not lost (D13); a
  request that already sets another format; and where it lives, since deriving the schema needs
  `schemars` (D14).
- **O21. An assistant message's `phase`.** The Responses API marks each assistant message as
  `commentary` or `final_answer`, and asks for the mark back when the history is replayed by
  hand; it does not require it (D60). Keeping it needs a mark on text in `Completion::parts`
  and in `Part`, a public contract (D22), and a meaning for the other wire APIs, which have no
  such field. Wanted when a model is seen to answer worse without it.

Resolved: O1 (API names and DX) by D13-D18, O2 (`<think>` splitting) by D23, O4 (server error
messages) by D19, O3 (compatibility retry versus context overflow) by D26, O8 (tool arguments)
by D18, O11 (assistant content with tool calls) by D24, O13 (errors inside the stream) by D29,
O15 (an overflow without a code) by D30, O16 (whitespace before the answer) by D31, O12
(answer-changing anomalies in lenient mode) by D35, O14 (failed tool results) by D37, O5 (admission
for images) by D49, O7 (`Retry-After` as an HTTP date) by D62, O20 (what a lean retry left out) by
D70.
