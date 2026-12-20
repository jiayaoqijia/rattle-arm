# Contributing

Bug reports, fixes and missing system calls are welcome. For a security problem, see [SECURITY.md](SECURITY.md) instead of opening an issue.

## Reporting a bug

Say which machine and which system you have, which command you ran, and what it printed. If a program behaves differently than on x86-64 Linux, add the program, as small as you can make it. A bug that also happens on x86-64 Linux belongs to [upstream](https://github.com/anthropics/rattle).

## Setting up

[The README](README.md#quickstart) says how to build the compiler. The first build takes hours. After that:

| You changed | Do this |
|---|---|
| `runtime/` or `rattle.py` | Nothing. The next program that you compile uses it. |
| `mirc/` | Run `cargo build --release` there, with `CARGO_TARGET_DIR` set to `rattle/build/mirc` |
| Rattle's compiler or library | Run `rattle/macos/build.sh rattle/build/native/rattle` |

## What a change needs

- It stays in `rattle/macos` if it can, so that upstream's releases are easy to merge. A file outside it that you change gets a line that says so, as its license asks.
- It doesn't change Rattle's library, its contracts or its logic. Those are the same on all platforms.
- The runtime gives what Linux gives: its errors, in its order of checks. Compare with a real x86-64 Linux machine, not only with its manual.
- A bug fix comes with a test that fails without it.

## Before you open a pull request

There is no continuous integration, so run the tests yourself, and say in the pull request what you ran:

```sh
rattle/macos/tests/programs.py
rattle/macos/tests/others.py
(cd rattle/macos/mirc && cargo test)
```

After a change to the runtime or `mirc`, also compare random programs with x86-64 Linux, as [the port's README](rattle/macos/README.md#testing) describes. If you can't, say so.

Writing Rattle or AnTT with an AI model? Give it [the skills](skills) and [AGENTS.md](AGENTS.md). `rattle-mac-port` is the one for work on the port.

## Commits and pull requests

- Start a commit's subject with a verb that says what it does, such as `Match Linux's errors for rename on macOS`.
- One change per pull request, against `main`.
- Don't add workflows for GitHub Actions.

## License

By contributing, you agree that your work on the port is under the [GPL, version 3](LICENSE), like the rest of it. Only use code from others if its license allows that, as MIT, BSD and Apache 2.0 do. Changes to upstream's files are under the [Apache License 2.0](LICENSE-APACHE), so that upstream can take them.
