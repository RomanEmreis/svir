# Wire protocol: OpenAI Responses

What the OpenAI Responses API does on the wire, as far as svir uses it. Decisions about it are in
[decisions.md](decisions.md) (D57-D61, P20, P21); Chat Completions is in
[wire-protocol.md](wire-protocol.md).

Upstream references: [Create a response](https://developers.openai.com/api/reference/resources/responses/methods/create),
[Streaming events](https://developers.openai.com/api/reference/resources/responses/streaming-events),
[Streaming](https://developers.openai.com/api/docs/guides/streaming-responses),
[Reasoning](https://developers.openai.com/api/docs/guides/reasoning),
[Conversation state](https://developers.openai.com/api/docs/guides/conversation-state),
[Function calling](https://developers.openai.com/api/docs/guides/function-calling),
[Migrating from Chat Completions](https://developers.openai.com/api/docs/guides/migrate-to-responses),
[Error codes](https://developers.openai.com/api/docs/guides/error-codes).

## 1. Endpoints and headers

- `POST {base}/v1/responses`, with `stream: true` in the body for a server-sent event stream.
  The hosted base is `https://api.openai.com`.
- `GET {base}/v1/models` lists models, as for Chat Completions.
- The API key is sent as `Authorization: Bearer <key>`.

## 2. Request body

### 2.1 Fields

| Field | Meaning |
| --- | --- |
| `model` | Required. |
| `input` | A string, taken as a user message, or a list of items (section 2.2). |
| `instructions` | The system prompt. Not carried over by `previous_response_id`. |
| `stream` | `true` for the event stream. |
| `store` | Whether the response is kept on the server, for 30 days. `true` when omitted. |
| `include` | Extra output, such as `reasoning.encrypted_content`, which reasoning items now carry by default; the value is still accepted. |
| `prompt_cache_options`, `prompt_cache_breakpoint` | As in Chat Completions; `instructions` cannot carry a breakpoint. svir sends neither (D71). |
| `max_output_tokens` | The most output tokens, reasoning included. At least 16: OpenAI rejects a lower one with 400. |
| `temperature` | As in Chat Completions. |
| `reasoning` | `effort` (`none`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`, as the model takes them), `summary` (`auto`, `concise`, `detailed`), `context` (`auto`, `current_turn`, `all_turns`), and `mode` (`standard`, `pro`). |
| `text` | `format`: `{type: "text"}`, `{type: "json_object"}`, or `{type: "json_schema", name, schema, strict, description}`; and `verbosity`. |
| `tools` | Function tools, `{type: "function", name, description, parameters, strict}`, flat rather than under a `function` key, and the built-in tools. |
| `tool_choice` | `"none"`, `"auto"` (the default), `"required"`, `{type: "function", name}`, or `{type: "allowed_tools", mode, tools}`. |
| `parallel_tool_calls` | `false` allows one call at most. |
| `previous_response_id`, `conversation`, `background`, `context_management`, `prompt` | State kept on the server. |

When a tool omits `strict`, the API normalizes its schema to strict mode where it can, and falls
back to non-strict where it cannot; `strict: false` keeps it as given.

### 2.2 Input items

- `message`, role `user`, `system`, or `developer`: `{type: "message", role, content}`, content a
  string or a list of parts:
  - `{type: "input_text", text}`;
  - `{type: "input_image", image_url, detail}`, the URL a data URL for an image sent inline;
  - `{type: "input_file", file_data, file_id, file_url, filename}`.
- `message`, role `assistant`: the short form `{type: "message", role: "assistant", content}`
  with a string, or the output form `{type: "message", id, role, status, content}` with
  `output_text` and `refusal` parts, whose `id` and `status` are required. Either may carry
  `phase`, `commentary` or `final_answer`, which OpenAI asks to be sent back as it came when the
  history is replayed by hand, and does not require.
- `function_call`: `{type: "function_call", call_id, name, arguments, id}`; `id` (`fc_...`) is
  optional, `arguments` a JSON string.
- `function_call_output`: `{type: "function_call_output", call_id, output}`; `output` a string,
  or a list of `input_text`, `input_image`, and `input_file` parts.
- `reasoning`: `{type: "reasoning", id, summary, content, encrypted_content}`; `id` and
  `summary` (a list of `{type: "summary_text", text}`, which may be empty) are required, and
  `content` is a list of `{type: "reasoning_text", text}`.

### 2.3 Reasoning across turns

- Without `store`, or for an organization under Zero Data Retention, the history goes back whole:
  OpenAI asks for every output item to be replayed, reasoning items included, and for the
  reasoning items of an answer with calls to go back with the call outputs.
- Reasoning items carry `encrypted_content` by default. The API does not return the reasoning's
  text; a summary comes only when `reasoning.summary` asks for it, and the latest models may
  refuse that to an organization that is not verified.
- Reasoning does not carry between model families, and the API removes reasoning items it cannot
  use: for a changed history (`prefix_mismatch`), another model, user, or organization, or a turn
  boundary. On GPT-6.2 and later, a modified history removes them too.
- `reasoning.context` says how far back reasoning is used: the GPT-5.6 family and later default
  to `all_turns`, earlier models to `current_turn`.
- Supported effort levels depend on the model: GPT-6 Astra, GPT-6.2 Astra, and GPT-6.2 Sol
  reject `none` with 400, and GPT-6.1 Sol rejects `none` and `minimal`. Most current models
  default to `medium`.

## 3. Response stream

### 3.1 Events

Each event has a name (`event: response.output_text.delta`) and data whose `type` is the same
name, with a `sequence_number`:

1. `response.created` (`{response}`), then `response.in_progress`. `response.queued` comes
   first for a queued response.
2. Per output item: `response.output_item.added` (`{output_index, item}`), the item's own events,
   and `response.output_item.done` (`{output_index, item}`, the whole item). The index is the
   item's place in `output`, from 0.
3. One of `response.completed`, `response.incomplete`, or `response.failed`, each `{response}`,
   the whole response with its `usage`.

Most of the event types belong to the built-in tools (web search, file search, code interpreter,
image generation, MCP, shell) and to audio; new ones are added often, such as
`response.compaction.compacting`.

### 3.2 Items and their events

| Item | Starts as | Events |
| --- | --- | --- |
| `message` | `{type: "message", id, role: "assistant", status, content: [], phase}` | Per content part: `response.content_part.added` (`{output_index, content_index, item_id, part}`), `response.output_text.delta` (`delta`, with `logprobs`) or `response.refusal.delta` (`delta`), `response.output_text.done` (`text`) or `response.refusal.done` (`refusal`), `response.content_part.done`. `response.output_text.annotation.added` adds citations. |
| `reasoning` | `{type: "reasoning", id, summary: [], encrypted_content}` | Per summary part: `response.reasoning_summary_part.added` (`{summary_index, part}`), `response.reasoning_summary_text.delta` (`{summary_index, delta}`), `.done` (`text`), `response.reasoning_summary_part.done`. Servers that return the reasoning send `response.reasoning_text.delta` (`{content_index, delta}`) and `.done`. |
| `function_call` | `{type: "function_call", id, call_id, name, arguments: "", status}` | `response.function_call_arguments.delta` (`{item_id, output_index, delta}`), then `.done` (`arguments`, whole). |

The `encrypted_content` of a reasoning item is final in its `response.output_item.done`.

### 3.3 How a response ends

`response.status` is `completed`, `incomplete`, `failed`, `cancelled`, `queued`, or
`in_progress`.

| Event | When |
| --- | --- |
| `response.completed` | The model finished, with text, calls, or a refusal (a `refusal` content part). There is no separate status for calls. |
| `response.incomplete` | `incomplete_details.reason` says why: `max_output_tokens`, `content_filter`, `max_messages`, or `steered` (after a WebSocket `response.steer`). |
| `response.failed` | `response.error`: `{code, message, param, type}`, `code` one of `server_error`, `rate_limit_exceeded`, `invalid_prompt`, `data_residency_mismatch`, `bio_policy`, `misalignment_policy_violation`, `vector_store_timeout`, or one of the image errors (`invalid_image`, `image_too_large`, `failed_to_download_image`, ...). |

### 3.4 Usage

`response.usage`: `input_tokens`, with `input_tokens_details` (`cached_tokens`,
`cache_write_tokens`) counted in it; `output_tokens`, with `output_tokens_details.reasoning_tokens`
counted in it; and `total_tokens`.

### 3.5 Errors inside the stream

```text
event: error
data: {"type": "error", "code": "server_error", "message": "...", "param": null, "sequence_number": 4}
```

The fields are at the top of the object, not under `error`. A failure of the model's run is
`response.failed` instead.

## 4. HTTP errors

Errors are JSON, as for Chat Completions: `{"error": {"message", "type", "param", "code"}}`.

| Status | |
| --- | --- |
| 400 | `invalid_request_error`; an effort level the model does not take, for one. |
| 401 | Authentication: a key that is wrong, a user outside an organization, an IP not allowed. |
| 403 | A country, region, or territory not supported. |
| 429 | Rate limits (`Retry-After`), `slow_down`, and quotas: `credit_balance_exhausted`, `organization_spend_limit_exceeded`, `project_spend_limit_exceeded`, `api_key_spend_limit_exceeded`, `organization_usage_limit_exceeded`. |
| 500 | A server error. |
| 503 | `service_unavailable_error`, `server_is_overloaded`. |

The retry headers and the request ID are those of Chat Completions: `retry-after-ms` next to
`Retry-After`, `x-should-retry`, and `x-request-id` on every response.

## 5. Observed servers

### 5.1 LM Studio

Observed on 2026-12-05 at `/v1/responses`, LM Studio 0.4.26, serving `qwen/qwen3.8-27b`:

- The stream follows section 3: `response.created`, `response.in_progress`, each output item
  between `response.output_item.added` and `.done`, and `response.completed`. Every event has its
  `event:` line and a `sequence_number`.
- Reasoning is a `reasoning` item with an empty `summary`, no `encrypted_content`, and the
  reasoning's text as `reasoning_text` content, streamed as `response.reasoning_text.delta`. It
  takes the item back with that content, so a tool loop completes.
- A call's arguments come in no `response.function_call_arguments.delta`: only in
  `response.function_call_arguments.done` and in the finished item. A message holding `"\n\n"`
  comes before the call, as on its other endpoints.
- An answer cut off at `max_output_tokens` ends with `response.completed`, `status: "completed"`,
  and `incomplete_details: null`, with `output_tokens` equal to the limit, rather than with
  `response.incomplete`. svir reports it as `Stop`, as the server says.
- `text.format` is dropped: the response echoes `{type: "text"}`, and a request for a JSON schema
  is answered in prose. Chat Completions on the same server holds to the schema; its Messages
  endpoint ignores `output_config.format` the same way (wire-protocol-anthropic 6.1).
- `reasoning.effort`, `store: false`, `instructions`, `input_image`, and the tool choices `none`
  and `{type: "function", name}` are taken without an error.
- Usage reports `input_tokens`, `output_tokens`, `total_tokens`, `cached_tokens` 0, and
  `reasoning_tokens`.

Through `tests/live.rs` with `SVIR_API=responses`, 11 of 13 tests pass. The two that fail ask for
an output limit and for a schema, which LM Studio reports and handles as above. On 2026-12-25,
with LM Studio 0.4.26+4, 14 of 16 pass, and the same two fail.

`responses/decoder/lmstudio-tools.sse` is a Qwen3.8 call, and `lmstudio-limit.sse` an answer cut
off at the output limit.

### 5.2 Azure OpenAI

Run on 2026-12-23 through `tests/live.rs` with `SVIR_API=responses`: 13 of 14 tests pass. A tool
loop completes with tools sent as `strict: false`, a strict tool is called with arguments that fit,
and a request for a JSON schema is answered with JSON that fits it. The test that failed asked for
8 output tokens and got a 400, below the least the API takes (2.1); it asks for 16 now.

### 5.3 llama.cpp

Observed on 2027-01-02 at `/v1/responses`, `llama-server` build 13368 (7b923e60a), serving a tiny
test model, with a grammar for the shape of the answer:

- An item is not done before the next one is added. With reasoning and a text, the `message` is
  added while the `reasoning` item is open, and both `response.output_item.done` come after the last
  delta, in the order of their indexes. Its code does the same before and between calls; no answer
  with calls was recorded. Reported as
  [ggml-org/llama.cpp#34685](https://github.com/ggml-org/llama.cpp/issues/34685).
- Reasoning is a `reasoning` item with an empty `summary`, an empty `encrypted_content`, and its
  text as `reasoning_text` content, streamed as `response.reasoning_text.delta`.
- An answer cut off at `max_output_tokens` ends with `response.incomplete` and that reason. One that
  fills the context has the reason `context_limit`, where Chat Completions on the same server
  finishes with `length`.
- Events have no `sequence_number`. Usage has no `output_tokens_details`.

`responses/decoder/llama-cpp.sse` is an answer of reasoning and a text.

## 6. Model listing

As for Chat Completions: `GET /v1/models` returns `{object: "list", data: [{id, object, created,
owned_by}]}`, unpaged.
