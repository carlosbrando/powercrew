# Security

## How to report a problem

Write to us in private: open the **Security** tab of this repository and choose **Report a vulnerability**
(<https://github.com/carlosbrando/powercrew/security/advisories/new>). Please do not open a public issue for it.
English and Portuguese are both fine.

Say which version you have (`powercrew --version`), what happens and how to see it happen. Take private paths, names
and tokens out of what you paste. Only the latest version gets fixes.

## What Powercrew is

It is a memory governor. It decides when heavy work may start, and slows it down when the computer runs short. **It is
not a security boundary**: it does not isolate programs from each other, and it does not judge whether a command is
safe to run.

## What it can do

- It runs as you, with your own powers, and never asks for more. The installer refuses to run with `sudo`.
- `powercrew run` starts exactly the command it was given, as you would.
- The background service listens on a socket inside `~/.powercrew`, in a folder and a file that only you can open
  (modes 0700 and 0600), and it checks that whoever connects is the same user. It opens no network port.
- It sends signals (pause, resume, end) only to processes that were started through it and to their children. Agents and
  your own programs are counted and never signalled.
- To recognise heavy work, it looks at the names and the arguments of your own processes while they run. It never
  writes, shows or sends arguments, prompts or full project paths.
- It never reads or stores the tokens or the sign-in of any account.
- The only place it talks to is GitHub, to find and download new versions. It sends no usage data.
- Until you turn on more, it changes nothing outside `~/.powercrew`, apart from the background service that macOS starts
  and, when `~/.local/bin` exists, a link there. `powercrew uninstall` undoes all of it.

## What it does not protect from

- A malicious program that already runs as you. It can talk to the service, change the settings or go around them.
- A command that does harm. Powercrew runs it when there is memory, like any other.
- Memory used by programs that do not go through it. It counts them, and it cannot hold them.
- Another user of the same computer with administrator powers.

## How to check a download

The installer compares every download with the checksums of its release. Those come from the same place as the
program, so they catch damage, not a stolen account. Each release also has a signed statement from GitHub saying which
commit and which workflow made it. With the GitHub command line:

```sh
gh attestation verify powercrew-aarch64-apple-darwin.tar.gz --repo carlosbrando/powercrew
```
