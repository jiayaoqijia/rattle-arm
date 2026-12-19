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
rattle/macos/rattle.py check //examples/zlib/inflate      # prove a crate as you edit it, like `bazel run TARGET.dev`
rattle/macos/rattle.py verdict //tests/programs/cat       # prove a program and all below it, then compile the proved MIR
rattle/macos/rattle.py cross //tests/programs/cat         # compile it for x86-64 Linux, with no proofs
```

This takes the place of Bazel. It reads `BUILD.bazel` files, also those of your own workspace, but knows only Rattle's rules, and takes each `select`'s default. A crate with foreign code or with a `logic` of its own gets no verdict from it. A program in a single file has no `proofs/`, so for a contract that needs proofs, make a package like [`example`](example).

The compiler has its x86-64 backend too, and `cross` uses it to write static Linux executables, `NAME.linux`. It proves nothing about them, so for a verdict on an executable, build on Linux.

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

- **Assembly.** An `asm fn` is x86 machine code, so a program that may call one doesn't compile or get a verdict. Neither do programs for a given x86 processor, as with AVX-512.
- **Types that nest without end.** A generic function that calls itself with ever larger types may need exponentially many copies. `mirc` then stops with an error.
- **Stacks.** They are larger than on Linux, as clang's frames differ: 256 MiB, or 4 times the size that a thread asks for. `ulimit -s`, `stack_size` and `table_space` do nothing. An overflow still ends the program with status 133.
- **System calls.** `runtime/linux.c` has 173 of the 302 calls that Rattle's library names, and `tests/calls.sh` lists the others. The others compile, but fail with `ENOSYS`. Some have no match on macOS, such as `tee` and `landlock`. Others could be added, such as `epoll`, `eventfd`, `timerfd`, `sendfile`, `select`, `statfs` and extended attributes. Appending with `pwritev2` is atomic only within a process.
- **NaN.** Rattle lets a float operation that gives a NaN pick its bits, and the two processors pick others. A program that prints or compares the bits of one can tell.
- **Files.** APFS takes only UTF-8 file names, and by default ignores their case.
- **Foreign code.** C works. Rust, through `rust_deps`, doesn't.

## Testing

```sh
rattle/macos/tests/programs.py                    # every `program_test`, natively
rattle/macos/tests/programs.py tests/library      # some of them
rattle/macos/tests/programs.py --proved --jobs 3  # those with proofs, each after its own verdict
PROOFS=4 rattle/macos/tests/programs.py --proved  # the same with 4 proofs at once, for a machine with more than 16 GB
rattle/macos/tests/programs.py --loopback         # those that want a network of their own, on this machine's
rattle/macos/tests/programs.py --repeat 100       # each 100 times, with many at once, to find what fails only sometimes
rattle/macos/tests/others.py                      # the compiler's unit tests, and the errors that it has to report
(cd rattle/macos/mirc && cargo test)
```

A test that can't pass here is listed in `tests/programs.py` with the reason, and counts as `known`. Tests for a network of their own, an x86 processor or Rust are skipped. No script here runs the `theorem_test` and `logic_test` rules, which are nearly all about the compiler's own proofs: those add to the logic, so prove them on Linux.

To test what a Mac compiles for Linux, build the programs with `programs.py --linux --build-only`, copy `rattle/build/native/out` to a Linux machine, and run `programs.py --linux --prebuilt FOLDER` there. With `--hashes FILE`, it writes down the hash of each executable, to compare with those of a compiler on Linux. With `--linux --proved`, those are the hashes of the MIR that each verdict proved, and `others.py --linux` does the same for the compiler's unit tests. An executable and its MIR have the paths of their sources, so both checkouts need the same path.

`random_cases.py` compares programs that the generator of `tests/random` writes. `make FOLDER` writes them, `run FOLDER LOG` builds and runs them, on a Mac or with `--linux` on Linux, and `compare LINUXLOG MACLOG` prints what differs.

AnTT's own tests run with `cargo test` in `antt/`. Two tests in `antt-elab`'s `the_walk` need a disk that tells upper from lower case, so they fail on a Mac's usual one. They pass with `TMPDIR` on a case-sensitive volume. Those that say `needs a calm machine` may fail beside others; run them alone.
