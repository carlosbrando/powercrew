# Powercrew

*[Português](README.pt-BR.md)*

Several coding agents, Unity, Blender and Xcode on one Mac, without running out of memory.

Agents are light. What they start is not: a Unity test run takes 8 GB, a Blender render takes 6 GB, and two agents
asking for both at the same moment freeze the computer. Powercrew stands between them and the machine. It starts what
fits, puts the rest in line, says why something waits, and slows down before macOS has to.

> **Status: phase 1 of 8.** This is the governor. It works next to whatever you use to run agents today. Conversations
> from the phone, several accounts, choosing tests and nightly runs come in later phases.

## What it does

- **Starts only what fits.** It adds up what you use, what is running and what the next job may need. It learns the last
  figure by watching each job.
- **Knows what cannot be shared.** One Unity project, one iPhone, one graphics card, three Editors per licence. Your own
  open Editor counts too.
- **Slows down in time.** When memory runs short it stops starting work, then pauses the least urgent job, and only in
  an emergency ends one and puts it back in line.
- **Never touches what it did not start.** Your Unity window, your browser and your agents are counted and left alone.
- **Always says why.** `powercrew why` answers in one line. A job that can never fit is refused at once.
- **Does not get in the way.** Exit codes, output, Ctrl-C and pipes pass through. If the service stops, running work goes
  on. If powercrew breaks, commands still run.

## Install

macOS 15 or newer on Apple silicon. No `sudo`:

```sh
curl -fsSL https://raw.githubusercontent.com/carlosbrando/powercrew/main/install.sh | sh
```

Everything lives in `~/.powercrew`. It starts by **only observing**: it holds nothing and writes down what it would have
held.

```sh
~/.powercrew/bin/powercrew doctor             # what this computer can take, and what is missing
~/.powercrew/bin/powercrew selftest           # tries everything with tiny processes that pretend to be large
~/.powercrew/bin/powercrew watch --summary    # what happened in the last 24 hours
```

Use this full path until you have run `connect shell`, below, and opened a new window. From then on `powercrew` is enough.

## Turn it on

One step at a time. Each has a way back.

| Step | Command | Back |
|---|---|---|
| Heavy work waits for its turn | `powercrew mode queue` | `powercrew mode observe` |
| It may also pause and end its own jobs | `powercrew mode full` | `powercrew mode queue` |
| Unity, Blender, Xcode, .NET, Cargo and Swift ask by themselves | `powercrew connect shell` | `powercrew disconnect shell` |
| Heavy commands of Claude Code wait in the background | `powercrew connect claude` | `powercrew disconnect claude` |
| `claude` and `codex` do not open when memory is short | `powercrew connect agents` | `powercrew disconnect agents` |

`connect shell` covers zsh, bash and fish, and makes `powercrew` itself findable there. `connect claude` turns it on too,
because that is where the commands wait. Your permission rules and your aliases keep working. Close and reopen your
terminals and agents after either of them.

`powercrew off` lets everything go at once, and `powercrew uninstall` puts the computer back as it was.

## Use it

```sh
powercrew run -- unity test --project-path game     # when there is room for it
powercrew run --kind blender -- ./render.sh         # a command it does not know
powercrew run --detach -- dotnet test               # prints a name for `powercrew wait`
powercrew ps                                        # what runs, what waits and why
```

| Exit code | Meaning |
|---|---|
| the command's own | it ran |
| 75 | not now: it did not run, or was ended to free memory; try again later. From `wait --for`: it is not over yet |
| 69 | it will never fit on this computer |
| 130 | somebody ended it, with Ctrl-C or `powercrew stop`; do not repeat it without asking |

## Settings

`~/.powercrew/config.toml`, all optional. The service takes up a change by itself in a few seconds:

```toml
mode = "queue"            # off, observe, queue or full
language = "pt"           # en or pt; the system decides without it
keep_awake = true         # no sleep while plugged in

[limits]
slack = "12GB"            # memory that is never promised; 20% of the RAM without it
disk_floor = "20GB"       # disk that is always left free
agents = 6                # the most agents open at once
capacity = { unity = 3 }  # how many there are of each thing

[kinds.unity]
memory = "10GB"           # the first guess, before it learns
```

A project can teach its own commands in a `powercrew.toml`:

```toml
[kinds.bake]
commands = ["tools/bake"]
memory = "5GB"
needs = ["gpu"]
repeatable = true         # it may be ended and run again
```

`powercrew run -- tools/bake` then knows what it needs. Claude Code sends a command written with a path, such as this one,
through Powercrew by itself in the modes where it does not ask about commands. A plain name, such as `make`, only waits
with `powercrew run --` in front.

## Privacy

There is no account, no network port and no telemetry. Commands talk to the service through a socket that only your user
can open. The database keeps the kind of work and its figures; arguments, paths and project names are never written down.
It never reads the credentials of any agent.

## More

- [How it works](docs/design.md)
- [Contributing](CONTRIBUTING.md) and [security](SECURITY.md)
- [Apache-2.0](LICENSE), with [third-party notices](THIRD_PARTY_NOTICES.md)
