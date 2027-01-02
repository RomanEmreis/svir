# Wire protocol: Anthropic Messages

What the Anthropic Messages API does on the wire, as far as svir uses it. Decisions about it are in
[decisions.md](decisions.md) (D50-D55, P18, P19); Chat Completions is in
[wire-protocol.md](wire-protocol.md).

Upstream references: [Messages](https://platform.claude.com/docs/en/api/messages/create),
[Streaming](https://platform.claude.com/docs/en/build-with-claude/streaming),
[Thinking](https://platform.claude.com/docs/en/build-with-claude/thinking),
[Effort](https://platform.claude.com/docs/en/build-with-claude/effort),
[Stop reasons](https://platform.claude.com/docs/en/build-with-claude/handling-stop-reasons),
[Errors](https://platform.claude.com/docs/en/api/errors),
[Versions](https://platform.claude.com/docs/en/api/versioning),
[Models](https://platform.claude.com/docs/en/api/models/list).

## 1. Endpoints and headers

- `POST {base}/v1/messages`, with `stream: true` in the body for a server-sent event stream.
  The hosted base is `https://api.anthropic.com`.
- `GET {base}/v1/models` lists models (section 6).
- `anthropic-version` names the API version; it is required. `2026-10-21` is the current one.
  Unlike `2023-06-01`, it rejects `temperature`, `top_p`, and `top_k` on every model, a
  `document` block in an assistant message, and a `text` block with citations in a user message.
- The API key is sent as `Authorization: Bearer <key>`, as the SDKs that speak `2026-10-21` send
  it, or as `x-api-key: <key>`, the older form. `anthropic-beta` turns on beta features.

## 2. Request body

### 2.1 Fields

| Field | Meaning |
| --- | --- |
| `model` | Required. |
| `max_tokens` | Required. The most output tokens, thinking included. |
| `messages` | Required. Turns of role `user` or `assistant`, and on newer models `system` (section 2.4); consecutive turns of one role are combined into one. |
| `system` | The system prompt: a string, or an array of `text` blocks. |
| `cache_control` | Caches the prompt up to its last block that can be cached (section 2.5). |
| `stream` | `true` for the event stream. |
| `temperature` | Rejected on `2026-10-21` (section 1). |
| `tools` | `[{name, description, input_schema}]`, plus optional fields such as `strict`: `true` keeps the input of a call to the schema, which has to set `additionalProperties: false` on every object. |
| `tool_choice` | `{type: "auto"}` (the default), `{type: "any"}`, `{type: "tool", name}`, or `{type: "none"}`. The newest models reject `any` and `tool` with 400. |
| `thinking` | `{type: "adaptive"}`, `{type: "disabled"}`, or, on older models, `{type: "enabled", budget_tokens}`. `display` is `"summarized"` or `"omitted"`. |
| `output_config` | `effort` (`low`, `medium`, `high`, `xhigh`, `max`) and `format` (`{type: "json_schema", schema}`). |

### 2.2 Content blocks

A message's `content` is a string or an array of blocks:

- `text`: `{type: "text", text}`.
- `image`: `{type: "image", source: {type: "base64", media_type, data}}`.
- `tool_use` (assistant): `{type: "tool_use", id, name, input}`, `input` a JSON object.
- `tool_result` (user): `{type: "tool_result", tool_use_id, content, is_error}`. In a user message
  that answers calls, the results come before any other block, and all results of one answer go
  in one message.
- `thinking` (assistant): `{type: "thinking", thinking, signature}`.
- `redacted_thinking` (assistant): `{type: "redacted_thinking", data}`, encrypted, no readable
  text.

Thinking blocks go back unchanged. Within the latest assistant message, they must be the blocks
the model produced, in their order: none rearranged, edited, or dropped. On the newest models
(Opus 5.5, Sonnet 5.5, the Fable line), a thinking block is bound to the conversation that
produced it, and a history whose earlier messages changed is rejected with 400 (`Invalid
signature in thinking block ... bound to a different conversation`). The API drops, unbilled,
blocks the current model cannot read.

### 2.3 Thinking and effort

- Current models take adaptive thinking, whose depth `output_config.effort` sets. A thinking
  budget is rejected with 400 on Opus 4.7 and later, Sonnet 5 and later, and the Fable line, and
  deprecated on Opus 4.6 and Sonnet 4.6.
- Without `thinking`, Opus 4.7 and 4.8 run without thinking, and the Claude 5 models run adaptive.
- Some models cannot turn thinking off: Opus 5.5, Sonnet 5.5, and the Fable line answer
  `{type: "disabled"}` with 400.
- `display` defaults to `"omitted"` on the Claude 5 models: thinking blocks arrive with empty text
  and a signature. `"summarized"` returns a summary of the reasoning. The display does not change
  what is billed, nor the signature.
- `effort` defaults to `high`, and to `medium` on Opus 5.5 and Haiku 5.5. `xhigh` exists from Opus
  4.7 on; there is no `minimal`.

### 2.4 System messages in the conversation

- `{role: "system", content}` in `messages`, a string or `text` blocks, applies from its place on.
  Opus 4.8 and later, Sonnet 5.5 and later, Haiku 5.5, and the Fable line take it; Sonnet 5 does
  not.
- It has to follow a `user` turn, one of tool results included, and come last or before an
  `assistant` turn. Anywhere else, first included, it is a 400. System messages in a row are
  judged together.
- The API takes the text as the operator's word, so text from outside does not belong in it.
  Sonnet 5.5 and Haiku 5.5 may take one right after a tool result for an injection, and ignore it.

### 2.5 Prompt caching

- Nothing is cached unless asked. `cache_control: {type: "ephemeral"}` at the top level marks the
  last block that can be cached, and moves on as the conversation grows; on a tool, a `system`
  block, or a content block it marks that block. The prefix is the tools, then `system`, then
  `messages`, up to the mark.
- `ttl` is `"5m"`, the default, or `"1h"`, counted from the last use. Marks of an hour come before
  those of 5 minutes, or the request is a 400.
- At most four marks, the top-level one included; a fifth is a 400. A mark finds what an earlier
  request wrote at most 20 blocks before it.
- `thinking` blocks and empty text take no mark.
- A prompt under the model's minimum, 512 to 4096 tokens, is not cached, with no error: both
  counts of the usage (section 3) are 0.
- Amazon Bedrock's older endpoint (`bedrock-runtime`) answers the top-level field with 400, and
  takes the marks on blocks.

## 3. Response stream

### 3.1 Events

Each event has a name (`event: message_start`) and data whose `type` is the same name:

1. `message_start`: `{message: {id, type, role, model, content: [], stop_reason: null, usage}}`.
2. Per content block: `content_block_start` (`{index, content_block}`), any number of
   `content_block_delta` (`{index, delta}`), and `content_block_stop` (`{index}`). The index is
   the block's place in the message's content, from 0.
3. One or more `message_delta`: `{delta: {stop_reason, stop_sequence}, usage}`.
4. `message_stop`.

`ping` events may come anywhere. New event types may be added; the versioning policy asks clients
to skip those they do not know, and lets the values in objects expand.

### 3.2 Blocks and deltas

| Block | Starts as | Deltas |
| --- | --- | --- |
| `text` | `{type: "text", text: ""}` | `text_delta` (`text`) |
| `thinking` | `{type: "thinking", thinking: "", signature: ""}` | `thinking_delta` (`thinking`), then one `signature_delta` (`signature`) just before the stop |
| `redacted_thinking` | `{type: "redacted_thinking", data}` | none: it arrives whole |
| `tool_use` | `{type: "tool_use", id, name, input: {}}` | `input_json_delta` (`partial_json`), pieces of the input's JSON text |

With `display: "omitted"`, a thinking block streams one `thinking_delta` with empty text, then
its signature. By default the API buffers each key and value of a tool input until it is whole,
so input pieces may arrive after a pause.

### 3.3 Stop reasons

`stop_reason` is null in `message_start` and given in `message_delta`:

| Value | When |
| --- | --- |
| `end_turn` | The model finished. |
| `max_tokens` | The answer reached `max_tokens`. |
| `stop_sequence` | The model wrote one of the request's `stop_sequences`. |
| `tool_use` | The model calls tools. |
| `pause_turn` | A server tool's loop reached its limit; the turn continues in a later request. |
| `refusal` | Safety classifiers declined; text already streamed stays. `stop_details` says why. |
| `model_context_window_exceeded` | The answer filled the model's context window. |
| `schema_enforcement_failed` | On models later than Claude 5.5, the output never matched the schema of a strict tool or of `output_config.format`. The answer is to be discarded; it is billed. |

On those models a strict call that does not match is left out of the answer, with the calls after
it. On a stream its block stays open: it gets no `content_block_stop`, no block follows it, and the
answer ends with `schema_enforcement_failed`, another early stop such as `max_tokens` or `refusal`,
or an `error` event.

### 3.4 Usage

`message_start` carries `usage` with `input_tokens`, `cache_creation_input_tokens`,
`cache_read_input_tokens`, and `output_tokens`; the total input of a request is the sum of the
first three. The counts in `message_delta` are running totals. `output_tokens_details`
carries `thinking_tokens` where the API reports it.

### 3.5 Errors inside the stream

After a `200`, an error arrives as an event:

```text
event: error
data: {"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}
```

The stream ends there. Its `error.type` is one of those of section 5.

## 4. Message order and compatibility

- The first message is `user`. Consecutive turns of one role are combined by the API.
- An assistant message may end the list as a prefill on older models; the 4.6 family and later
  reject a prefill with 400.

## 5. HTTP errors

Errors are JSON: `{"type": "error", "error": {"type", "message"}, "request_id"}`, with an optional
`error.details.error_code`.

| Status | `error.type` | |
| --- | --- | --- |
| 400 | `invalid_request_error` | A prompt over the context window says `prompt is too long: N tokens > M maximum`. Spend limits set by the organization are also 400. |
| 401 | `authentication_error` | |
| 402 | `billing_error` | |
| 403 | `permission_error` | |
| 404 | `not_found_error` | An unknown model as well. |
| 413 | `request_too_large` | The body is over the size limit (128 MB on the Messages API). |
| 429 | `rate_limit_error` | `retry-after` in seconds; a spend cap has none and `error.details.error_code` `enforced_spend_limit_reached`. |
| 500 | `api_error` | Or `timeout_error`. |
| 504 | `timeout_error` | |
| 529 | `overloaded_error` | Retryable. |

A response may carry `x-should-retry: true` or `false`, and `retry-after-ms` next to
`retry-after`. Every response, a success included, carries its ID in `request-id`, the same as
the error body's `request_id`; a 409 is a conflict that passes, and the API's clients retry it.

## 6. Observed servers

### 6.0 The hosted API

Run on 2026-11-27 against `https://api.anthropic.com` with `claude-haiku-5-5`, through
`tests/live.rs` with `SVIR_API=anthropic`: all 13 tests pass. It takes the key as
`Authorization: Bearer` with `anthropic-version: 2026-10-21`; adaptive thinking with a summarized
display and an effort level; thinking turned off with an output format; a required tool by name;
an image and a text file; and, in a tool loop, the signed thinking blocks of the answer sent back
with its text and calls in the order they came.

Run again on 2026-12-25, `tests/live.rs` having grown: all 16 pass. A system prompt marked with
`cache_control` is read from the cache by the next request.

### 6.1 LM Studio

Observed on 2026-11-26 at `/v1/messages`, serving `thinkingmachines/inkling-2-mini` and
`qwen/qwen3.8-27b`:

- The stream follows section 3: `message_start`, one block, `message_delta`, `message_stop`, no
  `ping`. `message_start` reports `input_tokens`, `output_tokens` 0, and
  `cache_read_input_tokens` 0; `message_delta` repeats the input count beside the output.
- `anthropic-version: 2026-10-21`, `thinking` (adaptive or disabled), and `output_config` are
  taken without an error.
- With Qwen3.8, whose format it parses, the answer is blocks: a `thinking` block with no
  `signature` at its start and no `signature_delta`, a `text` block (`"\n\n"` before a call), and
  `tool_use` blocks whose input arrives as `input_json_delta` pieces, with a `tool_use` stop. It
  takes a thinking block back with an empty signature, and tool results, so a tool loop
  completes.
- `tool_choice` `{type: "tool", name}` is ignored: the model answers as it likes, with
  `end_turn`. Chat Completions on the same server rejects a named tool choice with 400 instead.
- `output_config.format` has no effect, nor has the older `output_format`: the answer is prose.
- It has no parser for inkling-2-mini's format. The reasoning, the model's markers
  (`<|message_model|>`, `<|content_thinking|>`, `<|content_text|>`, `<|end_message|>`), and a tool
  call written as `<|content_invoke_tool_json|>{"name": ..., "args": ...}` all arrive as text in
  one `text` block, with `end_turn`. `tool_choice` and `output_config.format` change nothing.
  Chat Completions on the same server sends the same text as `content`, with no `tool_calls` and
  a `stop` finish.

Observed on 2026-12-25, LM Studio 0.4.26+4, serving `qwen/qwen3.8-27b`:

- `cache_control` is taken without an error, at the top level and on a block. The server caches on
  its own, and `cache_read_input_tokens` counts what it read.
- A `system` message inside `messages` reaches the model, joined with the system prompt
  (wire-protocol 2.2).
- Through `tests/live.rs` with `SVIR_API=anthropic`, 14 of 16 tests pass. The two that fail ask for
  a tool by name and for a schema, as above.

`anthropic/decoder/lmstudio.sse` is an inkling-2-mini answer, and `lmstudio-tools.sse` a Qwen3.8
call.

### 6.2 llama.cpp

Observed on 2027-01-02 at `/v1/messages`, `llama-server` build 13368 (7b923e60a), serving a tiny
test model, with a grammar for the shape of the answer:

- A block does not stop before the next one starts. With thinking and a text, the `text` block
  starts while the `thinking` block is open; after the last `text_delta` comes a `signature_delta`
  with an empty signature for the thinking, then both stops in the order of their indexes. Later
  builds stop a block before the next one starts
  ([ggml-org/llama.cpp#35853](https://github.com/ggml-org/llama.cpp/pull/35853), merged 2026-12-30).
- An answer that fills the context stops with `max_tokens`.
- `message_start` reports `input_tokens` past what the cache served, and the cached ones as
  `cache_read_input_tokens`.

`anthropic/decoder/llama-cpp.sse` is an answer of thinking and a text.

## 7. Model listing

`GET /v1/models` returns `{data: [{type: "model", id, display_name, created_at, ...}], has_more,
first_id, last_id}`, newest first. `limit` takes 1 to 1000 (default 20), and `after_id` the
`last_id` of the page before.
