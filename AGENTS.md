# Working with this repository

Rattle is a Rust-like language whose contracts and proofs are written in AnTT, a proof assistant. Neither is Rust, Lean or Agda, so read the matching skill before you write any.

| To write | Read |
|---|---|
| Rattle code, contracts or proofs (`.rt` files, `specs/`, `proofs/`) | [skills/rattle/SKILL.md](skills/rattle/SKILL.md), then the one below |
| AnTT definitions or proofs (`.antt` files) | [skills/antt/SKILL.md](skills/antt/SKILL.md) |
| Changes to `rattle/macos`, the port to Apple silicon and to Linux for ARM | [skills/rattle-mac-port/SKILL.md](skills/rattle-mac-port/SKILL.md) |

The compiler has to be [built from source](rattle/README.md#building-from-source) first, which takes hours. Check for `rattle/build/rattle` before you start that.

On an Apple silicon Mac or on Linux for ARM, read [skills/rattle-mac/SKILL.md](skills/rattle-mac/SKILL.md) too. There, the compiler is `rattle/build/native/rattle`, and [rattle/macos/rattle.py](rattle/macos/README.md) takes the place of Bazel: `rattle.py check //PACKAGE:NAME` is what `bazel run //PACKAGE:NAME.dev` is on Linux.

<!-- Modified for macOS by the rattle-arm project, 2026. -->
