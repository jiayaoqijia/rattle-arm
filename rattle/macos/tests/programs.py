#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only

"""Builds the programs of `program_test` rules for this machine, runs them, and checks their status and output.

    programs.py [--compiler FILE] [--jobs N] [PACKAGE...]
    programs.py --proved ...
    programs.py [--build-only] [--prebuilt FOLDER] [--seconds N] ...
    programs.py --linux [--build-only] [--prebuilt FOLDER] [--hashes FILE] ...

With --proved, it gets each program's verdict first, and runs the MIR that this proved. Programs that say
`proved = False` or call foreign code are skipped.

With --repeat COUNT, it runs each program that often, with eight runs at once for each job, to find what fails only
sometimes. What a Mac program was doing when it ran out of time is in the file `sample` of its scratch folder.

With --loopback, it runs only the tests that want a network of their own, one at a time on this machine's.

A PACKAGE is a folder with a BUILD.bazel, or one that has some below it. The default is all of tests/.

With --build-only, it only builds them, and --prebuilt runs what that built, from a copy of its build/native/out.
So x86-64 Linux can build the programs for Linux on ARM, where the machine that runs them needs no compiler. Each
program has 120 seconds, and --seconds changes that, as for an emulated machine.

With --linux, it builds them for x86-64 Linux with the compiler's own backend. Run it on a Mac with --build-only
and --hashes, and on Linux with a compiler from there, to see that the two write the same bytes. With --proved
too, it only gets the verdicts, and the hashes are those of the MIR that they proved.
"""

import argparse
import concurrent.futures
import os
import pathlib
import shutil
import signal
import subprocess
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))
import rattle  # noqa: E402
from rattle import ROOT, Failure  # noqa: E402


# Tests that can't pass here, with the reason. They still run, and a failure counts as `known`.
STACKS = "it needs stacks of Linux's size, and these are larger, as clang's frames differ"
LINUX = "it needs what only Linux has: "
NESTED = "it needs copies for exponentially many types, where the proved backend shares one"
KNOWN = {
    "//tests/config:in_main_overflows": STACKS,
    "//tests/config:in_main_overflows_the_default": STACKS,
    "//tests/config:in_thread_overflows": STACKS,
    "//tests/config:in_thread_overflows_the_default": STACKS,
    "//tests/config:deeper_overflows": STACKS,
    "//tests/config:small_thread": STACKS,
    "//tests/config:hosted_in_main_overflows": STACKS,
    "//tests/config:hosted_in_main_overflows_the_default": STACKS,
    "//tests/config:hosted_in_main_has_no_room_to_start": STACKS,
    "//tests/config:hosted_in_thread_overflows": STACKS,
    "//tests/config:hosted_in_thread_overflows_the_default": STACKS,
    "//tests/config:hosted_deeper_overflows": STACKS,
    "//tests/config:hosted_small_thread": STACKS,
    "//tests/config:tables_overflow": NESTED,
    "//tests/config:tables_fit": NESTED,
    "//tests/ffi/signals:signals": NESTED,
    "//tests/ffi/callbacks:callbacks": "its C names x86 registers",
    "//tests/ffi/overflow:overflow": "an overflow in C's code ends as one in Rattle's does",
}
ON_MACOS = {
    "//tests/ffi/environment:cleared": LINUX + "clearenv",
    "//tests/ffi/environment:replaced": LINUX + "clearenv",
    "//tests/ffi/late_return:late_return": LINUX + "sem_init",
    "//tests/library/io:extensions": "/dev/null has another number here",
    "//tests/library/paths:tree": "it has a file name that isn't UTF-8, and APFS refuses those",
    "//tests/programs/linux/options:options": "macOS sends 8 probes by default, and Linux 9",
    "//tests/programs/linux/tcp:tcp": LINUX + "TCP_INFO, TCP_QUICKACK and TCP_USER_TIMEOUT",
    "//tests/programs/linux/others:others": LINUX + "tee and splice",
}
ON_LINUX = {
    "//tests/library/pointers/heap:reclaimed": STACKS,
    "//tests/library/pointers/heap:unclaimed": STACKS,
}
KNOWN |= ON_MACOS if sys.platform == "darwin" else ON_LINUX


# What `rattle.py verdict` says of programs that it can't prove, though Linux can.
NO_VERDICT = {
    "can't hold an `asm fn`'s machine code": "it has x86 machine code",
    "adds to the logic": "it adds to the logic",
}
NOT_ASKED_FOR = ("it needs no network", "it has no proofs")


def why_skipped(build, package, test, asked):
    options = test["options"]
    if test["loopback"] != asked.loopback:
        return NOT_ASKED_FOR[0] if asked.loopback else "it needs a network of its own"
    if asked.proved and not options.get("proved", True):
        return NOT_ASKED_FOR[1]
    if options.get("processor"):
        return "it names an x86 processor"
    crate = build.crate(ROOT, package, test["name"])
    if any(it.options.get("rust_deps") is not None for it in [crate, *build.below(crate)]):
        return "it calls Rust"
    if (asked.linux or asked.proved) and any(it.options.get("cc_deps") is not None for it in [crate, *build.below(crate)]):
        return "it calls C"
    if "manual" in options.get("tags", ()):
        return "it is run by hand"
    return None


def data_file(build, package, name, scratch):
    """A test's input or expected output, which a simple `genrule` may make."""
    rule = build.package(ROOT, package).made.get(name)
    if not rule or rule["srcs"]:
        return ROOT / package / name
    folder = scratch.parent / (scratch.name + ".made")
    folder.mkdir(parents=True, exist_ok=True)
    command = rule["cmd"]
    for it in rule["outs"]:
        command = command.replace(f"$(location {it})", str(folder / it))
    subprocess.run(["bash", "-c", "set -e; " + command.replace("$$", "$")], check=True)
    return folder / name


def execute(program, test, source, scratch, seconds=120):
    """Runs a program, and gives its status, its output and its errors."""
    words = list(test["arguments"]) or [str(scratch)]
    source = open(source, "rb") if source else subprocess.DEVNULL
    # macOS refuses some of Linux's limits, and the runtime chooses its stacks itself.
    limits = "".join(f"ulimit {limit} 2> /dev/null\n" for limit in test["ulimits"])
    output = scratch / "output"
    with open(output, "wb") as out, open(scratch / "errors", "wb") as errors:
        command = ["sh", "-c", limits + 'exec "$0" "$@"', program, *words]
        running = subprocess.Popen(command, cwd=ROOT, stdin=source, stdout=out, stderr=errors, env={**os.environ, **test["variables"]})
        try:
            if test["signal"]:
                while output.stat().st_size == 0 and running.poll() is None:
                    time.sleep(0.01)
                running.send_signal(getattr(signal, f"SIG{test['signal']}", None) or int(test["signal"]))
            status = running.wait(timeout=seconds)
        except subprocess.TimeoutExpired:
            if sys.platform == "darwin":
                subprocess.run(["sample", str(running.pid), "1", "-file", str(scratch / "sample")], capture_output=True)
            running.kill()
            running.wait()
            raise Failure(f"it runs for over {seconds} seconds")
    return (128 - status if status < 0 else status), output.read_bytes(), (scratch / "errors").read_text(errors="replace")


def build_for_linux(build, package, test, options):
    level = "-O3" if test["options"].get("o3") else ""
    if options.prebuilt:
        return options.prebuilt.resolve() / package / f"{test['name']}.linux{level}"
    return build.cross(build.crate(ROOT, package, test["name"]), level)


def run_test(build, package, test, seconds, scratch, program):
    shutil.rmtree(scratch, ignore_errors=True)
    scratch.mkdir(parents=True)
    source = data_file(build, package, test["input"], scratch) if test["input"] else None
    status, found, errors = execute(program, test, source, scratch, seconds)
    expected = data_file(build, package, test["output"], scratch).read_bytes() if test["output"] else b""
    problems = []
    if status != test["status"]:
        problems.append(f"status {status}, not {test['status']}; {errors[:300].strip()}")
    if found != expected:
        at = next((i for i, (a, b) in enumerate(zip(found, expected)) if a != b), min(len(found), len(expected)))
        around = slice(max(0, at - 20), at + 40)
        problems.append(f"output differs at byte {at}: {found[around]!r}, not {expected[around]!r}")
    if problems:
        raise Failure("; ".join(problems))
    shutil.rmtree(scratch)


def run_often(count, *test):
    """Runs a test many times, eight at once, and says how many failed and why the first did."""
    *rest, scratch, program = test
    failures = []

    def one(number):
        try:
            run_test(*rest, scratch / str(number), program)
        except Failure as why:
            failures.append(f"run {number}: {why}")

    with concurrent.futures.ThreadPoolExecutor(8) as runs:
        list(runs.map(one, range(count)))
    if failures:
        raise Failure(f"{len(failures)} of {count} runs failed, as {failures[0]}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--compiler", default=rattle.NATIVE / "rattle", type=pathlib.Path)
    parser.add_argument("--jobs", default=os.cpu_count() or 4, type=int)
    parser.add_argument("--linux", action="store_true")
    parser.add_argument("--loopback", action="store_true")
    parser.add_argument("--repeat", default=1, type=int)
    parser.add_argument("--proved", action="store_true")
    parser.add_argument("--build-only", action="store_true")
    parser.add_argument("--prebuilt", type=pathlib.Path)
    parser.add_argument("--hashes", type=pathlib.Path)
    parser.add_argument("--seconds", default=120, type=int)
    parser.add_argument("packages", nargs="*", default=["tests", "macos"])
    options = parser.parse_args()
    options.jobs = 1 if options.loopback else options.jobs
    os.environ["JOBS"] = "2"

    build = rattle.Build(options.compiler.resolve())
    if sys.platform == "darwin":
        # Some tests' helpers switch stacks with functions that Apple has deprecated.
        build.flags = ["-D_XOPEN_SOURCE=600", "-D_DARWIN_C_SOURCE", "-Wno-deprecated-declarations"]
    tests = []
    for start in options.packages:
        for file in sorted((ROOT / start).rglob("BUILD.bazel")):
            package = str(file.parent.relative_to(ROOT))
            try:
                tests += [(package, it) for it in build.package(ROOT, package).programs]
            except Exception as why:
                print(f"UNREAD  //{package}: {why}")

    hashes = {}

    def run(it):
        package, test = it
        skipped = why_skipped(build, package, test, options)
        if skipped:
            return "skipped", skipped
        try:
            if options.linux and options.proved:
                mir, _ = build.proved_mir(build.crate(ROOT, package, test["name"]))
                hashes[f"//{package}:{test['name']}"] = build.hash(pathlib.Path(mir))
                return "ok", ""
            if options.linux:
                program = build_for_linux(build, package, test, options)
            elif options.proved:
                program = build.verdict(build.crate(ROOT, package, test["name"]))
            elif options.prebuilt:
                program = options.prebuilt.resolve() / package / f"{test['name']}.unproved"
            else:
                program = build.program(build.crate(ROOT, package, test["name"]))
            hashes[f"//{package}:{test['name']}"] = build.hash(program)
            if not options.build_only:
                what = (build, package, test, options.seconds, rattle.NATIVE / "scratch" / package.replace("/", "_") / test["name"], program)
                once = options.repeat == 1 or f"//{package}:{test['name']}" in KNOWN
                run_test(*what) if once else run_often(options.repeat, *what)
            return "ok", ""
        except Exception as why:
            known = None if options.linux else KNOWN.get(f"//{package}:{test['name']}")
            if options.proved:
                known = known or next((it for words, it in NO_VERDICT.items() if words in str(why)), None)
            if known:
                return "known", known
            return "FAILED", str(why) if isinstance(why, Failure) else f"{type(why).__name__}: {why}"

    counts = {"ok": 0, "skipped": 0, "known": 0, "FAILED": 0}
    with concurrent.futures.ThreadPoolExecutor(options.jobs) as pool:
        for (package, test), (kind, why) in zip(tests, pool.map(run, tests)):
            counts[kind] += 1
            if why and why not in NOT_ASKED_FOR:
                print(f"{kind:8}//{package}:{test['name']}: {why}", flush=True)
    if options.hashes:
        options.hashes.write_text("".join(f"{digest}  {name}\n" for name, digest in sorted(hashes.items())))
    print(", ".join(f"{count} {kind}" for kind, count in counts.items()))
    return counts["FAILED"] > 0


if __name__ == "__main__":
    sys.exit(main())
