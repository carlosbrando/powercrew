# Third-party notices

Powercrew is licensed under the Apache License, Version 2.0 (see `LICENSE`). It learned from two other projects, and
its programs contain Rust crates written by other people. This file is part of every release archive.

## membrake

<https://github.com/DivMode/membrake>, read at commit `3995392882b4fd39188876f430e5db1e37e5d253`.

What Powercrew took from it: the idea of a queue that lets work start only when its memory fits, the brake that pauses
and resumes whole groups of processes, learning how much memory a command needs from the peaks of its last five runs
plus a tenth, and which macOS counters to read for all of this. Powercrew has its own code for these ideas.

```
MIT License

Copyright (c) 2026 the membrake contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

membrake in turn thanks oomguard, earlyoom-rs-mac and Buck2 for ideas of its own. Its `THIRD_PARTY_NOTICES.md` has
their notices.

## Orchestrator

<https://github.com/OrchestratorInc/agent-orchestrator>, licensed under the Apache License, Version 2.0.

What Powercrew took from it: ideas about running several coding agents side by side. No code was copied.

## Preact and htm

The page for the phone is made with two small libraries. They are in `crates/powercrew/src/crew/web/app/lib/` and inside
the program, as they are published on npm. To update one, copy the file again and change its first line.

- htm 3.1.1, <https://github.com/developit/htm>, `dist/htm.module.js`. Copyright 2018 Google Inc. Licensed under the Apache
  License, Version 2.0, whose text is in `LICENSE`.
- Preact 11.3.0, <https://github.com/preactjs/preact>, `dist/preact.mjs` and `hooks/dist/hooks.mjs`, which asks for
  `./preact.js` here:

```
The MIT License (MIT)

Copyright (c) 2015-present Jason Miller

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Rust crates and the Rust standard library

The `powercrew` program contains the crates listed in `Cargo.lock` that its target needs, under the Apache-2.0, MIT,
Unicode-3.0 and Zlib licences. `cargo deny` refuses any other licence before a change is accepted (`deny.toml`).

Their notices are not kept here, because they change with every update. Each release archive brings them next to the
program, made for that release:

- `CRATE_LICENSES.txt`: the crates, with the full text of each licence, written by `cargo about`.
- `RUST_LIBRARY_LICENSES.html`: the Rust standard library, as it comes with the compiler.

SQLite, in C, is inside the program too. It is in the public domain and asks for no notice.

To see the list for the version in front of you: `cargo about generate about.hbs`.
