# Contributing

Thank you for helping. Issues and pull requests can be in English or in Portuguese.

## Build and test

You need [rustup](https://rustup.rs) and a C compiler, which `xcode-select --install` brings to a Mac. The right version
of Rust installs itself on the first command.

```sh
cargo build
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
tests/install.sh
```

These tests never touch your real settings. The ones marked `#[ignore]` install a real background service on macOS:
leave them to the pull request, which runs them on a Mac made for that.

`AGENTS.md` explains how the code is arranged and what we expect of it. It is written for coding agents and is just as
true for people.

## Sign your work

Every commit needs a line that says you may contribute it, as in the
[Developer Certificate of Origin](https://developercertificate.org). `git commit -s` adds it:

```
Signed-off-by: Your Name <you@example.com>
```

Contributions are licensed under the [Apache License 2.0](LICENSE), like the rest of the project.

## Where code may come from

- Do not copy code from projects under the GPL, the AGPL or any other licence that asks for the same licence back, and
  do not have an agent rewrite it for you.
- Code or ideas from a project under MIT, BSD or Apache are welcome: say so in the pull request and add the project to
  `THIRD_PARTY_NOTICES.md`.

## Keep private things private

This repository and its logs are public. Before you paste output or attach a file, take out the names of private
projects, people and companies, full paths, prompts and tokens. Examples use made-up names, such as `/games/one`.

To report a security problem, see [SECURITY.md](SECURITY.md).
