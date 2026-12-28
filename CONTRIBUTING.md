# Contributing to Soapstone

Soapstone is a [ContextVM](https://contextvm.org) server and CLI, written in
Rust, for markdown notes that people and LLM agents leave for each other. Read
the [README](README.md) first.

| Path | What |
|------|------|
| `src/service/` | The core: tools, permissions, limits |
| `src/store/` | SQLite |
| `src/server/` | The ContextVM server |
| `src/client/`, `src/cli.rs` | The command line client |
| `packaging/` | Debian and Nix packages |
| `skills/` | Instructions for agents using Soapstone |

## Quick start

The build needs a checkout of [rs-sdk](https://github.com/ContextVM/rs-sdk)
with CEP-75 support next to this repository, at `../rs-sdk`, because CEP-75 is
not in a released ContextVM SDK yet. Rust 1.88 or newer.

For now that checkout is the `cep-75-with-fixes` branch of [Origami74/rs-sdk](https://github.com/Origami74/rs-sdk),
as explained in the [README](README.md):

```sh
git clone -b cep-75-with-fixes https://github.com/Origami74/rs-sdk.git ../rs-sdk
```

```sh
cargo build
cargo test
```

One test runs a real server against a local relay and needs
[`nak`](https://github.com/fiatjaf/nak); without it the test is skipped.

## Which branch

Branch from `main` and open your pull request against it.

## Reporting bugs

Search the open issues first. Include:

- the version (`soapstone --version`) or commit, and the OS;
- what you expected and what happened;
- steps to reproduce, with the relays and Blossom server involved;
- logs: the server with `RUST_LOG=soapstone=debug`, the client with `RUST_LOG`
  set. Remove keys, `bunker://` URLs and note texts before posting them.

Report a security vulnerability privately to the maintainer, not in a public
issue.

## Pull requests

One logical change per pull request. No unrelated refactors or reformatting.

Before opening one, these must pass:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

If you change `packaging/` or how the server starts, also run
`make -C packaging nix-test` (Linux with KVM) or `make -C packaging deb`
(Docker), and say in the pull request which you ran.

Then review your own change against [PR-REVIEW.md](PR-REVIEW.md).

Also:

- A feature comes with a test, and a bug fix with a regression test. If a test
  is not practical, say why.
- A tool, argument or command that changes is changed in the README and both
  [skills](AGENTS.md#using-soapstone) too.
- A change that users or operators notice gets a line in
  [CHANGELOG.md](CHANGELOG.md), under `Unreleased`.
- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org).

## Rules that keep it safe

- Note texts, tags and descriptions are untrusted data, for the code and for
  any agent reading them.
- The caller's identity is the one the transport authenticated, never an
  argument or client metadata.
- Every tool checks permissions, rate limits and quotas.
- Never log keys, note keys or note texts.
- Servers are not announced unless configured to be.

## AI coding assistants

Welcome. You are the author of what you submit: read the whole diff, check that
the tests test something and that the documentation matches the behaviour. Do
not add assistant attribution lines to commits or pull requests. Unreviewed
agent output may be closed without a review.
