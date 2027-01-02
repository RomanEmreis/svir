# Decoder

The decoder is push-based and does no I/O: bytes go in, events come out. That lets it read a
stream that is being forwarded elsewhere unchanged (a proxy that relays bytes to a browser and
decodes them on the way past), as well as a stream it owns.

It is `svir::openai::chat::Decoder`, `svir::openai::responses::Decoder`, or
`svir::anthropic::messages::Decoder`: `Decoder::strict()` or `Decoder::lenient()`, then
`.limits(..)` and `.think(..)`. `decoder.push(&bytes)` returns what those bytes complete, as
`Result<Event, Error>` items in wire order, at most one error and always last. `decoder.finish()`
ends the input and reports a stream that never completed as `TruncatedStream`. A chunk
contributes all of its events or, when it is invalid, none. The client wraps it in an
`EventStream` over the response body.

## Events and the completion

Output is a `Stream` of `Result<Event, Error>` (D4). The types are in `src/response.rs`:

```rust
enum Event {
    Text(String),
    Reasoning(Reasoning),   // { source: ReasoningSource, text: String }
    ToolCallDelta(ToolCallDelta), // { index, id: Option<String>, name: Option<String>, arguments }
    Completed(Completion),
}

struct Completion {
    finish: FinishReason,
    text: String,
    reasoning: Vec<Reasoning>,
    calls: Vec<ToolCall>,
    cut_calls: Vec<ToolCallDelta>, // a `Length` finish's calls, never executable (D47)
    parts: Vec<Part>,              // the answer in wire order, when it has one (D51)
    usage: Option<Usage>,
    timing: Option<Timing>,
}
```

- `Text` and `Reasoning` are live deltas for display.
- `ToolCallDelta` is display data only. Executable calls exist only in `Completed`, which is
  emitted after a finish reason and `[DONE]` (D5). A stream that ends before that is a
  `TruncatedStream` error, never a partial completion.
- With a `Length` finish, `calls` is empty: the output limit may have cut any call short, so
  each is in `cut_calls` as far as it arrived, its ID and name only if they did. Added to the
  next request, the answer is its text and reasoning, without them (D47).
- `Completed` is the last item. Bytes after `[DONE]` are not read (P9).
- An answer asked for as JSON arrives as text like any other. `Completion::parse::<T>()` reads it
  into a type when it finished with `Stop`, and fails on any other finish; nothing checks it
  against the schema, nor the calls against the tool choice (D40, D41).

The outcome does not depend on how the bytes were chunked (P9). Events arrive in wire order, and
an error is delivered after every event decoded before it, even when both came in the same chunk.
Otherwise the same response could complete when read byte by byte and fail when read in one piece,
or lose the text that preceded an error.

## Strict and lenient

Strictness is a decoder policy, not two decoders (D3). Strict is the default. Lenient skips unknown
input and tolerates inconsistent metadata, but never anything that could make the answer or a tool
call wrong (P8): an answer with calls to run fails when something in it could not be read, which the
table marks with "a gap", and the error is the one strict mode has for it. The tables are those of
Chat Completions; what the [Messages](#messages) and [Responses](#responses) decoders do differently
follows them.

| Situation | Strict | Lenient |
| --- | --- | --- |
| Unknown SSE field (not `data`, `id`, `retry`, `event: message`, `event: error`, or a comment) | `Unsupported` | Ignored |
| `data` that is not valid JSON | `Protocol` | Ignored; a gap |
| Invalid UTF-8 in an event | `Protocol` | Replaced lossily; a gap |
| Unknown key in a delta (for example `audio`) | `Unsupported` | Ignored |
| A chunk with an empty `choices` array before the finish reason, other than a prompt report | `Protocol` | Ignored |
| More than one choice, or a choice index other than 0 | `Unsupported` | The choice seen first is read, the others are skipped |
| `id` or `model` changes mid-stream | `Protocol` | Ignored |
| Usage reported twice | `Protocol` | The last one kept |
| Usage without `prompt_tokens` or `completion_tokens` | `Protocol` | Usage ignored |
| Error object inside an open stream, or an `event: error` event | `Server`, or `ContextOverflow` when it says so, with the server's message (D29, D30) | The same |

Enforced the same way in both modes (P8):

| Situation | Outcome |
| --- | --- |
| Wire bytes, event bytes, tool calls, or parts over limit | `ResponseLimit` |
| End of stream, or `[DONE]`, before a finish reason; end of stream before `[DONE]` | `TruncatedStream` |
| Tool calls with duplicate or changing IDs, missing IDs or names, or non-contiguous indices | `Protocol` |
| `tool_calls` finish without calls, or calls with a `content_filter` finish | `Protocol` |
| Content and a refusal in one answer, or a refusal with tool calls (D42; the Messages API differs, below) | `Protocol` |
| A finish reason other than `stop`, `tool_calls`, `length`, and `content_filter` (D35) | `Unsupported` |
| Content after the finish reason (D35) | `Unsupported` |
| An annotation from an asynchronous content filter with a finish reason other than `content_filter` (D35) | `Unsupported` |

Two SSE details are framing, not leniency, and hold in both modes: several `data` lines in one
event join with a newline, and both `reasoning_content` and `reasoning` are reasoning. Calls with
a `stop` finish are an answer of calls, finished with `ToolCalls` in both modes (D45).

A prompt report, a chunk with an empty `choices` array and `prompt_filter_results` (or the older
`prompt_annotations`), is known input: it carries nothing of the answer and is skipped whole in
both modes, its empty `id` and `model` included. So is an annotation from an asynchronous content
filter, a choice with `content_filter_offsets` and no delta, before the finish reason or after
it, unless it blocks: a verdict marked `filtered: true`, or a `content_filter` finish, makes the
answer's finish `ContentFilter`, even after the model's own (D35). A refusal, sent in
`refusal` in place of `content`, is the answer's text, and makes the finish `Refusal` (D42). A
call ID repeated on later pieces of the same call is consistent; one that changes is not (P10).

Limits and their current defaults: 64 MiB of wire bytes per attempt (D32), 256 KiB per SSE
event, and 64 tool calls per response. An answer on the Messages or Responses API has at most
16,384 parts, which is not settable (P24).

## Messages

The Messages decoder reads named events and content blocks (P19) with the same modes and limits. An
event type it does not know is skipped in both modes, as the API's versioning policy asks, and so
are fields added to known objects; a block type or a delta type it does not know is `Unsupported` in
strict mode and skipped in lenient mode (D55). In lenient mode, a delta type it does not know inside
a call is a gap, and so is an event with no type. What makes the answer ambiguous fails in both: a
delta for a block that is not open or of the wrong type for it, a block index out of order. Blocks
may overlap, since every event names its block: a block takes its place in the answer when it
starts, whenever it stops. Text or thinking for a block after the next one started fails, as a live
event does not say which block it is from (P19). Stop reasons map to the same finishes, `refusal` to
`Refusal` with the text before it kept, and `schema_enforcement_failed` to `SchemaMismatch` (D67).
One that contradicts the stop reason before it is `Protocol`, and a block after the stop reason
`Unsupported` (D47). An answer that ends with either, or at the output limit, may stop inside a
block, and its calls are cut calls (D47). The completion holds each thinking block with its
signature, and every block in `parts` (D51, D54).

## Responses

The Responses decoder reads named events and output items (P21), with the same modes and limits.
Items may overlap as blocks may, under the same rule for late text and reasoning. An event type it
does not know is skipped in both modes, as most belong to the built-in tools svir does not send; an
item type or a content part type it does not know is `Unsupported` in strict mode and skipped in
lenient mode (D61). `response.completed` is `Stop`, or `ToolCalls` for an answer of calls;
`response.incomplete` is `Length` or `ContentFilter` by its reason, llama.cpp's `context_limit`
included; `response.failed` and an `error` event fail the stream as D29 and D30 say. A
`response.completed` whose response says that it stopped short or failed is read as that (D47). What
did not stream is read from the finished item, and a finished call that contradicts what did is
`Protocol` in both modes; an event with no type is a gap in lenient mode (P21). Each reasoning item
is one `Reasoning`, with its ID and encrypted content, and every item is in `parts` (D51, D59).
