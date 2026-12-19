# Contributing

Thanks for your interest in contributing!
All kinds of contributions are welcome - ideas, bug reports, documentation fixes,
and code improvements.

This project is currently maintained by a small team (often just one person),
so please keep that in mind when interacting or proposing changes.

## [Code of Conduct](CODE_OF_CONDUCT.md)

Everyone taking part in the project follows the Code of Conduct: be kind, constructive, and
respectful.

## What svir is, and is not

svir is the wire protocol between an application and a model server, with opt-in layers and
tool sets on top. It is not an agent framework: an agent loop, session history, storage, and MCP
belong to the application. A change that adds one of them is out of scope, however well it is
done. The boundaries, and the reasons for them, are in
[docs/architecture.md](docs/architecture.md#boundaries).

## Issues

- Check whether a similar issue already exists.
- A bug report includes clear steps to reproduce, where they apply.
- A feature request describes the problem it solves.
- When unsure, open a discussion first.
- A security issue is reported privately, as [SECURITY.md](SECURITY.md) describes, never in a
  public issue.

When svir misreads a model server, the most useful report is what the server sent: the output of
`cargo run --example relay`, or of `curl -N` with the same request, with anything private
removed. Name the server and its version.

## [Pull Requests](docs/contributing/pull-requests.md)

All changes go through a pull request. Keep it focused and reasonably small, add tests where it
makes sense, and say *why* the change is needed, not just *what* changed. A feature or a breaking
change starts as an issue or a discussion. Draft pull requests are totally fine if you want early
feedback.

[Pull requests](docs/contributing/pull-requests.md) covers branches, the title and the
description, the design record, and the changelog.

## Working on svir

- [Development](docs/contributing/development.md): the toolchain, the features, the build, lint
  and test commands, what CI runs, releases.
- [Testing](docs/contributing/testing.md): the conformance suite, where tests go, the scripted
  server, live runs.
- [Code style](docs/contributing/code-style.md): lints, Rust rules, the request path, constants,
  credentials, characters.
- [Documentation](docs/contributing/documentation.md): where each kind of documentation lives,
  and how doc comments are written.
- [Architecture](docs/architecture.md), [Design](docs/design/README.md), and
  [Decisions](docs/decisions.md): where the code lives, why it is the way it is, and the record
  of what was decided.

## License

svir is licensed under MIT OR Apache-2.0. Unless you explicitly state otherwise, any
contribution you submit is dual licensed the same way, without additional terms.

Thank you for helping make this project better!
