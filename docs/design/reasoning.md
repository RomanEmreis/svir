# Reasoning

Every carrier of reasoning is read, shown live, and kept in the completion (P5). What goes back
to the server, and to which API, depends on where it came from: a server expects its own field
back, unchanged.

## Chat Completions

Reasoning arrives in three carriers (see [wire-protocol.md](../wire-protocol.md#4-reasoning)):
`reasoning_content`, `reasoning`, and `<think>...</think>` inside `content`. The decoder emits all
of them as live `Reasoning` events tagged with their source and also keeps them in the
completion. The same text under both keys in one delta is one piece, under `reasoning_content`
(D43).

It goes back only when the request asks, with `send_reasoning`, under the key it arrived with.
Splitting `<think>` is on by default, and reasoning split out of the tags is never sent back
(D23).

## Messages

Reasoning is thinking blocks, each with a signature, and redacted blocks with encrypted data. A
thinking block's text is a live `Reasoning` event, empty when the server hides it; a redacted
block shows nothing. Both always go back to the Messages API, as they came, whatever
`send_reasoning` says; neither goes to Chat Completions, and no other carrier goes to the
Messages API (D54).

## Responses

Reasoning is reasoning items: the reasoning itself encrypted, a summary when one was asked for,
which svir does not do (D60), or the reasoning's text on a server that returns it in the clear.
The summary or the text is a live `Reasoning` event; the hosted API's reasoning, with no summary,
shows nothing live. Each item always goes back to the Responses API, with its ID and its
encrypted content, whatever `send_reasoning` says, and goes nowhere else; no other carrier goes to
the Responses API (D59).

## Splitting `<think>`

Splitting `<think>` is a streaming problem: a marker can be cut by a chunk boundary, so a
possible partial marker at the end of a chunk is held back until the next chunk decides it. At the
end of the stream a held-back tail that never completed a marker is plain text. The held-back
length is measured in bytes on character boundaries, so multi-byte text is never split.
