# For coding agents

Powercrew runs several coding agents and heavy game tools on one Mac without running out of memory. A background service
decides who may start. `powercrew run -- <command>` waits for a turn, runs the command and returns its exit code.

## Layout

- `crates/core`: the rules, as pure functions. No clock, no disk, no system calls. Time and readings come in as
  arguments, so every rule can be tested and simulated.
- `crates/host`: reads the machine and sends signals. `macos.rs` and `linux.rs` offer the same functions.
- `crates/powercrew`: the one program, which is the command, the service, the shims and the hook.
- `crates/core/src/crew` and `crates/powercrew/src/crew`: the crew, which carries out requests from the phone with agents.
  It is being built behind the cargo feature `crew`, which is off. See below.
- `examples/`: projects that show how to write a `powercrew.toml`. The tests read them.
- `install.sh` and `.github/`: how it reaches people. `tests/` has the tests of the shell scripts.

Everything the program keeps is in one folder, `~/.powercrew` (`POWERCREW_HOME` overrides it). See `paths.rs`. Only the
clones and the working folders of the crew are elsewhere, in `~/Powercrew` or where the settings say, so that agents can
be kept out of `~/.powercrew`.

## Check your work

On Linux and on macOS:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
tests/install.sh
shellcheck install.sh tests/*.sh .github/scripts/*.sh
```

On Linux, also type-check the macOS code. It cannot be linked or run there, so `true` takes the place of the C compiler
that SQLite would need:

```sh
rustup target add aarch64-apple-darwin
CC_aarch64_apple_darwin=true AR_aarch64_apple_darwin=true CARGO_TARGET_DIR=target/mac \
    cargo clippy --workspace --all-targets --target aarch64-apple-darwin -- -D warnings
```

Everything has to pass twice, without the crew and with it: add `--features crew` to `cargo clippy` and `cargo test`. A
part of the crew that is not written yet has `#![expect(clippy::todo, unused_variables, …)]` at the top of its file. When
the last `todo!()` is gone, the compiler asks you to remove that line.

`cargo test --workspace -- --ignored` installs a real LaunchAgent. Leave it to CI.

## House rules

- Small, clear functions with plain names. Comments only for a why that is not obvious. No dead code, no TODO.
- `libc` for system calls, never `libproc` or `nix`. Every `unsafe` block has a `// SAFETY:` comment.
- A new dependency needs a good reason, and a licence that `deny.toml` allows.
- Everything said to people goes through `lang.pick("english", "português")` in `text.rs`: short, concrete sentences
  that somebody who does not program understands. Command names and settings stay in English.
- Never print, log or store command arguments, prompts, account names, tokens or full project paths. There is one
  exception: `crew.db` and the files of the crew keep what the owner asked for, the names that the owner gave to the
  accounts, and the folders of the projects. They are closed to other users and to agents, and nothing in them is logged.
- A mistake in the settings, or a service that is away, must never keep somebody from working.
- Only signal processes that were started through Powercrew, and check that the number was not reused.

## Tests

- Test real behaviour in temporary folders, with fake programs where a system tool is needed.
- No test touches the real home, the real LaunchAgents folder, the network or the settings of the user. Functions take
  folders and programs as arguments. Each test works next to all the others.
- The commands that change something refuse to run as root, unless `POWERCREW_PRETEND` is set. A test that starts one
  sets it, because in a container the tests themselves often run as root.
- Never fill the memory of the computer on purpose.

## This repository is public

Nothing about a private project may enter it: no names of private games, people or companies, no email addresses, no
real paths, no recordings of somebody's computer. Examples use made-up names, such as `/games/one`. No file names an
AI model. CI looks for private words in files and in every new commit, and says where they are without repeating them.
The words come from the secret `FORBIDDEN_WORDS` of the repository, one per line. Without it, nothing is looked for.

## Releases

To release, change `version` in the root `Cargo.toml` (three numbers, such as `0.2.0`), run `cargo check` so that
`Cargo.lock` follows, and merge both into `main`. The workflow does the rest. The versions and checksums of the tools
that CI downloads are in `.github/scripts/tools.sh`, and are updated by hand.

The oldest macOS that Powercrew works on is the oldest one that GitHub has a runner for, because a promise that is not
tested does not hold. It is in `install.sh` (`OLDEST_MACOS`), in both workflows and in the README files. Change all of
them together. GitHub takes `macos-15` away in November 2027.
