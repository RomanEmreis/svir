# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## 0.2.8

### Changed

* **`connect_timeout` covers all of connecting**: finding the address and the TLS
  handshake, and not the TCP connection alone (P4). A server that accepted the
  connection and never finished the handshake held a call for the idle timeout,
  5 minutes by default. It now fails as any connection that timed out, marked as
  unsent, so `Retry::connect` tries again.

### Fixed

* **Lenient mode no longer hands out a call that may have lost a piece** (P8). An
  event that is not JSON, or has no type, invalid UTF-8, and an unknown delta
  inside a call were skipped or replaced, and the arguments could be valid JSON
  without them: `/tmp` for `/tmp/build`. An answer with calls and such a gap now
  fails, with the error strict mode has for it. An answer of text alone completes
  as before.
* **Lenient mode keeps to one choice** of a Chat Completions answer that has
  several, the one it saw first. Pieces of the others were added to its text and
  its calls (P8).
* **A finished call of the Responses API that contradicts its stream fails** with
  `Protocol`, in both modes: another ID, another name, or other arguments. The
  call that streamed was handed out without a word (P21).
* **Text or a refusal that the Responses API sends only in the finished message**
  is the answer. It was lost, and the answer completed with no text (P21).
* **An answer whose blocks overlap is read**, on the Responses and Messages APIs
  and in both modes. llama.cpp starts the next block before it ends the one
  before, and every such answer, reasoning and a text or several calls, failed
  with `Protocol` (P19, P21).
* **`context_limit` of the Responses API**, which llama.cpp reports when the
  context is full, finishes the answer with `Length`. It was `Unsupported`, and
  the answer was lost (P21).
* **An `error` event of the Responses API that wraps its error** in `error` keeps
  the server's message, and an overflow in it is `ContextOverflow` (D29, D30).
* **A base URL with a port past 65535 is refused** with `Config`. The request went
  to port 80 or 443 instead.
* **`Duration::MAX` is no limit** for `idle_timeout` and the `Timeout` layers, which
  panicked.
* **A key file is held to 4 KiB by what is read of it**, a pipe or a device
  included, whose size says nothing.
* **`Body::into_bytes` refuses an attachment held as a path** before it takes memory
  for the body. A very large file ended the process.

### Security

* **The TLS features require `webpki-roots` 1.0.10 and `rustls-webpki` 0.103.16**,
  which no longer trust withdrawn intermediates (RUSTSEC-2026-0381,
  RUSTSEC-2026-0382). An application with an older lock file could update svir
  and keep the releases before them.

## 0.2.7

### Added

* **`ClientBuilder::attachment_paths(false)`**, for a client whose messages come
  from elsewhere, such as JSON a browser sent: a request with an attachment held
  as a file path fails with `Attachment` before any file is opened. Paths are
  read by default, as before (D73).

### Changed

* **The `Trace` layer records the model as a string**, which a subscriber quotes
  and escapes, in place of plain text.
* **An error says less of what broke a connection**: not the HTTP/2 error code,
  nor the names in a certificate that was refused (D19).

### Fixed

* **A call is not handed out to run when the server contradicts itself about how
  the answer ended** (D47). On the Messages API, a stop reason that differs from
  the one before it is `Protocol`, and a block after the stop reason is
  `Unsupported`; the later stop reason counted, and made cut calls executable. On
  the Responses API, `response.completed` for a response whose own status, error,
  or `incomplete_details` says otherwise is read as that, and a call the server
  calls incomplete in a response that completed is `Protocol`.
* **An attachment that is not a regular file**, such as a directory, a pipe, or a
  device, fails with `Attachment` before it is opened. A device that never ends
  was read for good (P13).

### Security

* **A model listing always ends.** `Client::list_models` followed the pages of a
  server whose cursors go round for good, and could take a hundred times the
  memory of what it received. All of its pages together are now held to 5
  minutes, 100 requests, and 8 MiB, or `Limits::wire_bytes` when that is less
  (P23).
* **An answer no longer takes time by the square of its length.** `<think>` tags
  after many reasoning blocks, or many of them in one event, kept a thread busy
  for minutes within the default limits. An answer on the Messages or Responses
  API has at most 16,384 parts, which bounds its memory too (P24).
* **The arguments of a call are checked without a copy** when they go back over
  the Messages API; large ones took up to a hundred times their size in memory.
* **Credentials are withheld in more places**: in `Error::server_message`, when
  the server repeats the API key or the value of a header the caller added; in
  the `Debug` of a `ClientBuilder` whose URL has them, of `HttpResponse`, and of
  `testing::Received`; and in the error for a key given to `api_key_env` in place
  of a variable's name (D19).
* **The text a server closes an HTTP/2 connection with** stays out of `Display`
  and `Debug` of the error, as the rest of its words do (D19).
* **The docs of `Message` and `Request` say what JSON from elsewhere can do**: name
  a file of the application's, and, since 0.2.6, claim the `system` role.

## 0.2.6

### Added

* **Prompt caching on the Messages API**, which caches only what it is asked to:
  `Request::cache` for the whole request, `Request::cache_system` for the tools
  and the system prompt, and `Message::cache` for everything up to the end of a
  message, each for 5 minutes (`Cache::Short`) or an hour (`Cache::Long`). The
  OpenAI APIs and local servers cache on their own: a mark writes nothing there
  (D71).
* **A system message inside the conversation**: `Role::System` and
  `Message::system`, on all three wire APIs. It carries text alone, and a server
  that does not take it where it stands rejects the request (D72). An older svir
  cannot read a stored conversation that has one.

## 0.2.5

### Added

* **What an answer went without**: `Completion::left_out`,
  `EventStream::left_out()`, and `RawStream::left_out()` say which optional
  fields the request set and the client did not send, the effort or the asking
  for usage, because the model refused them. Absent from the serde form when
  everything was sent; the `Trace` layer records it (D70).

### Changed

* **One refused effort no longer turns the optional fields off for every model
  and level.** A 400 or 422 to a Chat Completions request is retried without the
  effort first, and without `stream_options` only if that is refused too. What
  was refused is remembered for that model, the effort by its level. A request
  rejected for another reason is sent up to three times, where it was two
  (D69). `lean_retry(false)` turns this off, as before.

## 0.2.4

### Added

* **Strict tools**: `Tool::strict(true)` asks the server to keep the arguments
  of a call to the tool's schema, on all three wire APIs. The newest Claude
  models refuse a required tool call; a strict tool and a prompt that asks for
  the call take its place (D66).
* **`Tool::of::<T>(name, description)`**, behind `schemars`: a tool with the
  schema derived from a type, as `Tools::add` derives it, to make strict or to
  use without a registry (D66).
* **Cached tokens in `Usage`**: `cache_read` and `cache_write`, the tokens of
  `input` the server read from its prompt cache and wrote to it, from all
  three wire APIs. Absent from the serde form when the server reports none
  (D68).
* **`FinishReason::SchemaMismatch`**: a Messages answer that never matched the
  schema of a strict tool or of the response format, which the newest Claude
  models end with `schema_enforcement_failed`. The text and the usage are
  kept, the calls are in `cut_calls`, and `parse` fails (D67).

### Changed

* **The Responses API is told that a tool is not strict**, with
  `strict: false`. Left out, the API made the schema strict where it could,
  its optional properties required. `Tool::strict(true)` asks for that (D66).
* **An answer that ends with `schema_enforcement_failed`** completes with
  `FinishReason::SchemaMismatch`; it failed with `Unsupported` (D67).
* **A Messages refusal after a tool call, or inside one**, completes with
  `FinishReason::Refusal`, its calls in `cut_calls`; it failed with `Protocol`
  (D42).
* **rustls 0.23.48** at the least, with a TLS feature: `tls-aws-lc` prefers a
  post-quantum key exchange from there on. rustls deprecates its ring provider
  for having none; `tls-ring` stays (D34).

## 0.2.3

### Added

* **The server's word on retrying**: `x-should-retry: true` or `false`
  decides `error.is_retryable()`, and so what `Retry::transient` retries,
  whatever the status; the kind stays what the status says (D64).
  `Error::with_retryable` sets it. `Retry::connect` still resends only what
  never reached the server.
* **`retry-after-ms`**: `error.retry_after()` reads a delay in milliseconds,
  a decimal one too, before `Retry-After`, capped at 30 seconds (D64).
* **Jitter in `Retry`**: a backoff of the layer's own is shortened by a
  random share of up to a quarter, so that clients turned away together do
  not come back together. A wait the server asked for is kept as it is.
  `Retry::jitter(false)` turns it off (D64). `Retry` is `Copy`, as `Timeout`
  is.
* **The provider's request ID**: `Error::request_id()`, on every error after
  a response arrived, inside the stream too; `Completion::request_id`, absent
  from the serde form when unset; and `EventStream::request_id()` and
  `RawStream::request_id()`, before the first event. It is read from
  `request-id` or `x-request-id`, and the `Trace` layer records it (D65).

### Changed

* **HTTP 409 is `Transport`**, retryable: a conflict on the server's side
  that passes, as the official clients treat it. It was `Unsupported` (D64).
* **An error's `Display` ends with its request ID**, when it has one:
  `could not reach the model server: HTTP 500 (request req_123)` (D65).
* **`Retry`'s backoff is jittered by default** (D64): the waits are no longer
  exactly 500 ms, 1 s, 2 s, and so on, unless `.jitter(false)`.

## 0.2.2

### Added

* **The OpenAI Responses API**: `Client::openai_responses(url)`, for
  `https://api.openai.com` or a local server that serves it, and its codec,
  `svir::openai::responses::{Encoder, Decoder}`, behind the same `Request`,
  `Event`, and `Completion` (D57). Every request carries `store: false`, so
  nothing is kept on the server, and only function tools are sent (D58). An
  effort level is `reasoning.effort`, `Effort::Off` as `none`; no reasoning
  summary is asked for (D60). Unknown event types are skipped in both modes
  (D61).
* **`ReasoningSource::Encrypted` and `Reasoning::id`**: a reasoning item of
  the Responses API, with its encrypted content in `signature` and its ID,
  which go back to the Responses API with the answer, whatever
  `send_reasoning` says, and never to another API (D59). `id` is absent from
  the serde form when unset, so stored reasoning reads as before.
* **`svir::testing`**, behind the new `testing` feature, for an application's
  own tests (P22). A `Reply` scripts what the model server does with one
  request: a status, headers, a body in pieces with waits between them, a
  stall, no answer at all, or a refusal. `MockServer` plays the script as an
  HTTP server on loopback, `Scripted` as a `Backend` with no socket; both
  record the requests they receive and the responses the client let go. An
  `Answer` describes text, reasoning, tool calls, usage, and how the answer
  ends, and `Reply::openai`, `Reply::openai_responses`, and
  `Reply::anthropic` stream it as each wire API does. The feature adds no
  dependency beyond tokio's `net`.
* **`Retry-After` as an HTTP date**: `error.retry_after()` reads
  `Retry-After: Wed, 21 Oct 2037 07:28:00 GMT` as well as a number of
  seconds, counted from the response's `Date`, or from the local clock when
  there is none, and capped at 30 seconds like the seconds (D62). A date
  already past is a delay of zero. Such a value used to be ignored, and the
  `Retry` layer fell back to its own backoff.
* **`error.part()`**: which attachment an `ErrorKind::Attachment` is about,
  as `(message, part)`, the index of its message in `request.messages` and
  of the part in that message's `parts`. svir sets it on every attachment
  error, so an application that sends several files, or sends the files of
  earlier turns again, can tell which one failed and name it to the person
  itself. `Debug` shows it, `Display` does not, and `Error::with_part` sets
  it (D63).

### Changed

* **`Attachment` errors say what went wrong once.** `Display` is
  `an attachment could not be sent`, then the case: for example
  `the file could not be read`, `a text file is not UTF-8`, or
  `an image has no media type`. While the body streams, a file that changed
  size, a file whose declared escaped length is not its own, and a file that
  changed but kept its size are told apart; the three shared one detail.
  Text that matched the old messages needs the new ones, or `kind()` and
  `part()` instead. A caller that put its own "could not send" before
  `Display` can show `detail()` (D63).
* **An `https` URL with an HTTP backend of the caller's own needs no TLS
  feature.** `tls-ring` and `tls-aws-lc` are for the built-in transport; a
  backend given with `.http(backend)` brings its TLS, so `build` no longer
  refuses its `https` URL with `ErrorKind::Config`. A build that turned a
  TLS feature on only for that can turn it off, and `testing::Scripted`
  takes a production URL as it is. The rest of the URL is checked as
  before: plain HTTP to a host that is not loopback still needs
  `allow_http()` (D25, D34, #40).

### Security

* **`serde_json` 1.0.157 at the least**, the first release with the fixes
  for RUSTSEC-2026-0649 and RUSTSEC-2026-0650. svir reads the server's
  events and error bodies as `serde_json::Value`, which the second is
  about; it does not use `RawValue`, which the first is about.

## 0.2.1

### Fixed

* **A tool whose arguments are an empty struct reaches LM Studio.**
  `Tools::add` derived `{"type": "object"}` for it, with no `properties`,
  which LM Studio rejects with 400, so the request failed with
  `ErrorKind::Unsupported`. A schema derived from a type now has `properties`
  whenever its root is an object, empty if need be, as `Tool::new` does; the
  same holds for `Schema::of`. A schema set with `Tool::schema` is sent as
  given.

## 0.2.0

### Added

* **The Anthropic Messages API**: `Client::anthropic()`, for
  `https://api.anthropic.com` or, with the new `ClientBuilder::base_url`, a
  server with a Messages endpoint, and its codec,
  `svir::anthropic::messages::{Encoder, Decoder}`, behind the same `Request`,
  `Event`, and `Completion`. It speaks API version `2026-10-21` and sends the
  key as a Bearer token (D50). An effort level is adaptive thinking, shown as
  a summary, at that effort; `Effort::Minimal` has no level there (D52). A
  request needs `max_tokens`, which the API requires (D53). The model listing
  follows every page. Unknown event types are skipped in both modes, as the
  API's versioning policy asks (D55).
* **`Reasoning::signature`, and `ReasoningSource::Thinking` and
  `ReasoningSource::RedactedThinking`**: a thinking block with the signature
  the server needs back, and a redacted block with its encrypted data in
  `signature`. Messages reasoning always goes back to the Messages API, and
  never to Chat Completions (D54). Absent from the serde form when unset.
* **`Completion::parts`**: the answer's text, reasoning, and calls in the
  order they arrived, which `Message::from(Completion)` sends back as they
  are, so the Messages API gets its thinking blocks back unchanged. Empty, and
  absent from the serde form, for Chat Completions, whose order is always
  reasoning, text, calls (D51).
* **`image_tokens`** on `ClientBuilder` and `Encoder`: the most one image
  counts for when a request is measured against `context_tokens`. An image
  counts as its base64 length, but no more than this; 16384 by default, the
  most the common open vision encoders make of one image. A model that
  charges less, as hosted APIs do, can be given its own figure (D49).

### Changed

* **No TLS by default, and `tls` is now `tls-ring`.** The default features
  are `client` alone, which speaks plain HTTP: all a model server on loopback
  needs. HTTPS takes `tls-ring` or `tls-aws-lc`, so only the provider the
  build chose is compiled in, and rustls keeps its process default. Without
  either, an `https` URL is `ErrorKind::Config` when the client is built.
  To upgrade: on the default features with an `https` URL, add
  `features = ["tls-ring"]`; a manifest that names `tls` renames it to
  `tls-ring`; `default-features = false, features = ["client", "tls-aws-lc"]`
  can become `features = ["tls-aws-lc"]` (D34).
* **HTTP 529 is `ErrorKind::Transport`**, retryable, as 503 is: the
  Messages API's overload. It was `Unsupported`.
* **`anthropic-version` is a header svir writes**: `ClientBuilder::header`
  refuses it, as it does `authorization` (D38).
* **An error that says the `prompt is too long` is a context overflow**,
  as the Messages API words one (D30).
* **An image counts for 16384 tokens at most in context admission.** It
  counted as its base64 length, so a 3 MB photo was 4 million tokens, and
  `context_tokens` refused a request with one though it fit. Such a request
  is admitted now. Text counts as before, by its bytes (D49).

## 0.1.7

### Added

* **`Effort::Minimal` and `Effort::Max`**, sent as `minimal` and `max`,
  the two levels of `reasoning_effort` OpenAI names that `Effort` had no
  variant for. `Max` is as much as the model offers; `XHigh` is now the
  level between `High` and `Max`. Which levels a model takes is the
  model's, and a level is sent as set (D46).
* **`Completion::cut_calls`**: the calls of an answer the output limit cut
  off, a `FinishReason::Length`, as `ToolCallDelta`s, each as far as it
  arrived: its index, its ID and name only if they did, its arguments as
  received. For display and records, never to run; the next request leaves
  them out (D47).
* **`ClientBuilder::lean_retry(false)`** turns off the retry without
  `reasoning_effort` and `stream_options` after a 400 or 422. The rejection
  is then the call's error, `ErrorKind::Unsupported` with the server's
  message, and nothing is learned: the next request carries the fields
  again. On by default (D48).

### Changed

* **With a `Length` finish, `calls` is empty.** The output limit may have
  cut any call short, and nothing on the wire says which, so none is
  executable: its calls are in `cut_calls`. They were in `calls` once each
  had an ID and a name, and went back with the answer as calls the server
  expected results for. A caller that runs `calls` without checking the
  finish runs nothing for such an answer now (D47).
* **A call with no ID or no name in an answer the output limit cut off is
  kept.** It was `ErrorKind::Protocol`, and the answer's text and usage were
  lost with it. With any other finish it is still `Protocol` (D47).

### Security

* **`rustls` 0.23.46 and `tokio` 1.53.3 at the least**, the first releases
  with the fixes for RUSTSEC-2026-0346 to RUSTSEC-2026-0349 (rustls) and
  RUSTSEC-2026-0386 (tokio's `AsyncFd`, which svir does not use). With the
  `tls` or `tls-aws-lc` feature, also update `rustls-webpki` to 0.103.16
  and `webpki-roots` to 1.0.10 or later (RUSTSEC-2026-0381 and
  RUSTSEC-2026-0382): svir reaches them through `rustls` and
  `hyper-rustls`, so `cargo update` picks them up.

## 0.1.6

### Fixed

* **Reasoning sent under both `reasoning_content` and `reasoning` arrives
  once.** mlx-vlm sends every piece of reasoning under both keys; it was two
  `Event::Reasoning` for each piece, and two copies in the completion. The
  same text under both keys in one delta is now one piece, from
  `ReasoningSource::ReasoningContent`. Different texts are still two
  carriers (D43).
* **A call of a named function finishes with `FinishReason::ToolCalls`.**
  vLLM finishes it with `stop`, as OpenAI has been reported to; that was
  `ErrorKind::Protocol`, so `ToolChoice::tool(name)` failed against the
  servers that keep it. Calls with a `stop` finish are now an answer of
  calls in both modes (D45).

### Changed

* **A server's message is read from `detail` when its error body has no
  `error`**, as mlx-vlm's are: the string, or the first validation error's
  `msg`. It is what `error.server_message()` returns, and on 400, 413, and
  422 a message there that speaks of a context overflow makes the error
  `ErrorKind::ContextOverflow` (D44).
* **More overflows are recognized by their words**: a message that speaks of
  the `context budget` or of `compacted context` is
  `ErrorKind::ContextOverflow` on 400, 413, and 422, and inside the stream,
  as mlx-vlm reports a conversation longer than its context limit (D30).

## 0.1.5

### Added

* **`Request::tool_choice(ToolChoice)`**: the model decides (`Auto`, the
  default, not sent), may not call a tool (`None`), must call one
  (`Required`), or must call a given one (`ToolChoice::tool(name)`). A call
  required of a request that offers no tools, or of a tool it does not
  offer, is `ErrorKind::Unsupported` when the request is encoded (D40).
* **`Request::response_format(..)`**: the answer as a JSON object
  (`ResponseFormat::Json`), or as JSON matching a `Schema`, a name and a
  JSON Schema, with `strict` sent only when it is set.
  `Schema::of::<T>()` derives the schema from a type with the `schemars`
  feature (D40, D41).
* **`Completion::parse::<T>()`**: the answer's text read as JSON into `T`,
  when it finished with `Stop`; any other finish is an error, even for valid
  JSON. Nothing else checks the answer against the schema (D41).
* **`FinishReason::Refusal`**: the model refused to answer, and the
  completion's text is its refusal, streamed as `Event::Text`. Chat
  Completions sends it in `refusal` in place of `content`, with a `stop`
  finish; OpenAI does, above all for a structured answer it will not give.
  Content and a refusal in one answer, or a refusal with tool calls, are
  `ErrorKind::Protocol` (D42).
* **The `structured` example**: an answer to the schema of a type, parsed
  back into it.

A tool choice and a response format are what the answer must meet, so the
compatibility retry, which leaves out `reasoning_effort` and
`stream_options`, keeps them. A server that does not take them fails the
request with `Unsupported` and its own message (D40).

The answer is not checked against either: the caller reads `calls` and
parses the text. LM Studio takes `required` without keeping it, rejects a
tool named in `tool_choice` and `ResponseFormat::Json`, and with reasoning
on sends JSON to a schema as reasoning, with no text; `Effort::Off` with
the format avoids that.

### Changed

* **A refusal is read.** Strict mode failed it with `Unsupported`, and
  lenient mode dropped it and completed with no text (D42).

## 0.1.4

### Added

* **`ToolResult::is_error`**, set by `ToolResult::error(call_id, message)`:
  the call failed, and the content says what went wrong. Chat Completions has
  no field for it, so the encoder sends `error: ` before the content. The
  flag is in the serde form only when it is true (D37).
* **`ClientBuilder::header(name, value)`**: a header sent with every request,
  the model listing too, for a gateway or a hosted endpoint that asks for one.
  Its value is treated as a credential: withheld from `Debug` and sent as a
  sensitive header. A name or value that cannot be sent, and the headers svir
  writes itself (`authorization`, `content-type`, `content-length`, `accept`,
  `host`, `transfer-encoding`, `connection`), are `ErrorKind::Config` when the
  client is built (D38).
* **`TextFile::escaped_len(n)` and `svir::body::escaped_len(bytes)`**: a text
  file's length once escaped into a JSON string, measured once by the caller,
  for example when the file was stored. The body is then built without
  reading the file; only its size is looked up. A length the file does not
  have fails with `ErrorKind::Attachment`, when the body is built or while it
  streams (D39).

### Changed

* **`Tools` flags a failed call instead of writing `error: ` into the
  content.** The result is `is_error`, and its content is the message alone.
  What goes on the wire for Chat Completions is the same as before.
* **A text file is checked to be UTF-8 while the body streams**, not only when
  it is measured, so a declared length cannot carry other bytes into the
  request. It fails with `ErrorKind::Attachment`.

## 0.1.3

### Added

* **`ErrorKind::ContentFilter`**: the server's content filter blocked the
  prompt, as Azure OpenAI reports with a 400 whose `error.code` is
  `content_filter`. It is not retryable: the prompt has to change. It was
  `Unsupported` before, and only `server_message()` said what happened.
* **Azure's asynchronous content filter is read.** It streams the answer
  unvetted and reports on it in annotations. An annotation that blocks
  nothing is skipped, before the finish reason or after it. One that blocks,
  by a `content_filter` finish or by a verdict marked `filtered: true`, makes
  the answer's finish `FinishReason::ContentFilter`, even after the model's
  own `stop`: Azure reports a word it caught only after the model finished
  that way, with no finish reason. The completion keeps the text as it was
  streamed, and a caller that shows it withdraws it. Annotations were
  `Unsupported` in both modes before.

### Fixed

* **A prompt the content filter blocked is no longer sent twice.** A 400 to
  a request with `reasoning_effort` or `stream_options`, which is nearly every
  request since usage is asked for by default, was retried without them, as a
  server that does not know them would need. The filter blocked the second
  attempt too, and its evaluation was billed again. The retry now follows only
  a rejection whose body explains nothing.

## 0.1.2

### Added

* **`FinishReason::ContentFilter`**: the server's content filter stopped the
  answer. The completion keeps the text that came before it, so a caller can
  show it and say why it ends. It was `Unsupported` in both modes before. Tool
  calls with this finish are a `Protocol` error, as with `Stop`: the filter may
  have cut a call short. Azure's asynchronous content filter, which vets text
  after streaming it, is not read yet: its annotations are `Unsupported` in
  both modes, so text it has not vetted never completes as an answer.

### Changed

* **Lenient mode fails on an unknown finish reason and on content after the
  finish reason**, as strict mode does. Both were pending a decision and
  already failed; this is now the settled behavior (D35).

### Fixed

* **Azure OpenAI streams decode in strict mode.** Azure starts the stream with
  a report on the prompt: a chunk with no choices, an empty `id` and `model`,
  and `prompt_filter_results`. Strict mode failed on it with "an empty choices
  array before the finish reason". It carries nothing of the answer and is now
  skipped in both modes, under its older name `prompt_annotations` too.

## 0.1.1

### Added

* **`Error::status()`**: the HTTP status of a response that was not a
  success, for a proxy that passes the upstream status on. `None` for every
  other failure, including an error inside a stream that began with `200`.
* **The `tls-aws-lc` feature**: HTTPS with the aws-lc-rs crypto provider in
  place of ring. A build that already has aws-lc-rs can take
  `default-features = false, features = ["client", "tls-aws-lc"]` and compile
  one provider only. With two providers compiled in, rustls has no default
  one, and other code that relies on it (`ClientConfig::builder()`) panics.

### Changed

* **The default wire limit is 64 MiB**, up from 4 MiB. A streamed answer
  spends a few hundred bytes a token on the wire, so 4 MiB cut off an answer
  after about 16,000 tokens, which a reasoning model can pass. The decoder
  keeps the answer, not the wire bytes.

### Fixed

* **Inline `<think>` tags are split out when a delta is nothing but part of
  one.** A delta such as `<thi` or `</`, with no text around it, was passed on
  as answer text instead of being held until the next delta decided it. The
  tags then stayed in the answer (`<thi`, `nk>hm</think>`), or the rest of the
  answer went to reasoning (`<think>hm`, `</`, `think>`). Models whose tokenizer
  has no single token for the tag send it this way, on servers without a
  reasoning parser. Reasoning from `reasoning_content` or `reasoning` was not
  affected.

## 0.1.0

The first release: OpenAI-compatible Chat Completions streaming, as served by LM Studio,
mlx-lm, llama.cpp, vLLM, and hosted endpoints.

### Added

* **Types.** `Request`, `Message` and its parts (text, `Image`, `TextFile`, reasoning, tool
  calls and results), `Tool`, `ToolCall`, `ToolResult`, `Event`, `Completion`, `Usage`,
  `Timing`, and `Effort`. Every public data type is `#[non_exhaustive]` and serializable.
* **Errors.** One `Error` with an `ErrorKind` a caller can act on, `is_retryable()`,
  `retry_after()`, and the server's own message behind `server_message()`, kept out of
  `Debug` and `Display`.
* **Encoder.** `openai::chat::Encoder` builds a request body whose exact length is known
  before its first byte. Attachments are read from disk a block at a time while the body is
  sent. `context_tokens` refuses a request that cannot fit before it is sent.
* **Decoder.** `openai::chat::Decoder`: SSE framing, tool calls assembled across deltas,
  reasoning from `reasoning_content`, `reasoning`, or inline `<think>` tags, usage, errors
  inside the stream, and limits on bytes, events, and tool calls. Strict by default, lenient
  on request; the outcome does not depend on how the bytes were chunked.
* **Client** (feature `client`, on by default). `Client::openai(url)` with `stream`,
  `complete`, `send` (the server's bytes unchanged, for a proxy), and `list_models`. Bearer
  authentication from a value, an environment variable, or a file; status codes mapped to
  error kinds; connect and idle timeouts; cancellation by dropping the stream. A server that
  rejects `reasoning_effort` or `stream_options` is detected once and remembered.
* **Context overflow** is recognized by the error's code, type, or message, in an error
  response and inside the stream.
* **HTTP seam.** The transport is hyper behind `http::Backend`; `.http(backend)` replaces it
  for a proxy, client certificates, or other roots. HTTPS through rustls is the `tls`
  feature, on by default.
* **Layers.** `layer::Layer` and `.wrap(closure)` around every call, with `Retry`, `Timeout`,
  and `Trace` (feature `tracing`) built in.
* **Tools.** The `Toolbox` trait and the `Tools` registry of typed handlers, with input
  schemas derived from types under the `schemars` feature.
