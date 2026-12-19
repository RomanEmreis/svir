# Documentation

Where each kind of documentation lives, and how doc comments and the documents in `docs/` are
written.

## Where it lives

| Reader | What | Where |
| --- | --- | --- |
| Someone deciding whether to use svir | What it is, a first example, links | `README.md`, which crates.io shows as well |
| Someone using svir | Every public item, with examples; the feature flags | Doc comments, published on [docs.rs](https://docs.rs/svir/latest/svir/) |
| Someone learning svir | Guides by topic, and the Agent Skill for coding agents | The [guide](https://romanemreis.github.io/svir-docs/docs/intro), a repository of its own, updated for each release |
| Someone running an example | One short program per way of using svir | `examples/`, listed in `README.md` |
| Someone upgrading | What changed, by version | `CHANGELOG.md` |
| Someone working on svir | How we work, and why the code is the way it is | `docs/`, starting at [its README](../README.md) |

Each fact lives in one place, and the others link to it. A catalog, such as the feature flags or
the error kinds, belongs to the doc comments, where it is kept next to the code. A new example is
added to the table in `README.md`. A change to the public API, to an error kind, or to a default
is reflected in the guide and the Agent Skill at the next release.

## Doc comments

Doc comments are written for the person using the API: clean and clear, not merely short.

- The first line is one sentence saying what the item does. A function's is in the third
  person: "Creates ...", "Sets ...", "Returns ...". A type's says what it is: "A client for
  one model server."
- Then the behavior as the user sees it: defaults, what happens on failure (the error kind
  returned), how the item interacts with its neighbors, and which wire APIs it applies to when
  not all of them.
- Every public item explains itself. A link to a sibling can add detail, never replace the
  text.
- Configuration methods get an example: the builder methods of `ClientBuilder`, `Request`,
  `Message`, the attachments, the encoders and decoders, the layers, and the scripted server.
  Examples compile (`no_run` where they would reach a server), carry no unused names, and
  assert the result where that is cheap. An existing example is not removed.
- Enumerable things are lists: the variants of an enum, the reserved headers, the parameters of
  a constructor.
- `# Errors` and `# Panics` state the condition in the user's terms: what was passed, and the
  error kind the user gets.
- A "why" stays when it changes how the API is used, such as why a call cut off by the output
  limit is never run. Why the implementation is the way it is, rejected alternatives, and
  decision IDs go to a code comment or to [`docs/design/`](../design/README.md): a reader on
  docs.rs cannot look up `D27`.

The characters allowed in docs are those of [Code style](code-style.md#characters).

## Markdown documents

The documents in `docs/` follow the same rules: dry, specific, one topic per file, and a link
rather than a second copy. svir is described on its own terms: the facts, and the reasoning
behind them. Upstream protocol references, such as server docs and API schemas, are fine.

- [Architecture](../architecture.md) maps the code; [Design](../design/README.md) says why it is
  the way it is, one topic per file.
- [Decisions](../decisions.md) is the record: each entry is accepted (`D<n>`), proposed
  (`P<n>`), or open (`O<n>`), and a revision is dated in the entry itself.
- The wire protocol files hold the facts of each API and what servers were observed to do,
  never how svir handles them.

A design file is updated in the same pull request as the code that changes what it describes.
