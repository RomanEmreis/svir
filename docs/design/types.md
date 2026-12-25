# Types

Provider-neutral types describe what a caller needs, not the union of every server's JSON. Wire
types stay private to the adapter that speaks them. Every public data type is `#[non_exhaustive]`
and serializable, and its serde form is a public contract (D22), pinned in
`tests/serde_contract.rs`. Types are built with constructors and builder methods, with public
fields for reading. The doc comments in `src/` are the reference; this is the summary.

## The request

- A **request** has a model, an optional system prompt, messages, tools, and parameters. The
  system prompt is a field, not a message: each adapter puts it where its API expects it.
- A **cache mark** (`Cache::Short` or `Cache::Long`), on the request, on its system prompt, or on
  a message, asks the Messages API to cache the prompt up to there. The other APIs cache on their
  own, and get nothing for it (D71).
- A **tool choice** lets the model decide (the default), forbids a tool call, or requires one, of
  any tool offered or of one by name. A **response format** asks for text (the default), JSON,
  or JSON matching a `Schema`: a name, a JSON Schema, and whether the server must keep to it
  strictly. Both are what the answer must meet, and are never dropped (D40).
- **Effort** is the requested reasoning effort, `Off`, `Minimal`, `Low`, `Medium`, `High`,
  `XHigh`, or `Max` (D46); each adapter maps it to its API (D13).
- A **tool descriptor** is a name, a description, a JSON Schema for the input, and whether the
  server must keep to it strictly (D66).

## Messages and parts

- A **message** has a role (`User`, `Assistant`, `Tool`, or `System` for an instruction given
  inside the conversation, D72) and parts in order: text, image, text file, reasoning and tool
  calls (assistant), and a tool result (tool role). A system message carries text alone.
  Which parts a role may carry is checked when the request is encoded. A `Completion` converts
  into an assistant message with its reasoning, text, and calls.
- An **attachment** (`Image`, `TextFile`) has a `Source`: a path, read while the body streams
  with its size measured when the body is built, or bytes in memory (serialized as base64). A
  text file may declare its escaped length, measured when the application stored it (D39).
- A **tool call** is a provider call ID, a name, and the arguments as the raw string received.
- A **tool result** is the caller's string for one call, flagged when the call failed (D37).

## The answer

- **Usage** is input and output tokens, and, when the server reports them, the total, reasoning
  tokens, and the input read from and written to its prompt cache (D68). svir reports only what
  the server said; estimates are the caller's.
- **Timing** is when the first and last visible tokens arrived, from the start of the response;
  `Completion::tokens_per_second` applies the rule of P7.
- **Finish reason** is `stop`, `tool_calls`, `length`, `content_filter` (D35), `refusal`, when
  the model refused and the text is its refusal (D42), or `schema_mismatch`, when the answer never
  matched the schema asked for (D67). Any other is an error in both modes.
- **Reasoning** carries its source (`reasoning_content`, `reasoning`, `think`, `thinking`,
  `redacted_thinking`, or `encrypted`) and, from the Messages and Responses APIs, a `signature`:
  what the server needs back with it, unchanged (D54, D59). A redacted block has no text, and its
  data as the signature; a Responses reasoning item has its encrypted content as the signature,
  and its `id`. See [Reasoning](reasoning.md).
- A **completion** keeps its text, reasoning, and calls in the order they arrived as `parts`, so
  that a Messages or Responses answer goes back as it came; empty `parts` means reasoning, text,
  calls, the order Chat Completions always has (D51). The events and the completion are in
  [Decoder](decoder.md#events-and-the-completion).

## Decoding options

`Mode` (`Strict` by default, [Strict and lenient](decoder.md#strict-and-lenient)), `Limits`, and
`Think` (`Split` or `Keep`; `Split` by default, D23).
