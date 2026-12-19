# Developing svir

These documents are for people working on svir itself: how we work, and why the code is the way
it is. To use svir, start with the [guide](https://romanemreis.github.io/svir-docs/docs/intro),
the [API docs](https://docs.rs/svir/latest/svir/), and the [examples](../examples).

## Contributing

- [Development](contributing/development.md): the toolchain, the features, the build, lint and
  test commands, what CI runs, releases.
- [Testing](contributing/testing.md): the conformance suite, where tests go, the scripted server,
  the serde contract, live runs.
- [Pull requests](contributing/pull-requests.md): scope, branches, titles, the description, the
  design record, the changelog.
- [Code style](contributing/code-style.md): lints, Rust rules, the request path, constants,
  credentials, characters.
- [Documentation](contributing/documentation.md): where each kind of documentation lives, doc
  comments, these documents.

## Design

- [Architecture](architecture.md): what svir is, its boundaries, the path of a request, where
  things live.
- [Design](design/README.md): the principles, and one file per topic: [the API](design/api.md),
  [types](design/types.md), [encoder](design/encoder.md), [decoder](design/decoder.md),
  [reasoning](design/reasoning.md), [transport](design/transport.md),
  [errors](design/errors.md), [layers](design/layers.md), [tools](design/tools.md),
  [security](design/security.md).
- [Decisions](decisions.md): the record of accepted (`D<n>`), proposed (`P<n>`), and open
  (`O<n>`) decisions.
- The wire protocols, as facts and observed server behavior:
  [Chat Completions](wire-protocol.md), [OpenAI Responses](wire-protocol-responses.md),
  [Anthropic Messages](wire-protocol-anthropic.md).
- [Roadmap](roadmap.md): what is done, and what comes next.
- [Conformance suite](../tests/conformance/README.md): behavior vectors as data, and their
  format.
