# Rattle on an Apple silicon Mac, and on Linux for ARM

This folder builds Rattle's compiler for arm64 macOS and for Linux on ARM (aarch64), and compiles Rattle programs to native executables with it. Rattle itself has a backend only for x86-64 Linux. The folder is called `macos` since the port began there.

> [!WARNING]
> No theorem covers an ARM executable. A verdict here proves the program's MIR, under the model of Linux on x86-64. What turns that MIR into an ARM program is trusted: `mirc`, clang, the runtime in this folder, and the system.

## Building on a Mac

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

## Building for Linux on ARM

You need a system with glibc, and these packages, by Ubuntu's names: `clang`, `gawk` and `python3`. Building the compiler also takes [rustup](https://rustup.rs). Clang 18, Ubuntu 24.04's, is the version that the tests ran with. Clang before version 20 has [a bug](https://github.com/llvm/llvm-project/issues/114879) that makes programs read a wrong value. `compile-c.sh` works around it for values of up to 1 KiB, so take a newer clang if you can.

`rattle/macos/build.sh` builds everything from the reference, as on a Mac. That took 85 minutes on a server with 32 cores and 128 GB, 54 of them for the first compiler, which AnTT computes. Nobody has measured how much memory it needs there.

Two ways are shorter, if you have another machine. An x86-64 Linux machine that has [built Rattle](../README.md#building-from-source) makes a compiler for ARM in about an hour, if it also has `gcc-aarch64-linux-gnu`:

```sh
rattle/macos/build.sh rattle/build/rattle         # on x86-64; writes rattle/build/arm
scp -r rattle/build/arm/. ARM:rattle-arm/rattle/build/
```

Or start from the MIR of a compiler, which is the same on every system. A Mac that has built this port has it in `rattle/build/native/stage3`. Copy that folder, and give it to the script in place of a compiler:

```sh
rattle/macos/build.sh stage3                      # on ARM
```

That took 37 minutes on the same server, and few of its steps use more than one core.

Compiling programs takes far less memory than building the compiler.

On x86-64 Linux, `rattle.py build` makes executables for Linux on ARM too, and `run` can't run those.

## Use

```sh
rattle/macos/rattle.py build //tests/programs/cat         # compile a program, with no proofs
rattle/macos/rattle.py run hello.rt one two               # compile a file that uses std, and run it
rattle/macos/rattle.py check //examples/zlib/inflate      # prove a crate as you edit it, like `bazel run TARGET.dev`
rattle/macos/rattle.py verdict //tests/programs/cat       # prove a program and all below it, then compile the proved MIR
rattle/macos/rattle.py cross //tests/programs/cat         # compile it for x86-64 Linux, with no proofs
```

This takes the place of Bazel. It reads `BUILD.bazel` files, also those of your own workspace, but knows only Rattle's rules, and takes each `select`'s default. A crate with foreign code or with a `logic` of its own gets no verdict from it. A program in a single file has no `proofs/`, so for a contract that needs proofs, make a package like [`example`](example).

On Linux for ARM the commands are the same. The compiler has its x86-64 backend too, and `cross` uses it to write static Linux executables, `NAME.linux`. It proves nothing about them, so for a verdict on an executable, build on Linux.

## How it works

| Part | What it does |
|---|---|
| `mirc/` | Compiles MIR to C. It copies generic functions for each type that they are used with, where the proved backend passes descriptions of types. |
| `compile-c.sh` | Compiles that C with clang, without the rules of C that MIR lacks, such as those on overflow and aliasing. |
| `runtime/` | `rt.c` has threads, pages, waiting and panics, with what differs between the systems in `on_macos.h` and `on_linux.h`. `linux.c` gives Linux's system calls on macOS, with Linux's numbers, flags, structs and errors. `arm_linux.c` makes them on Linux for ARM, whose numbers differ from x86-64's, and so do some flags and structs. |
| `image/` | AnTT as a library that the compiler links, for its prover. |
| `compile-mir.sh` | Takes the place of the proved backend in stage 1 of the bootstrap. |

The library and its contracts are those of x86-64 Linux, unchanged. So `cfg(target_arch)` is `x86_64`, and a contract on `std::os::linux` speaks of Linux's calls.

## What differs from x86-64 Linux

On both systems:

- **Assembly.** An `asm fn` is x86 machine code, so a program that may call one doesn't compile or get a verdict. Neither do programs for a given x86 processor, as with AVX-512.
- **Types that nest without end.** A generic function that calls itself with ever larger types may need exponentially many copies. `mirc` then stops with an error.
- **Stacks.** They are larger than on Linux, as clang's frames differ: 256 MiB, or 4 times the size that a thread asks for. `ulimit -s`, `stack_size` and `table_space` do nothing. An overflow still ends the program with status 133.
- **NaN.** Rattle lets a float operation that gives a NaN pick its bits, and the two processors pick others. A program that prints or compares the bits of one can tell.
- **Foreign code.** C works. Rust, through `rust_deps`, doesn't.

Only on a Mac:

- **System calls.** `runtime/linux.c` has 173 of the 302 calls that Rattle's library names, and `tests/calls.sh` lists the others. The others compile, but fail with `ENOSYS`. Some have no match on macOS, such as `tee` and `landlock`. Others could be added, such as `epoll`, `eventfd`, `timerfd`, `sendfile`, `select`, `statfs` and extended attributes. Appending with `pwritev2` is atomic only within a process.
- **Files.** APFS takes only UTF-8 file names, and by default ignores their case.

Only on Linux for ARM:

- **System calls.** All 302 are there. `epoll_wait` gives at most 65,536 events at once. The kernel gives its own answers for what depends on the processor, such as `uname`'s machine.
- **Pages.** Some systems have pages of 16 or 64 KiB, where x86-64's are 4 KiB. A program that maps memory through `std` doesn't notice, and the tests pass with 64 KiB too.
- **Stacks under a limit.** With `ulimit -v`, the larger stacks count in full, so a program may run out of addresses sooner.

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

A test that can't pass here is listed in `tests/programs.py` with the reason, and counts as `known`. Tests for a network of their own, an x86 processor or Rust are skipped. Some tests crash on purpose, and Ubuntu's crash reporter takes a second for each, so before `--repeat`, stop it with `sudo systemctl stop apport`. No script here runs the `theorem_test` and `logic_test` rules, which are nearly all about the compiler's own proofs: those add to the logic, so prove them on Linux.

To test what a Mac compiles for Linux, build the programs with `programs.py --linux --build-only`, copy `rattle/build/native/out` to a Linux machine, and run `programs.py --linux --prebuilt FOLDER` there. With `--hashes FILE`, it writes down the hash of each executable, to compare with those of a compiler on Linux. With `--linux --proved`, those are the hashes of the MIR that each verdict proved, and `others.py --linux` does the same for the compiler's unit tests. An executable and its MIR have the paths of their sources, so both checkouts need the same path.

`random_cases.py` compares programs that the generator of `tests/random` writes. `make FOLDER` writes them, `run FOLDER LOG` builds and runs them, on ARM or with `--linux` on x86-64 Linux, and `compare X86LOG ARMLOG` prints what differs.

To test Linux for ARM without such a machine, use an x86-64 one with `gcc-aarch64-linux-gnu`. There, `programs.py --build-only --compiler rattle/build/rattle` builds every program for ARM. Copy the checkout and `rattle/build/native/out` to an ARM machine that QEMU emulates, at the same path, and run `programs.py --prebuilt rattle/build/native/out --seconds 900` in it. `random_cases.py` has the same options. QEMU on x86-64 orders memory more strictly than a real ARM processor, so it can't find every mistake in code for threads. `linux_calls.rt` makes the calls that the kernel treats differently on the two processors, and prints the same on both. `unset_fields.rt` shows the bug of older clangs that `compile-c.sh` works around.

AnTT's own tests run with `cargo test` in `antt/`. Two tests in `antt-elab`'s `the_walk` need a disk that tells upper from lower case, so they fail on a Mac's usual one. They pass with `TMPDIR` on a case-sensitive volume. On Linux for ARM, only `nat_fits_the_stack_margin` fails: its check of its own measuring is 16 bytes too strict there, and what it tests holds. Those that say `needs a calm machine` may fail beside others; run them alone.
