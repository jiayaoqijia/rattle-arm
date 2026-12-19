# Rattle on an Apple silicon Mac

This folder builds Rattle's compiler for arm64 macOS, and compiles Rattle programs to native executables with it. Rattle itself has a backend only for x86-64 Linux.

> [!WARNING]
> No theorem covers an ARM executable. A verdict here proves the program's MIR, under the model of Linux on x86-64. What turns that MIR into an ARM program is trusted: `mirc`, clang, the runtime in this folder, and macOS.

## Building

You need macOS 14.4 or later, Xcode's command line tools, [rustup](https://rustup.rs), and GNU's tools. Nothing of these has to be in your shell's profile.

```sh
brew install bash coreutils findutils gawk gnu-sed
rattle/macos/build.sh
```

The first build takes hours, since AnTT computes the first compiler from the reference. If it stops, the next run goes on from there. The result is `rattle/build/native/rattle`. After a change to the compiler or the library, rebuild from the compiler that you have, in minutes:

```sh
rattle/macos/build.sh rattle/build/native/rattle
```

Either way, the last compiler compiles itself again, and the MIR of the two has to be equal, byte for byte.

## Use

```sh
rattle/macos/rattle.py build //tests/programs/cat         # compile a program, with no proofs
rattle/macos/rattle.py run hello.rt one two               # compile a file that uses std, and run it
rattle/macos/rattle.py check //examples/zlib --only crc   # prove a crate as you edit it, like `bazel run TARGET.dev`
rattle/macos/rattle.py verdict //tests/programs/cat       # prove a program and all below it, then compile the proved MIR
```

This takes the place of Bazel. It reads `BUILD.bazel` files, also those of your own workspace, but knows only Rattle's rules. A crate with foreign code or with a `logic` of its own gets no verdict from it.

The compiler has its x86-64 backend too, so its `object` and `link` steps write Linux executables on a Mac.

## How it works

| Part | What it does |
|---|---|
| `mirc/` | Compiles MIR to C. It copies generic functions for each type that they are used with, where the proved backend passes descriptions of types. |
| `compile-c.sh` | Compiles that C with clang, without the rules of C that MIR lacks, such as those on overflow and aliasing. |
| `runtime/` | `rt.c` has threads, pages, waiting and panics. `linux.c` gives Linux's system calls on macOS, with Linux's numbers, flags, structs and errors. |
| `image/` | AnTT as a library that the compiler links, for its prover. |
| `compile-mir.sh` | Takes the place of the proved backend in stage 1 of the bootstrap. |

The library and its contracts are those of x86-64 Linux, unchanged. So `cfg(target_arch)` is `x86_64`, and a contract on `std::os::linux` speaks of Linux's calls.

## What differs from Linux

- **Assembly.** An `asm fn` is x86 machine code, so a program that may call one doesn't compile. Neither do programs for a given x86 processor, as with AVX-512.
- **Types that nest without end.** A generic function that calls itself with ever larger types may need exponentially many copies. `mirc` then stops with an error.
- **Stacks.** They are larger than on Linux, as clang's frames differ: 256 MiB, or 4 times the size that a thread asks for. `ulimit -s`, `stack_size` and `table_space` do nothing. An overflow still ends the program with status 133.
- **System calls that macOS can't give**, such as `tee`, `splice` and `openat2`, fail with `ENOSYS` or `EOPNOTSUPP`. Appending with `pwritev2` is atomic only within a process.
- **Files.** APFS takes only UTF-8 file names, and by default ignores their case.
- **Foreign code.** C works. Rust, through `rust_deps`, doesn't.

## Testing

```sh
rattle/macos/tests/programs.py                    # every `program_test`, natively
rattle/macos/tests/programs.py tests/library      # some of them
(cd rattle/macos/mirc && cargo test)
```

A test that can't pass here is listed in `tests/programs.py` with the reason, and counts as `known`. Tests for a network of their own, an x86 processor or Rust are skipped.
