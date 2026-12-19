# Pull requests

How a change goes from a branch to `main`: before you start, the branch, the title and the
description, the design record, and the changelog. Cutting a release is in
[Development](development.md#releases).

## Before you start

- All changes go through a pull request. Keep it focused and reasonably small, and say why the
  change is needed, not just what changed. Draft pull requests are fine for early feedback.
- svir is the wire protocol between an application and a model server, with opt-in layers and
  tool sets on top. An agent loop, session history, storage, and MCP belong to the application
  ([Architecture](../architecture.md#boundaries)): a change that adds one of them is out of
  scope, however well it is done.
- A feature or a breaking change starts as an issue or a discussion. A breaking change explains
  its motivation and its impact; migration guidance is highly appreciated. The public API
  includes the serde form of public types and the error kinds.
- The dependency tree is small on purpose: a new dependency is discussed before it is added.
- An open question (`O<n>` in [decisions.md](../decisions.md#open)) is settled in an issue
  before the code that depends on it.

The project is maintained by a small team, often one person, so a review can take a few days.

## Branches

A branch is named after the kind of change and what it does, in kebab case: `feature/...` for
code, `docs/...` for documentation alone, as in `feature/attachment-errors` and
`docs/anthropic-live-hosted`.

## The title

Pull requests are squash-merged, so the title becomes the commit message on `main`. It names the
release the change ships in, or the kind of change, and the main change in one clause:

```
0.2.2: an attachment error says which case, and which attachment (D63)
doc: the hosted Messages API passes the live run
```

- `X.Y.Z:` marks a change that ships in that release; `fix:`, `doc:`, `chore:` and the like a
  change of another kind.
- Decision IDs in parentheses are fine. The rest, secondary changes included, goes in the body.

## The description

Fill in the [template](../../.github/PULL_REQUEST_TEMPLATE.md); its comments say what goes where.
Dry and to the point, and proportional to the diff: a small change gets a short description.

- **Summary**: `Closes #N` when there is an issue, then what changed and why, in a few
  sentences, one per change. Cite decisions rather than retelling them.
- **Type** and **Checklist**: every checkbox stays, ticked or not. A note under a box only where
  it needs one: what breaks, what was not run.
- **Servers**: which model servers the change was run against, if any. "None" is a fine answer
  for a change the default test run covers.
- **Notes for reviewers**: short bullets, one line each where possible: non-obvious choices,
  intentional omissions, what needs a closer look. Not the summary or the checklist again.

## The design record

[`docs/`](../README.md) is the design record, and it is kept true:

- Accepted decisions (`D<n>` in [decisions.md](../decisions.md)) are binding. A pull request
  that changes one says so, and records the change there. Proposed decisions (`P<n>`) are the
  working default.
- A change to behavior that `docs/` describes updates `docs/` in the same pull request.
- What a server was observed to do goes into the wire protocol file of its API,
  [Chat Completions](../wire-protocol.md), [Responses](../wire-protocol-responses.md), or
  [Messages](../wire-protocol-anthropic.md), as a fact, with the server and its version named.

## The changelog

A change a user of the crate can notice gets an entry in `CHANGELOG.md`, in the same pull
request, under the version it will ship in. The file follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), with the sections `Added`, `Changed`,
`Fixed`, and `Security`. An entry names the API, the behavior, or the default that changed, as
the user sees it, and the decision behind it.
