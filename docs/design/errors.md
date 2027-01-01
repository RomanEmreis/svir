# Errors

Every failure is one `Error` type with a typed kind, a `retryable` flag, and an optional retry
delay (D12). svir classifies; retrying is the caller's decision, or the opt-in `Retry` layer's
(D16).

## The kinds

| Kind | Retryable | Raised for |
| --- | --- | --- |
| `Transport` | yes | Connection failure; HTTP 409, 500, 502, 503, 529 |
| `Timeout` | yes | Client timeout; HTTP 408, 504 |
| `RateLimited` | yes | HTTP 429 |
| `TruncatedStream` | yes | Stream ended before a finish reason and `[DONE]` |
| `Authentication` | no | HTTP 401, 403 |
| `ContextOverflow` | no | An overflow told by its code, type, or message, on 400/413/422 or inside the stream (D30); or local admission failed |
| `ContentFilter` | no | The server's content filter blocked the prompt: `error.code` of `content_filter` on 400/413/422 (D36) |
| `Protocol` | no | Malformed or inconsistent stream |
| `Server` | no | The server reported a failure inside the stream (D29) |
| `Unsupported` | no | A feature the adapter cannot represent; a success that is not `text/event-stream`; any other status, redirects included |
| `ResponseLimit` | no | A byte, event, or tool-call limit was reached |
| `Attachment` | no | An attachment could not be sent: its file could not be read, is not a regular file, or changed after the body was built, the client does not read file paths (D73), a text file is not UTF-8 or not the escaped length it declares, or an image has no media type (P13). `part()` says which attachment (D63) |
| `Config` | no | The client configuration is invalid: the URL (P4), the source of the API key (D17), or a header (D38) |

The kinds and what they mean are a public contract, serde form included (D22).

## What an error carries

`retry-after-ms` is honored, and else `Retry-After`, in seconds or as an HTTP date counted from
the response's `Date` (D62, D64), capped at 30 seconds. A server's `x-should-retry` decides
`is_retryable()` over the kind's verdict, and leaves the kind as it is (D64). Error values never
contain credentials, request URLs, or headers. The server's own message is available through
`error.server_message()`, cut to 4 KiB, and kept out of `Debug` and `Display` (D19).

Everything else a caller or a layer needs is on the error: `kind()`, `is_retryable()`,
`is_unsent()` for a request that never reached the server, `retry_after()`, `status()` for a
response that was not a success (D33), `request_id()`, the provider's ID of the response, shown
in `Display` and `Debug` (D65), `detail()`, `part()` for an attachment, its message and part in
the request (D63), and the chained `source()`.
