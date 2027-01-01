# Testing

Where tests go, how the conformance suite works, and how svir is run against a real model
server. The commands are in [Development](development.md#commands).

## The default run

The default test run is deterministic and needs no model, network, or credentials: recorded SSE
fixtures, and a scripted model server on loopback. Tests that call a real model are opt-in, and
live in `tests/live.rs`.

## Conformance first

Behavior is pinned by conformance vectors: data in `tests/conformance/`, not Rust tests,
independent of svir's API and written before the code they cover. The format, and what each
directory covers, is in [its README](../../tests/conformance/README.md).

- Case files stay ASCII: non-ASCII text uses JSON `\u` escapes, invalid bytes use
  `{"hex": ...}`. `.gitattributes` keeps every file at LF, since fixtures are compared byte for
  byte.
- A case whose expectations depend on an open decision names it in `open`, and fails as pending
  rather than as a failure.
- A unit test is for what data cannot express: tokens per second, which needs a clock (P7), the
  internals of a module, and the types' own invariants.

## Where tests go

Unit tests are inline, in a `#[cfg(test)] mod tests` at the end of the file they test. The rest
live in `tests/`, one file per area:

| File | Runs |
| --- | --- |
| `conformance_decoder.rs` | The decoder cases of all three wire APIs |
| `conformance_encoder.rs` | The encoder cases of all three wire APIs (`client`) |
| `conformance_transport.rs` | The transport cases of all three wire APIs, against `svir::testing::MockServer` (`testing`) |
| `serde_contract.rs` | The serde form of the public types, against the conformance notation |
| `custom_backend.rs` | A client on an HTTP backend of the caller's own |
| `body_stream.rs` | A request body read from files larger than a block |
| `model_listing.rs` | The limits of a model listing, against `Scripted` (`testing`) |
| `layers.rs` | The layers, against `svir::testing::Scripted` (`testing`) |
| `lean_retry.rs` | What a client leaves out for a model that refuses it: overlapping calls, and the mark on the streams (`testing`) |
| `tool_loop.rs` | The loop that feeds tool results back (`testing`) |
| `testing.rs` | `svir::testing` itself: each `Answer` read back by its client, on both players (`testing`) |
| `live.rs` | A real model server; every test is `#[ignore]`d |
| `common/` | What the runners share: loading cases, the request notation, the suite's replies as `svir::testing` replies |

A test is named after what it shows, as a sentence: `a_base_url_is_normalized`,
`only_a_whole_answer_parses`.

## The scripted server

The transport cases run on `svir::testing::MockServer`, the scripted model server callers use in
their own tests, and the layers and the tool loop on its socketless twin, `Scripted` (D14, P22).
The suite exercises what callers get, so those tests need `--features testing`.

## The serde contract

The serde form of every public data type is part of the public API (D22), pinned in
`tests/serde_contract.rs` against the conformance notation. A change to it is a breaking change.

## Live tests

`tests/live.rs` runs against a real model server and is never part of the default run or of CI.
Each test asks for something only a working round trip can produce, since a model's words are not
deterministic, and checks for that.

```sh
SVIR_MODEL=<model> cargo test --test live -- --ignored --test-threads=1
```

- `SVIR_MODEL` is the model; it has to call tools and see images.
- `SVIR_URL` is the server, `http://127.0.0.1:1234` unless set.
- `SVIR_API=anthropic` speaks the Messages API to it, and `SVIR_API=responses` the OpenAI
  Responses API, instead of Chat Completions.
- `SVIR_API_KEY`, when set, is the API key.

One test runs at a time: a local server answers one request at a time anyway. What a run finds
about a server is recorded in the wire protocol file of its API, as a fact with the server and
its version named; see [Pull requests](pull-requests.md#the-design-record).
