<p align="center">
  <img src="rattle/macos/logo.svg" width="112" alt="" />
</p>

<h1 align="center">rattle-arm</h1>

<p align="center">
  <strong>Write, prove and run <a href="https://github.com/anthropics/rattle">Rattle</a> programs natively on Apple silicon Macs and ARM Linux</strong>
</p>

<p align="center">
  <a href="#quickstart"><img src="https://img.shields.io/badge/macOS-arm64-black.svg?logo=apple" alt="Platform: macOS on arm64"></a>
  <a href="#on-linux-for-arm"><img src="https://img.shields.io/badge/Linux-aarch64-black.svg?logo=linux&logoColor=white" alt="Platform: Linux on aarch64"></a>
  <a href="https://github.com/anthropics/rattle/commit/3237c1496bb7566637d2bacf51c67d8c984d4e56"><img src="https://img.shields.io/badge/Rattle-3237c149-8A2BE2.svg" alt="Rattle at commit 3237c149"></a>
  <a href="#what-the-proofs-cover"><img src="https://img.shields.io/badge/proofs-up_to_MIR-brightgreen.svg" alt="Proofs: up to MIR"></a>
  <a href="SECURITY.md"><img src="https://img.shields.io/badge/status-research%2C_unaudited-orange.svg" alt="Status: research, unaudited"></a>
  <a href="#license"><img src="https://img.shields.io/badge/license-GPL--3.0-blue.svg" alt="License: GPL-3.0"></a>
</p>

<p align="center">
  <a href="#testing"><img src="https://img.shields.io/badge/tested_against-x86--64_Linux-555.svg?logo=linux&logoColor=white" alt="Tested against x86-64 Linux"></a>
  <a href="#design"><img src="https://img.shields.io/badge/code_by-clang-555.svg?logo=llvm&logoColor=white" alt="Machine code by clang"></a>
  <img src="https://img.shields.io/badge/no-VM%2C_Docker_or_Rosetta-555.svg" alt="No VM, Docker or Rosetta">
</p>

<p align="center">
  <a href="#what-works">What works</a> &middot;
  <a href="#what-the-proofs-cover">What the proofs cover</a> &middot;
  <a href="#quickstart">Quickstart</a> &middot;
  <a href="#use-it-with-an-ai-agent">Skills</a> &middot;
  <a href="#testing">Testing</a> &middot;
  <a href="#design">Design</a> &middot;
  <a href="#faq">FAQ</a> &middot;
  <a href="CONTRIBUTING.md">Contributing</a> &middot;
  <a href="#license">License</a>
</p>

rattle-arm is a port of [Rattle](https://github.com/anthropics/rattle), a Rust-like language with machine-checked proofs, to Apple silicon Macs and to Linux on ARM. It needs no virtual machine, Docker or Rosetta. It is based on upstream's initial release, commit [`3237c149`](https://github.com/anthropics/rattle/commit/3237c1496bb7566637d2bacf51c67d8c984d4e56), which supports only x86-64 Linux.

> [!WARNING]
> This is an unaudited research preview. **No theorem covers the ARM executables that it makes.** Don't use it for production, or for code that you don't trust.

| Claim | Basis |
|---|---|
| A program that `verdict` accepts meets its contracts, up to MIR, the compiler's intermediate code | **Proved** on your machine by AnTT, Rattle's proof checker |
| The ARM executable does what that MIR says | **Tested** against real x86-64 Linux, not proved |
| What upstream proves and assumes is right, such as its model of x86-64 Linux | **Inherited** from upstream. Nothing here adds to the evidence for it. |

This is an independent port, not an official Anthropic project. Upstream's README is in [UPSTREAM.md](UPSTREAM.md).

## What works

| | Apple silicon Mac | Linux on ARM | Grounds | Caveats |
|---|---|---|---|---|
| Compile and run programs | Yes | Yes | Tested | ARM, CALLS, SYSTEMS |
| Check proofs of programs | Yes | Yes | Proved, up to MIR | MODEL, CHECKER |
| Compile programs for x86-64 Linux | Yes | Yes | Tested | UNPROVED |
| Link C code | Yes | Yes | Tested | ARM |
| Linux's system calls | 173 of 302 | All 302 | Tested | CALLS |
| Rebuild the compiler with itself | Yes | Yes | Tested | ARM |
| Build everything from scratch | Not tested in one go | Not tested | | FIRST BUILD |
| `asm fn`, AVX-512, Rust libraries | No | No | | |
| Proofs about ARM machine code | No | No | | ARM |

"Proved" means that AnTT checked a theorem on your machine, including those of the library that a program uses. "Tested" means that the [tests below](#testing) pass, and no more.

- **ARM**: Proofs end at MIR, the compiler's intermediate code. The steps from there to an ARM executable are trusted.
- **CALLS**: On a Mac, the runtime has 173 of the 302 Linux system calls that Rattle's library names, and [`calls.sh`](rattle/macos/tests/calls.sh) lists the others. The rest fail with `ENOSYS`, such as `epoll`, `eventfd`, `timerfd`, `sendfile` and extended attributes. Linux on ARM has them all.
- **SYSTEMS**: Tested on one Mac, an M1 Pro with macOS 27.3, and on one kind of ARM server, a Google Axion (Neoverse N3) with Ubuntu 24.04, Linux 7.0 and clang 18, with pages of 4 and of 64 KiB.
- **MODEL**: Contracts speak of a model of x86-64 Linux. That macOS, Linux on ARM and the port's runtime behave like it is tested, not proved.
- **CHECKER**: The checker is trusted, and so are the port's small changes to how it identifies its own file and measures memory.
- **UNPROVED**: `rattle.py cross` skips proofs. For a proved executable, build on x86-64 Linux.
- **FIRST BUILD**: Each stage has run on a Mac, but not all of them in a row. For Linux on ARM, an x86-64 machine or a Mac gives the first compiler.

[What differs from x86-64 Linux](rattle/macos/README.md#what-differs-from-x86-64-linux) has the details, such as larger stacks and case-insensitive file names.

## What the proofs cover

```mermaid
flowchart LR
    source["Program<br/>and contracts"] --> front["Front end"] --> mir["MIR"]
    mir --> check{"AnTT checks<br/>the proofs"}
    check -- "on x86-64 Linux" --> backend["Verified<br/>backend"] --> x86["x86-64 executable"]
    check -- "on ARM" --> mirc["mirc and clang"] --> arm["ARM executable"]
    classDef proved fill:#d3f9d8,stroke:#2b8a3e,color:#000
    classDef trusted fill:#ffe8cc,stroke:#d9480f,color:#000
    class mir,backend,x86 proved
    class front,check,mirc,arm trusted
```

Green is covered by proofs. Orange is trusted: a bug there can make a proved program misbehave.

Upstream's central theorem is about the x86-64 executable: when the model of Linux loads and runs its bytes, they do what the contracts say. That needs upstream's verified backend, which writes only x86-64 code. **It says nothing about an ARM executable.**

On ARM, `rattle.py verdict` checks the first half of that argument: the program's MIR meets its contracts, under the same model. So a verdict here finds bugs in your program, just as on x86-64 Linux. It doesn't rule out bugs in what comes after, and you have to trust:

- **`mirc`**, the port's compiler from MIR to C, and clang
- **The runtime**, which gives programs the system calls of x86-64 Linux, on top of macOS or of Linux on ARM
- **The system and the processor**

As on x86-64 Linux, you also have to trust Rattle's front end and AnTT. Upstream knows of holes in both Rattle and AnTT, and says not to use either in production. All of [its threat model](rattle/docs/THREAT_MODEL.md) applies here too.

## Quickstart

You need an Apple silicon Mac with macOS 14.4 or later, and [Homebrew](https://brew.sh). It has been tested only on an M1 Pro with 16 GB and macOS 27.3.

```bash
# Install Apple's compiler, GNU's tools and Rust
xcode-select --install
brew install bash coreutils findutils gawk gnu-sed
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# Clone and build. The first build takes hours. If it stops, run it again to go on from there.
git clone https://github.com/jiayaoqijia/rattle-arm.git
cd rattle-arm
rattle/macos/build.sh
```

Plan for 8 GB of free memory and 15 GB of disk. Nobody has timed the first build in one go on a Mac, and upstream says 4 to 6 hours for its own with 12 cores. Once you have a compiler, rebuilding it took 26 minutes on the M1 Pro.

Then prove and compile [the example](rattle/macos/example), and run it:

```bash
rattle/macos/rattle.py verdict //macos/example
rattle/build/native/out/macos/example/example.verified
```

The first verdict also proves Rattle's library, which took 6 minutes and 5 GB. Later ones take seconds. It should end with:

```
build/native/out/macos/example/example.verified: its MIR is proved. No theorem covers this ARM executable.
the larger is 42
```

The example has a function with a contract. Its `ensures` line is a promise about the result for all inputs, not only for those that a test tries:

```rust
#[total]
fn larger(a: u32, b: u32) -> u32
    ensures { result ≡ max a b }
{
    if a < b { b } else { a }
}
```

Now swap the last `a` and `b`. The program still compiles and runs, but `verdict` refuses it, and gives inputs for which the promise is broken (shortened here):

```
error: `larger` has goals that its tactic doesn't prove
    goal returns, line 10 : ⟦result ≡ max a b⟧
      -- The hypotheses hold, and the goal fails
      -- at `known.args.b` = `1`, `known.args.a` = `0`, `known.if-a-b.value` = `0`
```

To go on, read [the guide to Rattle](rattle/docs/GUIDE.md), and [the port's own README](rattle/macos/README.md) for all commands.

### On Linux for ARM

The first compiler comes from a machine that already has one. An x86-64 Linux machine that has [built Rattle](rattle/README.md#building-from-source) makes one for ARM in about an hour:

```bash
# On x86-64, with gcc-aarch64-linux-gnu, clang and gawk
rattle/macos/build.sh rattle/build/rattle
scp -r rattle/build/arm/. ARM:rattle-arm/rattle/build/

# On ARM, with clang, gawk and python3
rattle/macos/rattle.py verdict //macos/example
```

If you have a Mac with this port instead, copy its `rattle/build/native/stage3` folder to the ARM machine, and give it to `rattle/macos/build.sh` there. [The port's own README](rattle/macos/README.md#building-for-linux-on-arm) has the details.

From there on, everything works as on a Mac. On a server with 32 cores, the first verdict took 3 minutes.

## Use it with an AI agent

Four [skills](skills) teach an AI agent such as Claude Code what isn't in its training data. Copy them into its folder of skills, from the clone:

```bash
mkdir -p ~/.claude/skills && cp -R skills/* ~/.claude/skills/
```

Then ask in plain words, as in "run this Rattle file", "prove that this function never overflows" or "add `eventfd` to the port".

| Skill | Teaches |
|---|---|
| [`rattle-mac`](skills/rattle-mac/SKILL.md) | Setting up the port, compiling, proving, and fixing what goes wrong |
| [`rattle-mac-port`](skills/rattle-mac-port/SKILL.md) | Adding system calls, and comparing with x86-64 Linux |
| [`rattle`](skills/rattle/SKILL.md) | Writing Rattle, its contracts and its proofs (from upstream) |
| [`antt`](skills/antt/SKILL.md) | Writing AnTT, the language of the proofs (from upstream) |

They follow the Agent Skills format, so other agents can use them too.

## Testing

The port is tested against the repository's own tests and against real x86-64 Linux. The Mac is an M1 Pro with macOS 27.3. Linux on ARM is a cloud machine with 32 cores of a Google Axion and Ubuntu 24.04. The Mac's run of all proofs is from just before the last small changes to the runtime, which no proof covers.

| Check | Apple silicon Mac | Linux on ARM |
|---|---|---|
| The compiler, rebuilt with itself | Its last two stages write the same MIR (208,104 functions) | The same, and it is the Mac's MIR too |
| Test programs | 906 pass, 0 fail | 910 pass, 0 fail |
| Socket tests, over the loopback | 7 pass, 0 fail, 2 known | 9 pass, 0 fail |
| The compiler's own unit tests | 901 pass, 0 fail, in 75 groups | The same |
| Wrong code that the compiler has to refuse | 444 of 444 refused | The same |
| Programs proved there, then run | 699 pass, 0 fail. The MIR that each proof is about is the same as on x86-64 Linux, byte for byte | 698 pass, 0 fail. The MIR is the same too |
| Random programs, compared with x86-64 Linux | 31,106 of 31,113 cases the same. The other 7 recurse without end, and ran into a time limit instead of the end of the stack | 31,113 of 31,113 cases the same |
| Tests of threads, signals, async and sockets, 100 times each, many at once | 30,500 runs, 0 fail | 8,000 runs, 0 fail |
| Executables compiled for x86-64 Linux, compared with a compiler there | 885 of 885 the same, byte for byte | Not compared |
| System calls that differ between the processors, compared with x86-64 Linux | | 293 of 293 lines of output the same |
| [pqc-rattle](https://github.com/jiayaoqijia/pqc-rattle), post-quantum cryptography: 22 programs | 17,665 reference checks pass. 166,977 calls with damaged input give what rustc's build gives. All 22 are proved | The same checks and calls pass. Not proved there |
| A zero-knowledge virtual machine: 18 crates, 4 programs | 1,736 reference checks pass | The same |

Of the test programs, 24 can't pass on a Mac and 20 on Linux for ARM, each for a [known reason](rattle/macos/README.md#what-differs-from-x86-64-linux), and 24 are skipped.

```bash
rattle/macos/tests/programs.py            # run every test program
rattle/macos/tests/programs.py --proved   # prove them first, one at a time
rattle/macos/tests/others.py              # the compiler's unit tests, and code it has to refuse
rattle/macos/tests/random_cases.py --help # compare random programs with those on Linux
```

The last two rows are separate projects, compiled without any change to the port. The last one isn't public yet. Their programs for Linux on ARM were compiled on x86-64 Linux. Compiled on the Mac for x86-64 Linux, they pass the same checks there. There is no continuous integration, so run the tests before you rely on a change. [Testing](rattle/macos/README.md#testing) explains each, and how to compare with a Linux machine.

## Design

The port leaves Rattle's language, library and proofs as they are. Nearly all of it is in one folder, [`rattle/macos`](rattle/macos).

```mermaid
flowchart TB
    subgraph build["When you build"]
        direction LR
        rattle["rattle<br/>the compiler and prover"] -- "MIR" --> mirc["mirc<br/>MIR to C"] -- "C" --> clang["clang -O2"]
    end
    subgraph run["When the program runs"]
        direction LR
        program["your program"] -- "Linux system calls" --> linux["runtime/linux.c on a Mac<br/>runtime/arm_linux.c on Linux"] --> mac["macOS, or<br/>Linux on ARM"]
        program -- "threads, memory, panics" --> rt["runtime/rt.c"] --> mac
    end
    script["rattle.py<br/>in place of Bazel"] --> build
    build -- "ARM executable" --> run
```

| Part | What it does |
|---|---|
| [`mirc`](rattle/macos/mirc) | Compiles MIR to C, in Rust with no dependencies |
| [`runtime`](rattle/macos/runtime) | Threads, memory and panics, and Linux's system calls with Linux's numbers, flags, structs and errors |
| [`image`](rattle/macos/image) | Links the proof checker into the compiler |
| [`rattle.py`](rattle/macos/rattle.py) | Builds, runs, proves and cross-compiles |
| [`build.sh`](rattle/macos/build.sh) | Builds the compiler |
| [`example`](rattle/macos/example) | The program from the quickstart |
| [`tests`](rattle/macos/tests) | Runs Rattle's tests on ARM, and compares with x86-64 Linux |

The compiler is written in Rattle, so something else has to compile it first:

```mermaid
flowchart LR
    cargo["Cargo builds<br/>AnTT and mirc"] --> one["Stage 1<br/>AnTT compiles<br/>a first compiler<br/>(hours)"] --> two["Stage 2<br/>stage 1 compiles<br/>the whole compiler"] --> three["Stage 3<br/>stage 2 compiles<br/>it again"] --> same{"Same MIR,<br/>byte for byte?"} -- yes --> done["build/native/rattle"]
```

Since programs still see x86-64 Linux, their contracts hold with no change. [What differs from x86-64 Linux](rattle/macos/README.md#what-differs-from-x86-64-linux) lists the cases where that shows.

## FAQ

### Is it ready for production?

No. Use it to write, test and prove Rattle programs on a Mac or an ARM machine. Don't use it where the proof has to cover the executable, or for programs that need x86 assembly, a system call that the Mac lacks, or Rust libraries. Nobody but its author has reviewed the port, and upstream says not to use Rattle itself in production.

### Can I ship a program that I proved on ARM?

Build the release on x86-64 Linux, where the proof covers the executable. An ARM machine proves the same MIR, so a proof that passes here is expected to pass there.

### Does it need Bazel?

No. `rattle.py` reads the same `BUILD.bazel` files, but knows only Rattle's own rules.

### How much memory and time do proofs take?

The example takes seconds, once the library below it is proved. A large proof can take gigabytes, so `rattle.py` runs one at a time. On a Mac with more than 16 GB, set `PROOFS=4` to run four at once.

### Why go through C, and not a native ARM backend?

It was the shortest way to the whole compiler with its prover. The cost is that clang has to be trusted. [punnerud/rattle](https://github.com/punnerud/rattle), another port in progress, takes the other way and gives the compiler its own ARM backend, which could be proved one day.

## Questions and contributions

For a question or a bug, open an issue. For a security problem, see [SECURITY.md](SECURITY.md). To change something, see [CONTRIBUTING.md](CONTRIBUTING.md).

## Acknowledgments

Rattle, AnTT and the x86 model are by Anthropic and build on the work that [UPSTREAM.md](UPSTREAM.md#acknowledgments) credits. [punnerud/rattle](https://github.com/punnerud/rattle) found that macOS 15 skips entries when it lists a folder into a small buffer, and the runtime here guards against that thanks to its notes.

The layout of this page owes much to [mlkem-native](https://github.com/pq-code-package/mlkem-native) and [ETH2030](https://github.com/alt-research/eth2030).

## License

The port is under the [GNU General Public License, version 3](LICENSE). That is everything in [`rattle/macos`](rattle/macos), the skills `rattle-mac` and `rattle-mac-port`, and this page.

The rest is upstream's code, copyright 2026 Anthropic PBC, under the [Apache License 2.0](LICENSE-APACHE), except where a folder's `NOTICE` or license file says otherwise. Those terms still hold for it, and so do those for the few files there that the port changes, each of which says so, except for the generated `antt/Cargo.lock`. [NOTICE](NOTICE) lists the notices for the work of others.

The port's runtime becomes part of each arm64 program that you compile. You can run such a program as you like. But if you give it to others, the whole program has to be under the GPL too, with its source. Executables for Linux have none of the port's code, so this doesn't concern them.
