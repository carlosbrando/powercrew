# How it works

```
 claude · codex · you
        │ unity test, blender -b, …
   shim or hook ──► powercrew run ──► the command
                         │ socket
                  powercrew service ──► memory, processes, disk, heat
```

One program does everything. `powercrew run` asks for a turn, starts the command as its own child and stays with it. The
service only counts turns, so replacing or losing it does not touch the work.

The command is the first one of that name in `PATH` that is not ours, as it would be without Powercrew. The path that was
written down by `powercrew connect shell` is only for programs that were started without the `PATH` of a shell. `Blender`
is as good as `blender`, because the disk of a Mac finds the same file.

| Crate | What is in it |
|---|---|
| `crates/core` | The rules. No clock, no files, no system calls, so a test can play a whole night in a millisecond |
| `crates/host` | Reads the computer and signals processes, on macOS and Linux |
| `crates/powercrew` | The program: command line, service, watcher, shims, hook, installer |

## In front of a command

**Shims** have the names of the heavy programs and come first in `PATH`, through the start-up files of zsh, bash and fish.
A shim looks for the real program, asks for a turn when the work is heavy, and steps aside otherwise. What was open before
keeps its old `PATH`, and nothing waits there.

**The hook** sees what Claude Code is about to run. It sends heavy work to the background, where it can wait, and leaves
its text as it is, because the shim of that name does the waiting. So the rules, the aliases and the `PATH` of the owner go
on deciding. A program called by its path has no shim. It gets `powercrew run --` in front, but only in the modes
`bypassPermissions` and `auto`, where nobody is asked about commands, and only when no rule is about that program. Where
there may be a rule that the hook cannot read, it leaves the command alone.

What a project declares in `powercrew.toml` follows the same line. `tools/bake` is a path. A plain name such as `make` may
be an alias or a function of the owner, and with us in front the shell would run another program. So `make ios` waits when
it is started as `powercrew run -- make ios`, and not by itself.

**Patience**: a command that an agent is looking at gives up its wait after 90 seconds, before the agent gives up on it.
One in the background waits for as long as it takes, and so do its steps. The hook tells them apart with a mark for each
heavy command that it sees in the line: an empty file named after the session and a one-way digest of the command. The
question that Claude Code asks comes after the hook and may be answered hours later, so a mark counts for a day. The
command takes it away when it starts. What a script has inside cannot be seen, so a script in the background leaves a mark
for the whole session, which counts for a minute.

## Two meters

**Demand** decides who gets in. It is memory that cannot be thrown away: anonymous without the purgeable part, wired, and
the original size of what is compressed. A job starts when

```
what you use + what is promised to jobs + this job ≤ RAM − slack
```

What a job may need is the largest of its last five runs plus 10%. Before the first run it is a careful guess for its
kind. A run that failed, was cut short or was seen in part, because the service restarted, only teaches when it used more
than was known or guessed: five tests that did not compile must not teach that testing is cheap.

The slack starts at 20% of the RAM, and never below 4 GB. A job that needs more than what is left, and still fits on this
computer, waits until nothing else runs and then has half of the slack too.

**Pressure** only slows things down. It is `kern.memorystatus_level`, the number macOS uses for its own decisions.

| Colour | When | What happens |
|---|---|---|
| Green | 50% or more, and swap is still | Work starts |
| Yellow | below 45%, or swap grows | New work waits |
| Orange | below 40% | Idle and night work is ended. Then the least urgent job is paused, one every 10 seconds |
| Red | below 36% for 5 seconds | The least urgent job is ended and goes back in line |

A computer can stay yellow for hours because of what its owner does. So after 10 minutes yellow only spaces work out: one
job at a time starts, if demand says that it fits. Heat works the same way.

The last job running is never paused: with everybody paused, nobody would ever give memory back. A script that only waits
for somebody in line does not count as running. A paused job goes on after 5 seconds of green or 30 of calm yellow. After
15 minutes it is ended and goes back in line, if doing it again is harmless. Work that cannot be repeated stays paused.

Red ends work that can be repeated first. A job is put back in line twice, and then given up.

## Running again

A job that was ended starts from the beginning, and nobody may take two runs for one. So it only goes back in line when

- its kind says `repeatable`. `cargo run`, `dotnet run` and `swift run` start a program of the project, about which
  nothing is known, and are never repeated, unless they have a kind of their own that says so;
- its input is the keyboard or nothing. What comes from a file, a pipe or a socket is only there once;
- its output can be explained or taken back. In a terminal, or in the same file as the errors, what we say about it stands
  between the two runs. A file of its own is cut back to the length it had when this run started. When somebody had
  already written past the place where the command begins, nothing is cut. What went into a pipe may have been read.

All other work that is ended for memory gives 75 and says that it did not finish.

## Disk

A job starts when what it usually writes still leaves 8% of the disk free: at least 20 GB, at most 30 GB. `disk_floor`
in the settings changes it. A full disk only keeps new work from starting. It never ends any.

## Who goes first

`owner`, `preview`, `delivery`, `request`, `night`, `idle`. Within the same priority, who came first. A priority that was
not served for 30 minutes climbs one step, up to `delivery`, so nothing waits for ever.

A small job may pass a large one that does not fit yet. After two minutes the large one keeps the room that appears, so
small ones cannot starve it.

## Work inside work

A build script that takes a turn and calls Unity, which asks for a turn, would wait for itself. So a job inside a job uses
what its parent already holds, and only what goes beyond that has to fit. A script that starts several at once lends each
thing to one of them at a time.

A command knows the jobs it runs inside of by the processes that watch them, which are in the variable `POWERCREW_JOB`.
So it belongs to the nearest one that is still there, also when it was detached from it or that job began without the
service. Such a job presents itself within a second or so. When a step of it asks first, the service keeps a number for
the job, and the step does not wait for that. A number in the variable could be wrong after a restart, and a process is
compared together with the time it started. What a job leaves running when it is over belongs to the one around it.

An agent is a container. It is counted, it never waits in line and it is never paused. What it starts asks for a turn of
its own. When a script with a turn calls the agent, what the agent starts also uses what the script holds. Such a script
is not paused or ended for memory either, because the agent would stop with it. The work that they start is. `powercrew
stop` ends an agent that was started with `--detach`. One that somebody has open is theirs to close.

## Asking to stop

Many programs save their work when they are asked to stop, and leave at once when they are asked twice. So a request goes
once to everybody who is there at that moment, and not to what they start to put the work away. What is below another
`powercrew run` hears it from that one.

- Ctrl-C reached everybody in the terminal already. The same signal from a program did not, and is passed on.
- Without a group of its own, as in a terminal, the command may have heard the request together with us. It hears it from
  us if it is still there 2 seconds later.
- A command that is ended for memory or with `powercrew stop` has 5 seconds.

## What did not ask

Every second the service looks at the processes. Unity, Blender, Xcode, .NET, Cargo or Swift running under an agent
without a turn is counted from then on, and never touched. Your own Unity window counts for its project and its seat.

## Warm Editors

`unity open --batchmode` is over in a minute and leaves an Editor behind for hours. The turn goes to that Editor.

- Commands that work inside an open Editor (`unity recompile`, `unity command`, `unity job wait`) need no turn, and the
  Editor is in use for as long as they run, also after a restart of the service. `unity build --target` and
  `unity run --command` go through it too, and take a turn that costs little.
- After 15 idle minutes it is asked to close, if there is nothing to save. When memory is short or somebody waits for
  what it holds, 2 minutes are enough. This happens in the modes `queue` and `full`, also to an Editor that a script left
  open.
- An Editor used through `unity mcp` looks idle from here, because that connection is always open.

## When things break

| What happens | What follows |
|---|---|
| The service stops or gets stuck | Running work goes on. Work in line waits 10 seconds for it, then runs one at a time. So does what jobs start, next to those jobs themselves. While observing, it just runs |
| The service comes back | Watchers present their jobs again, with the same numbers. For 5 seconds nothing new starts, and whoever asks is taken in after them. Whoever gives up in that time keeps the place |
| The service dies with a job paused | The job resumes by itself after 30 seconds of silence |
| A watcher dies | The service ends the command it was watching, also when the watcher was ending it or the service was away |
| A sandbox blocks the socket | The command runs at once, and is counted by looking at the processes |
| The database is damaged | It is put aside and a new one begins, and those 5 seconds let the running jobs be known again. If there is no disk for it, nothing is remembered until the next start |
| The settings have a mistake | A service that is running keeps what it had. One that starts then uses the starting settings, which only observe. Every command says in which line the mistake is |
| Whoever asked gives up, or the owner stops the job, while it is being ended | It does not go back in line |
| The disk is full when a detached job ends | The result takes the place that was kept for it, or waits 10 minutes for room |

## What it cannot do

- It cannot shrink a program. If only your own windows are left and memory runs out, it can only tell you what to close.
- A process that grows by gigabytes in less than a second may win against a check every second.
- The first run of a new kind of work is a guess.
- Swap that grows by less than 128 MB per minute does not count as growing.
- An alias of yours that leads to a path, which is usual for Blender, goes around the shim, so that work does not wait.
- When a script in the background, one that was not started with `powercrew run --`, gets to its heavy part after more than
  a minute, that waits as little as any other command of an agent.
- Something stopped with Ctrl-Z in a terminal keeps its turn until it goes on.
- When two commands write to the same file at the same time and one of them runs again, cutting the file back also takes
  what the other one wrote since the first one started.
- On macOS, `kill -INT` from another window, or to something that is stopped, looks like Ctrl-C, and is not passed on.
