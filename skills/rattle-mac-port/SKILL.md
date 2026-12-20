---
name: rattle-mac-port
description: Extend or debug rattle-arm, the port of Rattle to Apple silicon Macs and to Linux for ARM - add a missing Linux system call, fix a difference from x86-64 Linux, change mirc (MIR to C) or the runtime, and test against real Linux. Use it when a Rattle program gets ENOSYS or behaves differently on a Mac or an ARM machine than on x86-64 Linux, when editing anything in rattle/macos, or when preparing a change to rattle-arm.
license: GPL-3.0-only
compatibility: A built rattle-arm on an Apple silicon Mac or on Linux for ARM, and ideally an x86-64 Linux machine to compare with
---

# Working on the port

To only use Rattle on a Mac or on Linux for ARM, see the `rattle-mac` skill. Paths here start at the `rattle/` folder of the clone.

## How it fits together

`build/native/rattle`, the compiler, turns a crate into MIR. `macos/mirc` turns that MIR into C, and clang compiles it with `macos/runtime`. Programs still believe that they run on x86-64 Linux, and their contracts say so too. So the runtime has one job: do what Linux does, with the numbers of x86-64 Linux.

| Symptom | Look in |
|---|---|
| On a Mac, a system call fails or gives something else than on Linux | `macos/runtime/linux.c` |
| The same on Linux for ARM | `macos/runtime/arm_linux.c` |
| Threads, waiting, memory mappings, panics, stacks | `macos/runtime/rt.c`, and `on_macos.h` or `on_linux.h` |
| clang refuses the C, or arithmetic, layout or a match goes wrong | `macos/mirc/src`, mostly `emit.rs` |
| It goes wrong only with one version of clang, or only with `-O2` | `macos/compile-c.sh`, whose comments name the bugs and the rules of C that it already works around |
| A target isn't found, or a step runs with wrong options | `macos/rattle.py` |

Don't change Rattle's library, contracts or logic to make something pass on a Mac. Those are the same on all platforms, and a proof is worth nothing if its model was bent to fit.

To tell `mirc` from the runtime, compile the same program for Linux with `rattle.py cross`, which doesn't use `mirc`, and run that there. `OPTIMIZE=-O0` gives clang's plainest code, for a suspected problem with optimization.

## Linux for ARM

Nearly every call there only has another number, which one of the `AS` macros in `arm_linux.c` gives it. Write a function for a call that ARM lacks, such as `open` or `poll`, and for one whose flags or structs differ: four flags of `open`, `struct stat`, `epoll_event`, `semid64_ds` and old `getdents`. Pass null and bad pointers on to the kernel wherever you can, since it answers `EFAULT` by itself. `macos/tests/linux_calls.rt` makes all of those calls, so add yours to it, and compare its output with that of `rattle.py cross` on x86-64.

Without an ARM machine, cross-compile on x86-64 Linux and run the tests in QEMU. "Testing" in [the port's README](../../rattle/macos/README.md#testing) says how. QEMU hides mistakes in the order of memory accesses, so test code for threads on a real ARM processor too, such as a Mac's.

## Adding a system call on a Mac

1. Run `macos/tests/calls.sh` for the list of what is missing.
2. Find its declaration, as in `grep -A8 'system_call = "eventfd2"' library/std/src/os/linux.rt library/std/src/intrinsics.rt`. The C function is `sys_` and that name. It takes the same parameters in the same order, each as a `u64`, and returns a `u64`: the result, or minus Linux's error number.
3. Write it in `macos/runtime/linux.c`, beside calls like it. Until then, `mirc` gives each program a weak version that returns `ENOSYS`, so nothing else has to be registered.
4. Write a small program in a scratch folder that makes the call through `std::os::linux` and prints a line for each case, with a name and the result. Try good calls, each error alone, and pairs of errors at once. Then run it on both sides and compare:

   ```sh
   rattle.py build probe.rt && build/rattle-native/_/probe.unproved > mac.txt
   rattle.py cross probe.rt && scp build/rattle-native/_/probe.linux LINUX:
   ssh LINUX ./probe.linux > linux.txt; diff linux.txt mac.txt
   ```

   Give both runs a time limit (`timeout 60`), since a read that waits for a missing call's effect never ends.
5. Keep the cases as a test: copy the package `tests/programs/linux/others`, and write your own `main`, which returns 42 if all is well, as its `BUILD.bazel` expects. Reduce `proofs/Lib.antt` to the default tactic's line, and run `rattle.py check` for what is left to prove. Check that the test fails without your function. If the list `KNOWN` in `macos/tests/programs.py` has an entry for that call, delete it.

What goes wrong most often:

- **Numbers.** Flags, signals, errors, address families and the layout of structs differ. Never pass Linux's value on because it looks the same. `done()` translates `errno`, and `fail(L_...)` takes Linux's number.
- **The order of checks.** If two things are wrong with a call, Linux and macOS may report different ones, and programs notice. Linux's manual doesn't give its order, so make calls with two faults at once, such as a bad descriptor with a bad pointer.
- **Success where Linux refuses.** macOS accepts some things that Linux doesn't, such as creating a file as `link/` where `link` points nowhere. Compare failures as carefully as results.
- **Paths.** Use the helpers that other calls use (`PLACE`, `find`, `find_end`). They handle paths of up to 4,095 bytes, where macOS stops at 1,023.
- **Null and bad pointers.** Linux answers `EFAULT`, where C code would crash. If macOS's own call takes the pointer, it answers the same. If your code reads or writes through it, use `mach_vm_read_overwrite` and `mach_vm_write`, which fail instead.
- **What isn't the call's doing.** How much a pipe holds and how large a file may be differ with the system and its file system. Say so instead of imitating one machine.

If macOS has nothing that can do it, return `ENOSYS` or `EOPNOTSUPP` as Linux would for a kernel without it. Don't report a success that didn't happen: a contract may rest on it.

## Testing a change

| Run | For |
|---|---|
| `macos/tests/programs.py tests/programs/linux tests/library` | A change to a system call (about 5 minutes) |
| `macos/tests/programs.py` | All test programs |
| `macos/tests/programs.py --repeat 100 PACKAGE` | Threads, signals and waiting: each 100 times, with many at once |
| `macos/tests/programs.py --loopback` | Sockets |
| `macos/tests/others.py` | The compiler's unit tests, and code that it has to refuse |
| `(cd macos/mirc && cargo test)` | `mirc` |
| `macos/tests/random_cases.py` | Random programs, compared with Linux |

`known` in the output is a test that can't pass on that system, with the reason. Any `FAILED` is yours to explain. Don't edit the runtime while tests run, since they compile it as they go.

A change to `mirc` takes effect after `cargo build --release` in `macos/mirc`, with `CARGO_TARGET_DIR` set to `build/mirc`. A change to the runtime takes effect with the next program that you compile. The compiler itself keeps the old runtime until `macos/build.sh build/native/rattle`, which takes about half an hour.

## Comparing with Linux

Any x86-64 Linux machine will do, and for most things it doesn't need Rattle: `rattle.py cross` writes static executables that you only copy there. For random programs:

```sh
macos/tests/random_cases.py make build/random --seeds 1-3         # on the Mac
macos/tests/random_cases.py run build/random mac.json
macos/tests/random_cases.py run build/random linux.json --linux   # on Linux, with its own build of Rattle
macos/tests/random_cases.py compare linux.json mac.json
```

A case whose two runs on Linux differ is ignored. For each other difference, find the smallest program that still shows it before you change anything.

## Before you propose it

Follow [CONTRIBUTING.md](../../CONTRIBUTING.md): a test that fails without the change, the results of the tests that you ran, and Linux's output beside the Mac's. If you couldn't compare with Linux, say so.
