# Code style

The rules for Rust code in this repository: lints, the shape of modules and functions, the
request path, constants, credentials, and the characters code and docs are written in. Doc
comments have rules of their own, in [Documentation](documentation.md).

## Formatting and lints

Code is formatted with the default `rustfmt` (`cargo fmt`), and Clippy runs with `-D warnings`:
a warning fails CI. The lints in `Cargo.toml` apply to every target:

- `unsafe_code = "forbid"`: no `unsafe`, anywhere.
- `missing_docs`: every public item has a doc comment.
- `clippy::unwrap_used`: no `unwrap()` outside tests, where `clippy.toml` allows it.
- `clippy::mod_module_files`: a module with submodules is `name.rs` next to a `name/` directory,
  never `name/mod.rs`. The exceptions are `tests/common/mod.rs` and `examples/common/mod.rs`:
  Cargo would build a `common.rs` there as a test or an example of its own, so each allows the
  lint and says why.

## Rust

- **Errors are propagated with `?`**, as an [`Error`](../design/errors.md) of a kind the caller
  can act on, never by panicking.
- **Public data types are `#[non_exhaustive]` and serializable**, and their serde form is a
  public contract (D22), pinned in `tests/serde_contract.rs`. Processors such as `Decoder` are
  neither.
- **Provider wire types stay private** to their adapter module. The shared types describe what
  the caller needs, not the union of every provider's JSON.
- **The decoder does no I/O**; the encoder reads attachment files only while the body streams
  (P2).
- **Inside a function, a blank line separates logical steps**: a group of `let`s, a loop, the
  final expression.

## The request path

Nothing between a request and its answer is boxed or dispatched dynamically (D27): no
`Box<dyn Stream>`, no `Box<dyn Future>`, no `stream::unfold` behind a box. A stream is a named
type with a hand-written `poll_next`, and stays `Unpin`. The exceptions are deliberate and
opt-in: a layer boxes one future per call (D28), and a `Tools` handler is a trait object.

The transport is hyper behind `svir::http::Backend` (D25). A full HTTP client library is not a
dependency. The crypto provider is always passed to rustls explicitly (D34).

## Constants

A literal that means the same thing in two places or more becomes one named constant: a header
name, a media type, a key or value of a wire protocol, a tool name, an error detail. An error
built the same way twice is one function that builds it, and a literal repeated only because of
how a `match` is written is better removed by writing the `match` another way.

- Header names come from the `http` crate (`hyper::header::*`).
- Names in the JSON of a wire API that are used in more than one place come from its `wire.rs`:
  `openai/chat/wire.rs`, `openai/responses/wire.rs`, `anthropic/messages/wire.rs`.
- Not covered: arguments of attributes, which Rust needs as literals; JSON written as data or
  piece by piece (`json!`, schemas, the encoder's fragments); field names in `Debug` output; one
  value that two fields happen to share; and tests, which spell expected values out so that they
  check the constants.

## Credentials

Credentials, request URLs, and the server's own messages stay out of errors' `Debug` and
`Display`, events, and logs (D17, D19, D38). The server's message is reachable only through
`Error::server_message`. See [Security](../design/security.md).

## Characters

Code, comments, documentation, conformance cases, and commit messages use only characters found
on a US keyboard layout. Use the ASCII equivalent instead of a special character:

- `-` or `--` instead of an em dash (`U+2014`); use either sparingly.
- `->` instead of a Unicode arrow (`U+2192`).
- `...` (three periods) instead of an ellipsis (`U+2026`).
- `'` and `"` instead of curly quotes (`U+2018`, `U+2019`, `U+201C`, `U+201D`).
- `Section 3.1` instead of a section sign (`U+00A7`) in RFC references.

Non-ASCII text a test needs is written as an escape: `\u{e9}` in Rust, `\u00e9` in a case file.
