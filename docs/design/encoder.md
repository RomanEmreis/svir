# Encoder

A request becomes a body whose exact length is known before the first byte is sent (D10). The
encoder is `svir::openai::chat::Encoder`, `svir::openai::responses::Encoder` for the Responses
API, or `svir::anthropic::messages::Encoder` for the Messages API, and each produces a `Body`
(P2):

- `encoder.encode(&request)` does no I/O and takes attachments held in memory;
- `encoder.encode_files(&request).await` (feature `client`) first measures attachments held as
  file paths;
- `body.len()` is the exact length; `body.into_bytes()` gives an in-memory body whole, and
  `body.into_stream()` (feature `client`) gives a `BodyStream` that reads files as the body is
  sent. A `Body` is cheap to clone, and a clone produces the same bytes. `Body` and `BodyStream`
  live in `svir::body`, since the HTTP seam uses them too.

## The exact length

The body is built as a sequence of segments: literal JSON bytes, serialized up front, and
attachment segments encoded on demand. Each segment's encoded length is known in advance:

- base64 of `n` bytes is `4 * ceil(n / 3)`;
- a text file's JSON-escaped length is measured when the body is built, in one read of the file
  that also checks it is UTF-8, unless the caller declares it with `TextFile::escaped_len`,
  measured once with `svir::body::escaped_len`; then only the file's size is looked up (D39).

So the total length is exact before streaming starts, and the request is sent with
`Content-Length` rather than chunked. A file that cannot be read, is no longer the size it was
measured at, no longer encodes to the measured or declared length, or is a text file that is not
UTF-8 fails the stream with `Attachment` (P13) instead of sending a body that disagrees with its
`Content-Length`. When the recorded size is used up, one more read confirms the file ends there.
What is not a regular file is refused before it is opened.
The error says which of these it was, and which attachment, by its place in the request (D63).

Files are read in blocks whose size is a multiple of 3, so base64 blocks concatenate without
inner padding. JSON escaping is byte-wise: only ASCII bytes ever need escaping, and every byte of
a multi-byte UTF-8 character passes through unchanged, so a block boundary inside a character is
harmless. Escapes match `serde_json` exactly.

## Chat Completions

- Only what the request sets goes into the body, plus `stream: true`; nothing is implied (P11).
- Messages are laid out as in P12: plain string content unless there is an image, text and files
  joined into one text part in the order given, images after it as data URLs, tool results as
  the caller's string with `error: ` before a failed one (D37), reasoning sent back only on
  request under the key it arrived with and never when it came from `<think>` tags (D23), and
  empty-string content for a model message with tool calls and no text (D24).
- A part its role cannot carry, such as an image in a model message, is `Unsupported`, and an
  image without a media type is `Attachment`: nothing is dropped silently.
- Tools are `{"type": "function", "function": {"name", "description", "parameters", "strict"}}`,
  with `strict` only when it is on (D66).
- A tool choice is `"none"`, `"required"`, or `{"type": "function", "function": {"name"}}`, and
  a response format `{"type": "json_object"}` or
  `{"type": "json_schema", "json_schema": {"name", "schema", "strict"}}`, with `strict` only
  when it is on. The defaults are not sent, nor is `none` without tools. A call required of a
  request that offers no tools, or of a tool it does not offer, is `Unsupported` (D40).

## Messages

The Messages encoder lays the request out as P18 says: `max_tokens` required (D53), the system
prompt a top-level string, every part a block of its own in the order given, a model message sent
back as it came with its thinking blocks (D54), tool results as `tool_result` blocks of a user
message with `is_error` for a failed one, and messages of one wire role in a row joined. A cache
mark is a `cache_control`: a field of the body for the whole request, and otherwise on the system
prompt, the last tool, or the last block of a message that can carry it (D71). An effort level is
adaptive thinking, shown as a summary, at that `output_config.effort`; `Off` turns thinking off,
and `Minimal` has no level (D52). A tool choice is `none`, `any`, or one tool, and a schema goes
in `output_config.format`; a JSON answer without a schema has no layout there.

## Responses

The Responses encoder lays the request out as P20 says: `store: false` always (D58), the system
prompt as `instructions`, `max_tokens` as `max_output_tokens`, and `input` a list of items. A user
message is one item whose content holds its parts in order; each part of a model message is an
item of its own, its reasoning items going back with their ID and encrypted content (D59); a tool
result is a `function_call_output`, with `error: ` before a failed one. An effort level is
`reasoning.effort` alone, with no summary asked for (D60); a schema goes in `text.format`, and
tools are flat function tools that always say whether they are `strict`, since the API would
decide it otherwise (D66).

## Admission

With `encoder.context_tokens(n)`, the estimate plus `max_tokens` must fit in the context size and
`max_tokens` must not be 0, or the request fails with `ContextOverflow` before a byte is sent
(P14). The estimate is the length, with each image's base64 counted as no more than
`encoder.image_tokens(n)`, 16384 by default (D49).
