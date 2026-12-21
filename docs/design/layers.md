# Layers

A layer wraps `Request -> Result<EventStream, Error>`, above the adapter, so it is independent of
the wire API (D15). The first layer added is the outermost. A layer can act on the call (retry,
time to headers, logging) and on the returned stream (first-token and idle timeouts, usage
metrics).

A layer is `svir::layer::Layer`: one `async fn call(&self, request, next)`, where
`next.run(request)` is the rest of the stack. `.wrap(|request, next| async move { .. })` makes
one from a closure. The client keeps its layers as trait objects, so its type is `Client<B>`
whatever they are (D28); a client without layers pays nothing for them.

A layer cannot change the type of the stream, so it shapes the stream through `EventStream`'s own
methods: `first_token_by`, `complete_by`, `idle_timeout`, and `inspect`, which watches every item
as it is returned.

## Built-in layers

| Layer | Behavior |
| --- | --- |
| `Retry::connect(n)` | Retries a call whose request never reached the server (`error.is_unsent()`) |
| `Retry::transient(n)` | Also retries what `error.is_retryable()` says may pass, the server's `x-should-retry` included, with backoff, honoring `retry-after-ms` and `Retry-After`; its own backoff is shortened by up to a quarter at random, unless `.jitter(false)` (D64) |
| `Timeout::first_token(d)` | Fails with `Timeout` if nothing of the answer (text, reasoning, a piece of a tool call) arrives within `d` of the call |
| `Timeout::idle(d)` | Fails with `Timeout` if the server is silent for `d` |
| `Timeout::total(d)` | Fails with `Timeout` if the answer is not complete within `d` of the call |
| `Trace` | Reports each call through `tracing` (feature `tracing`): model, timings, request ID, finish, token counts, failures; never text or the server's messages |

A retry covers a call that failed before the response started; nothing is retried inside the
stream (D16). `client.send()` and `client.list_models()` do not pass through layers.
