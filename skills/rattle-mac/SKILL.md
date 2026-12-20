---
name: rattle-mac
description: Set up and use Rattle on an Apple silicon Mac or on Linux for ARM (aarch64) with rattle-arm - install the compiler, start a project, compile and run .rt programs natively, check proofs, cross-compile for x86-64 Linux, and fix what goes wrong. Use it whenever someone wants to build, run, test or prove Rattle code on a Mac or an ARM machine, sees an error from rattle.py or macos/build.sh, or asks what a proof means for an ARM program, even if they only say "run this Rattle file".
license: GPL-3.0-only
compatibility: macOS 14.4 or later on arm64 with Xcode's command line tools, Homebrew and rustup, or Linux on aarch64 with glibc, clang, gawk and python3
---

# Rattle on a Mac, and on Linux for ARM

Upstream Rattle builds with Bazel and only on x86-64 Linux. On ARM, one script takes the place of Bazel: `rattle/macos/rattle.py` in a clone of rattle-arm. Below, `RATTLE` is the path of that clone, and `rattle.py` is short for `RATTLE/rattle/macos/rattle.py`, which isn't on the `PATH`. For how to write Rattle, its contracts and its proofs, use the `rattle` skill, and for AnTT the `antt` skill. Where those say `bazel run //PACKAGE:NAME.dev`, run `rattle.py check //PACKAGE:NAME`.

## Is it set up?

```sh
ls RATTLE/rattle/build/native/rattle    # the compiler
```

If it's there, skip this section. If not:

```sh
xcode-select --install
brew install bash coreutils findutils gawk gnu-sed    # and rustup, from https://rustup.rs
git clone https://github.com/jiayaoqijia/rattle-arm.git
rattle-arm/rattle/macos/build.sh
```

The first build takes hours and several gigabytes of memory, so tell the person before you start it, and run it in the background. If it stops, the same command goes on from there. After a change to the compiler or its library, `rattle/macos/build.sh rattle/build/native/rattle` takes about half an hour instead.

On Linux for ARM, the first build took 85 minutes on a server with 32 cores. It is shorter with another machine's help: an x86-64 Linux machine that has built Rattle makes the compiler for ARM, or a Mac's `rattle/build/native/stage3` can stand in for it. "Building for Linux on ARM" in `RATTLE/rattle/macos/README.md` has the commands. Then `rattle.py` works as on a Mac.

## Commands

| To | Run |
|---|---|
| Compile and run, with no proofs | `rattle.py run TARGET [ARGUMENT...]` |
| Only compile | `rattle.py build TARGET...` |
| Prove a crate while you edit it | `rattle.py check TARGET`, and `--only PREFIX` after it for some functions |
| Prove a program with all that it uses, then compile what was proved | `rattle.py verdict TARGET` |
| Compile for x86-64 Linux, with no proofs | `rattle.py cross [-O3] TARGET...` |

A TARGET is one `.rt` file, a package's folder, or a label such as `//hello`. The last line that `build`, `verdict` and `cross` print starts with the executable's path, from `RATTLE/rattle` or from your own workspace: `NAME.unproved`, `NAME.verified` or `NAME.linux`. Each command ends with status 0 only if it worked, so a refused proof gives 1.

A single file is the quickest way to try something, but it can't have proofs of its own: `rattle.py` ignores a `proofs/` folder beside it. For a contract that needs a proof, make a package.

## A project of your own

Work in a folder of your own, not in the clone. It needs a `MODULE.bazel` at its root, and a `BUILD.bazel` in each package. For `rattle.py` the first may be empty, and only Bazel on Linux needs what the `rattle` skill says about `local_path_override`. This one is `hello/BUILD.bazel`:

```python
load("@rattle//bazel:rules.bzl", "rattle_binary")

rattle_binary(
    name = "hello",
    deps = ["@rattle//library/std"],
)
```

`hello/src/main.rt`:

```rust
#![targets("x86_64-linux")]

#[total]
fn larger(a: u32, b: u32) -> u32
    ensures { result ≡ max a b }
{
    if a < b { b } else { a }
}

#[unconfined]
fn main() {
    println!("the larger is {}", larger(3, 42));
}
```

`hello/proofs/Lib.antt`, which lets the default tactic try every goal:

```antt
pub from Rattle.core.specs.Lemmas.Auto use auto as default_tactic
```

Then, from the root, `rattle.py run //hello` prints `the larger is 42`, and `rattle.py verdict //hello` ends with `its MIR is proved`. The executables are in `build/rattle-native`. For a library, use `rattle_library` and `src/lib.rt`, and name it in another package's `deps` as `//NAME`. Each package with contracts or calls to prove has its own `proofs/Lib.antt`. `check` takes a library too, while `verdict` takes a program and proves the libraries below it with it. A contract with several parts names each one, and a caller has to prove what `requires` says. "And" is `×`, not `∧`:

```rust
#[total]
pub fn clamp(x: u32, low: u32, high: u32) -> u32
    requires { low ≤ high }
    ensures in_range { (low ≤ result) × (result ≤ high) }
    ensures unchanged { low ≤ x → x ≤ high → result ≡ x }
{
    if x < low { low } else if x > high { high } else { x }
}
```

Keep the target `x86_64-linux`: programs still see x86-64 Linux, since the port gives them its system calls.

## What to tell people about proofs

Say exactly what was checked, because it is easy to claim too much here:

- `run`, `build` and `cross` prove nothing. Even safe code can then corrupt memory.
- `check` is a trial of one crate. It isn't a verdict.
- `verdict` proves that the program's MIR, the compiler's intermediate code, meets its contracts. **It doesn't cover the ARM executable**: the step from MIR through C and clang, the port's runtime and the system are trusted.
- A proved executable needs `bazel build` on x86-64 Linux. An ARM machine proves the same MIR, so it is a good place to get the proofs done first.

A contract can also be too weak and still prove. Read it back in plain words, and check that a wrong body is refused.

If someone wants to give an ARM program to others, mention its license. It contains the port's runtime, which is under the GPL, version 3, so the whole program has to be as well. Executables from `cross` have none of the port's code.

## When it fails

| What you see | What to do |
|---|---|
| `has goals that its tactic doesn't prove` | Read the values after `at`. If they are possible, the code or the contract is wrong. If not, a fact is missing, so see the `rattle` skill. |
| `has goals that proofs/ doesn't answer` | Add the line above to `proofs/Lib.antt`. For a single file, make a package. |
| `waiting for another build to end ..` | Another `rattle.py` holds the lock. It goes on by itself, so wait, and don't delete the lock. |
| `has no BUILD.bazel` | The label is wrong, or you aren't below the folder with `MODULE.bazel`. |
| `rattle doesn't exist; macos/build.sh makes it` | The compiler isn't built yet. |
| `calls Rust, which this script can't link` | Only C libraries work here. Use x86-64 Linux. |
| `calls foreign code, and a verdict on it needs an image for Linux` | `run` works, but a verdict needs x86-64 Linux. |
| `adds to the logic, which this script can't do` | Prove that crate on x86-64 Linux. |
| A system call returns `-38` (`ENOSYS`) | On a Mac, the port lacks that call. `RATTLE/rattle/macos/tests/calls.sh` lists all of those, such as `epoll` and `timerfd`. The `rattle-mac-port` skill says how to add one. |
| Exit status 132 | A panic or an abort. A panic prints its message first. |
| Exit status 133 | The program ran out of stack, mostly by endless recursion. |
| Exit status 139 or 138 | A memory error. In plain Rattle, `v[i]` and `a + b` aren't checked when the program runs: they are goals to prove. So prove the program with `verdict`, or while you try things out, start the file with `#![dialect(Rust)]`, which checks them and panics. |
| A proof is killed, or the Mac swaps | Proofs run one at a time unless `PROOFS` is set. Unset it, and close what uses memory. |

If a program behaves differently than on x86-64 Linux, look in "What differs from x86-64 Linux" in `RATTLE/rattle/macos/README.md` first. It covers stacks, NaN bits, file names and missing calls. If it isn't there, it's a bug in the port worth reporting, with the smallest program that shows it.

If `rattle.py` only prints its usage, look at how the shell passed the words. zsh, the Mac's default, doesn't split a variable, so `rattle.py $command` with `command="run //hello"` is one word. Write `${=command}`.
