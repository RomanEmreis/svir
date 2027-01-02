# Transport

The transport sits behind the `client` feature, so the codec can be used with any HTTP client
(P2, D14). Each wire API has an adapter under the one `Client` type (D13): `Client::openai(url)`
for Chat Completions, `Client::openai_responses(url)` for the Responses API (D57), and
`Client::anthropic()` for the Messages API at `https://api.anthropic.com`, or elsewhere with
`.base_url(url)` (D50). The adapter posts the encoded body, adds `Authorization: Bearer` when a
key is configured (D17), and `anthropic-version: 2026-10-21` for the Messages API, maps HTTP
status codes to error kinds, and requires a `text/event-stream` response before decoding. Layers
wrap the adapter (D15).

## The HTTP seam

The HTTP itself is hyper, behind a seam (D25). `svir::http::Backend` is a trait with one method:
send an `HttpRequest` (method, URL, headers, and a body of known length as a `BodyStream`) and
return an `HttpResponse` (status, headers, and the body as a byte stream) once the headers have
arrived. The built-in backend, `Hyper`, is a pooled hyper client, with rustls when the
`tls-ring` or `tls-aws-lc` feature is on; `.http(backend)` replaces it for a proxy, client
certificates, or other roots. Such a backend brings its own TLS, so an `https` URL needs no TLS
feature with it (D25, D34). Everything else sits above the seam and holds for any backend: the
other URL checks, the idle timeout, status mapping, compatibility learning, and decoding.

The seam is static (D27). The response body is the backend's associated `Body` type, `send`
returns `impl Future`, and the client is generic over the backend: `Client<B = Hyper>`, which
everyone on the built-in backend writes as `Client`. Nothing between a request and its answer is
boxed or dispatched dynamically; the streams (`EventStream`, `RawStream`, `HyperBody`,
`BodyStream`) are state machines written by hand. The one allocation is the idle timer.

## Defaults

Defaults (P4): no redirects, no retries of a request that reached the server, no environment proxy
discovery; connecting, from finding the address to the end of the TLS handshake, takes at most 10
seconds; the server may send nothing for at most 5 minutes, before the headers and between pieces of
the body. First-token and total limits are `Timeout` layers, so a long generation is not cut off by
a request-wide default. Plain HTTP only on loopback unless `.allow_http()` says otherwise.

Every request carries the headers svir writes (`content-type` and `accept` on a POST,
`authorization` with an API key, `anthropic-version` to the Messages API) and those the caller
added with `.header(name, value)`, which cannot replace svir's own (D38).

The base URL is accepted with or without `/v1` and trailing slashes; one with credentials, a query,
a fragment, or a port that is not one is refused.

## Error responses

An error response's body is read for the server's message, up to 64 KiB, and waited for only
300 ms unless the kind of the error depends on it (400, 413, 422). The message is
`error.message`, `error` when it is a string, `detail` when there is no `error` (D44), or a body
that is not JSON. The credentials the request carried are withheld where it repeats them (D19). How a status maps to a kind is in [Errors](errors.md).

## Streams

`client.stream(request)` returns an `EventStream`: a `Stream` that also has its own `next()`, so
reading it needs no extension trait. It is `Send + 'static`, ends with `Completed` or with an
error, and stops reading the moment either is delivered. `client.complete(request)` collects it.
`client.send(request)` returns the server's bytes unchanged, as a `RawStream`, after status
mapping and compatibility handling, for a proxy that relays them and decodes them on the way past
(D20).

Cancellation is dropping the stream: that closes the connection, including between events that
were already buffered.

## Model listing

Model listing returns what `GET /v1/models` reports, `id` and optional `name`, without filtering
(O10); from the Messages API, every page of it, with `display_name` as the name (D50). Layers do not
cover it, so it has limits of its own, for all its pages together: 5 minutes, 100 pages, and 8 MiB,
or `wire_bytes` when that is less (P23).

## Compatibility

Some fields are widely but not universally supported: `reasoning_effort`, or some of its levels,
and `stream_options`. A server that does not take one may reject the whole request with 400 or 422.
Nothing was generated then, so the request is sent again, giving up one field at a time (D69):

1. as the request set it, but for what its model is known to refuse;
2. without the effort;
3. without `stream_options` too.

The attempt that is answered shows what was refused, the field given up last. It is remembered for
the model, the effort by its level, and left out of later requests from the first attempt. The
memory lives in the handle every clone of the client shares, for as long as it lives, and holds up
to 256 refusals. If no attempt is answered, the first error is reported and nothing is learned. A
400 or 422 that is a context overflow, or a prompt the content filter blocked, is not about those
fields and is reported without another attempt (D26, D36).

`left_out`, on the streams and the completion, says which fields the request set and the client did
not send (D70). `ClientBuilder::lean_retry(false)` turns the attempts off: the rejection is
reported, and nothing is learned (D48). The Messages and Responses APIs have no such retry: their
encoders write only what the request set (D50, D57).

A tool choice and a response format are not optional in this sense: the answer must meet them.
Every attempt keeps them, and so does every later request, and a request that carries
them and no optional field is not retried. A server that does not take them fails the request
(D40).
