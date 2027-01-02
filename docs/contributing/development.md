# Development

How to build, lint and test svir, what CI runs, and how a release is published.

## Toolchain

svir builds on stable Rust, edition 2024. The minimum supported version is the `rust-version` of
`Cargo.toml`, currently 1.85 (P1), and CI checks the crate on it.

The repository is one crate, `svir`: the library in `src/`, its tests in `tests/`, and one short
program per way of using it in `examples/`. Where each piece lives is in
[Architecture](../architecture.md#where-things-live).

## Features

The default build is the codec and the client over plain HTTP. HTTPS, tool schemas derived from
types, tracing, and the scripted server for tests are opt-in. The features, and what each
enables, are listed in the [crate documentation](https://docs.rs/svir/latest/svir/#feature-flags)
(`src/lib.rs`); `Cargo.toml` says what each pulls in.

- A wire API is always compiled in. It gets a feature only when it brings dependencies of its
  own, from its first release (D56).
- The HTTP transport and file attachments sit behind `client`, HTTPS in that transport behind
  `tls-ring` or `tls-aws-lc`, neither on by default (D34).
- An example or a test that needs a feature says so with `required-features` in `Cargo.toml`, so
  every feature set still builds with `--all-targets`.
- A new feature set gets its own Clippy and test rows in CI.

## Commands

```sh
# Build, with the default features: the client over plain HTTP
cargo build

# Format
cargo fmt

# Lint; warnings are errors. One run per shape the crate is built in
cargo clippy --all-targets -- -D warnings
cargo clippy --no-default-features --all-targets -- -D warnings
cargo clippy --features tls-ring --all-targets -- -D warnings
cargo clippy --features tls-aws-lc --all-targets -- -D warnings
cargo clippy --features testing --all-targets -- -D warnings
cargo clippy --all-features --all-targets -- -D warnings

# Test; the transport cases, the layers, and the tool loop need `testing`
cargo test
cargo test --features testing
cargo test --all-features

# Run one test file, or the tests whose names contain a word
cargo test --features testing --test conformance_transport
cargo test --all-features -- base_url

# Build the docs, as docs.rs does and with the default features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps
```

All of them pass before a change is handed in. With a model server at hand, the live tests run
too; see [Testing](testing.md#live-tests).

## What CI runs

The `CI` workflow (`.github/workflows/rust.yml`) runs on every pull request to `main`, with
`--locked`:

- `cargo fmt --check`.
- Clippy with `-D warnings` in every shape above: the default features, the codec alone
  (`--no-default-features`), `tls-ring`, `tls-aws-lc`, `testing`, and all features.
- `cargo check` on the MSRV, with all features and with the codec alone.
- `cargo doc` with `-D warnings`: with all features, as docs.rs builds it, with the default
  ones, and of the codec alone. An intra-doc link to an item behind a feature breaks only where
  that feature is off.
- The tests with the default features, `testing`, all features, the codec alone, `tls-ring`,
  and `tls-aws-lc`; Clippy and the tests with all features on macOS and Windows as well.
- `cargo package`, which builds the crate from the package that would be published.
- `cargo audit`. The `Audit` workflow (`.github/workflows/audit.yml`) runs it every Monday as well,
  since an advisory can come out when nothing here changes, and opens an issue for each new one.

No job needs a model server: the suite runs on recorded fixtures and the scripted server.

Every action in `.github/workflows/` is pinned to a full commit SHA, with its version in a
comment: a tag or a branch can be moved to other code, a commit cannot. Dependabot
(`.github/dependabot.yml`) opens one pull request a month with the updates. To update one by
hand, change the SHA and the comment together, and check that the SHA is the commit of that
version in the action's own repository.

## Releases

A release is cut by a maintainer, from `main`:

1. A pull request titled `X.Y.Z: ...` sets `version` in `Cargo.toml`, the `latest` badge and the
   `svir = "X.Y.Z"` line in `README.md`, which crates.io shows, and the `## X.Y.Z` section of
   `CHANGELOG.md`.
2. Once it is merged, a GitHub release named `vX.Y.Z` is published with the tag `X.Y.Z`, with no
   prefix, and [notes](#release-notes) of its own.
3. The `Release` workflow (`.github/workflows/release.yml`) checks that the tag, the manifest,
   and the changelog agree, runs the tests with all features, and builds the crate from its
   package. A second job then publishes it to crates.io.

No stored crates.io token is used. The second job gets a short-lived one through
[trusted publishing](https://crates.io/docs/trusted-publishing), which crates.io gives only to
the workflow `release.yml` in the environment `release`: a change to either name is made in the
settings of the crate on crates.io as well. That job runs no code of the dependencies.

The [guide and the Agent Skill](documentation.md#where-it-lives) live in a repository of their
own and are updated for each release.

## Release notes

The notes of a GitHub release are short, about one screen: they say what changed and point to
the changelog and the decisions for the rest.

- One sentence on what the release adds or fixes, and one on compatibility with the release
  before it, the MSRV included.
- The `[dependencies]` line, in a `toml` block.
- `Added`, `Changed`, `Fixed`, and `Security`, as in the changelog: a short paragraph for each
  new feature, with an example of a few lines only for a main new API, and one line for each
  change, fix, or advisory. Decision IDs in parentheses.
- `Upgrading`, only for a release that breaks something: one line for each step.
- One line on the model servers the release was run against, if any.
- A `Details:` line: the changelog, the decisions, the API docs, and the full diff.

The reasoning behind a decision, every case of a behavior, lists of pull requests and issues,
and dependency updates other than a security fix stay out. The notes of
[v0.2.2](https://github.com/RomanEmreis/svir/releases/tag/0.2.2) are an example.
