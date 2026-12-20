#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only

"""Compares what random programs do on an ARM machine and on x86-64 Linux.

    random_cases.py make FOLDER [--topics NAME,..] [--seeds FIRST-LAST]
    random_cases.py run FOLDER LOG [--linux] [--level=LEVEL] [--build-only] [--prebuilt FOLDER]
    random_cases.py compare LOG LOG

`make` prints programs with tests/random, each of 100 small cases on a topic. The generator knows nothing of types,
so this drops the lines that the compiler refuses, and a whole case where a block can't go alone. FOLDER has to be
inside this checkout, as in build/native/random. Its programs can be copied to another checkout.

`run` builds each program, for ARM or with --linux for x86-64 Linux, and runs each case twice in a process and a
folder of its own. The log has each one's output, errors and status. It leaves out a program that it has already.
To run them on a slow machine, build them on a fast one with --build-only, and then give the slow one a copy of
build/native/out with --prebuilt. --seconds says how long a case may run.

`compare` takes the log of x86-64 Linux first. It ignores a case whose two runs there differ, and prints each other
difference. Some cases recurse until the stack is full. It is larger on ARM, so one may run out of time there first.
Those count apart.
"""

import argparse
import concurrent.futures
import json
import os
import pathlib
import platform
import re
import shutil
import signal
import subprocess
import sys
import tempfile

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))
import rattle  # noqa: E402
from rattle import ROOT, Failure  # noqa: E402

# All of the generator's topics but `foreign`, which calls Rust.
TOPICS = (
    "captures comparisons constants files futures inference library lifetimes macros named names numbers objects "
    "opaque order patterns pointers text threads values"
).split()

BUILD_FILE = """load("//bazel:rules.bzl", "rattle_binary", "rattle_library")

rattle_library(name = "support", srcs = ["support.rt"], root = "support.rt", proved = False, deps = ["//library/std"])
rattle_library(name = "parts", srcs = ["parts.rt"], root = "parts.rt", proved = False, deps = [":support", "//library/access", "//library/std"])
rattle_binary(name = "app", srcs = ["app.rt"], root = "app.rt", proved = False, deps = [":parts", ":support", "//library/access", "//library/std"])
"""


class Source:
    """A crate's text, as chunks of lines that each hold one module."""

    def __init__(self, chunks):
        # Each chunk is a name, such as `case101`, and its lines.
        self.chunks = chunks

    def names(self):
        return {name for name, lines in self.chunks if any(lines)}

    def drop(self, names):
        for name, lines in self.chunks:
            if name in names:
                lines[:] = [""] * len(lines)

    def drop_cases(self, numbers):
        self.drop({kind + str(it) for it in numbers for kind in ("importpart", "part", "case", "callcase")})

    def text(self):
        return "".join(line + "\n" for _, lines in self.chunks for line in lines)

    def blank(self, number):
        """Drops a line by its number, with the rest of the block that it opens or closes. Says if it did."""
        for name, lines in self.chunks:
            if number <= len(lines):
                if not lines[number - 1]:
                    return False
                if name == "top":
                    raise Failure(f"the compiler refuses {lines[number - 1]!r}")
                first = last = number - 1
                while 0 < first and last < len(lines) - 1:
                    depth = lowest = 0
                    for letter in "".join(lines[first:last + 1]):
                        depth += (letter in "{([") - (letter in "})]")
                        lowest = min(lowest, depth)
                    if lowest < 0:
                        first -= 1
                    elif depth > 0:
                        last += 1
                    else:
                        lines[first:last + 1] = [""] * (last + 1 - first)
                        return True
                self.drop({name})
                return True
            number -= len(lines)
        return False


def split(text):
    """The modules of a topic's program, as the chunks of its library and of its main crate."""
    library, main = [], []
    for chunk in re.split(r"(?m)^(?=(?:pub )?mod (?:part|case)\d+ )", text):
        if chunk.strip():
            name = re.match(r"(?:pub )?mod (\w+)", chunk)[1]
            (library if chunk.startswith("pub ") else main).append((name, chunk.rstrip().split("\n")))
    return library, main


def accepted(build, folder, name, source, below):
    """Writes a crate, and drops what the compiler refuses until it accepts the rest."""
    crate = build.crate(ROOT, str(folder.relative_to(ROOT)), name)
    path = folder / f"{name}.rt"
    options = [it for crate in below for it in ("--interface", f"{crate.out}.interface", "--codegen-interface", f"{crate.out}.codegen-interface")]

    def errors(step, source):
        """What the compiler says of a step, and the lines that it names."""
        path.write_text(source.text())
        outputs = [folder / f"{name}.trial{it}" for it in ((".rtb", ".rtg") if step == "bodies" else ("",))]
        command = [build.compiler, step, *crate.words(), "--library-crates", ",".join(rattle.LIBRARY), "--output", outputs[0]]
        command += [*(["--export-output", outputs[1]] if step == "bodies" else []), *options, path]
        done = subprocess.run([str(it) for it in command], capture_output=True, text=True, errors="replace", cwd=ROOT)
        for it in outputs:
            it.unlink(missing_ok=True)
        lines = {int(it) for it in re.findall(rf"--> {re.escape(str(path))}:(\d+):", done.stderr)}
        return (done.stderr or "it crashed", sorted(lines)) if done.returncode else ("", [])

    for step in ("interface", "codegen-interface", "mir", "bodies"):
        for _ in range(400):
            text, lines = errors(step, source)
            if not text:
                break
            if lines == [1]:
                # The error has no place of its own. This finds the first case whose addition brings it.
                numbers = sorted({int(it) for it in re.findall(r"(?:part|case)(\d+)", " ".join(source.names()))})
                low, high = 0, len(numbers)
                while high - low > 1:
                    middle = (low + high) // 2
                    trial = Source([(it, list(lines)) for it, lines in source.chunks])
                    trial.drop_cases(numbers[middle:])
                    low, high = (low, middle) if errors(step, trial)[0] else (middle, high)
                source.drop_cases(numbers[low:high])
            elif not [it for it in lines if source.blank(it)]:
                raise Failure(f"{step}: {text[:600]}")
        else:
            raise Failure(f"{step}: it still has errors")
    return crate


def make(build, generator, folder, topic, seed):
    folder = folder / f"{topic}-{seed}"
    if (folder / "BUILD.bazel").exists():
        return f"{folder.name}: there already"
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    shutil.copy(ROOT / "tests/random/support.rt", folder)
    (folder / "BUILD.bazel").write_text(BUILD_FILE)
    try:
        text = subprocess.run([generator, str(seed), topic], capture_output=True, text=True, check=True).stdout
        library, main = split(text)
        all_cases = [name for name, _ in main if name.startswith("case")]
        support = build.crate(ROOT, str(folder.relative_to(ROOT)), "support")
        build.compile(support)
        below = [*build.below(support), support]

        parts = Source([("top", ["#![dialect(Rust)]"]), *library])
        below.append(accepted(build, folder, "parts", parts, below))
        build.compile(below[-1])

        # A case can't do without its part.
        imports = [(f"import{name}", [f"use parts::{name};"]) for name in sorted(parts.names() - {"top"})]
        calls = [(f"call{name}", ["", f"        {name[4:]} => {name}::run(),", ""]) for name in all_cases]
        chunks = [("top", ["#![dialect(Rust)]"]), *imports, *main, ("top", ["fn main() {", "    match support::start() {"]), *calls]
        app = Source([*chunks, ("top", ["        _ => {}", "    }", "    support::finish();", "}"])])
        known = None
        while known != app.names():
            known = app.names()
            parts_left = {it for it in known if it.startswith("part")} | parts.names()
            app.drop({it for it in all_cases if "part" + it[4:] not in parts_left})
            app.drop({f"call{it}" for it in all_cases if it not in app.names()})
            accepted(build, folder, "app", app, below)
        (folder / "cases").write_text("".join(it[4:] + "\n" for it in all_cases if it in app.names()))
        blanks = sum(it == "" for name, lines in [*library, *main] for it in lines)
        return f"{folder.name}: {len(app.names() & set(all_cases))} cases, without {blanks} of {text.count(chr(10))} lines"
    except BaseException:
        (folder / "BUILD.bazel").unlink()
        raise


def prepare(folder):
    """The files that the topic `files` expects, and no others."""
    (folder / "text").write_text("first\nsecond\n\nlast")
    (folder / "binary").write_bytes(bytes(range(256)) * 40)
    (folder / "empty").write_text("")
    (folder / "folder").mkdir()
    (folder / "folder/long").write_text("0123456789abcdef\n" * 3000)
    for it in ("text", "binary", "empty", "folder/long"):
        (folder / it).chmod(0o644)
    (folder / "folder").chmod(0o755)
    (folder / "link").symlink_to("text")
    (folder / "dangling").symlink_to("nowhere")
    (folder / "loop").symlink_to("loop")


def run_case(program, case, source, seconds):
    with tempfile.TemporaryDirectory(prefix="case") as scratch:
        prepare(pathlib.Path(scratch))
        process = subprocess.Popen(
            [program, case], cwd=scratch, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            env={"PATH": "/usr/bin:/bin", "LANG": "C"}, umask=0o022, start_new_session=True,
        )
        try:
            out, err = process.communicate(timeout=seconds)
            status = process.returncode if process.returncode >= 0 else signal.Signals(-process.returncode).name
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            out, err = process.communicate()
            status = "timeout"
    return [status, *(it.decode(errors="backslashreplace").replace(str(source), "SOURCE") for it in (out[:200_000], err[:20_000]))]


def run_program(build, folder, options, pool):
    crate = build.crate(ROOT, str(folder.relative_to(ROOT)), "app")
    if options.prebuilt:
        name = f"app.linux{options.level}" if options.linux else "app.unproved"
        program = options.prebuilt.resolve() / folder.relative_to(ROOT) / name
    else:
        program = build.cross(crate, options.level) if options.linux else build.program(crate)
    cases = [] if options.build_only else (folder / "cases").read_text().split()
    runs = {case: [pool.submit(run_case, program, case, folder, options.seconds) for _ in range(2)] for case in cases}
    found = {case: [it.result() for it in both] for case, both in runs.items()}
    if options.prebuilt:
        return found
    # A program takes tens of megabytes.
    for it in crate.out.parent.glob("app.*"):
        if not (options.build_only and it == program):
            shutil.rmtree(it) if it.is_dir() else it.unlink()
    return found


def compare(linux, arm):
    same, unstable, endless, differ, missing = 0, 0, 0, [], sorted(linux.keys() ^ arm.keys())
    for program in sorted(linux.keys() & arm.keys()):
        for case, (first, second) in linux[program].items():
            if first != second:
                unstable += 1
                continue
            other = next((it for it in arm[program][case] if it != first), None)
            if other is None:
                same += 1
                continue
            if first[0] == "SIGTRAP" and all(it[0] in ("SIGTRAP", "timeout") and it[1:] == first[1:] for it in arm[program][case]):
                endless += 1
                continue
            differ.append(f"{program} {case}")
            print(f"DIFFERS {program} case {case}")
            for what, a, b in zip(("status", "output", "errors"), first, other):
                if a != b:
                    a, b = str(a).split("\n"), str(b).split("\n")
                    at = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
                    print(f"  {what}, line {at + 1}\n    linux: {' | '.join(a[at:at + 2])[:300]}\n    arm:   {' | '.join(b[at:at + 2])[:300]}")
    print(f"{same} cases are the same, {len(differ)} differ, {unstable} aren't stable on Linux, {endless} recurse for too long")
    if missing:
        print(f"{len(missing)} programs are in one log only: {' '.join(missing[:10])}")
    return not differ


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("what", choices=["make", "run", "compare"])
    parser.add_argument("paths", nargs="+", type=pathlib.Path)
    parser.add_argument("--topics", default=",".join(TOPICS))
    parser.add_argument("--seeds", default="1-5")
    parser.add_argument("--linux", action="store_true")
    parser.add_argument("--level", default="")
    parser.add_argument("--build-only", action="store_true")
    parser.add_argument("--prebuilt", type=pathlib.Path)
    parser.add_argument("--seconds", default=60, type=int)
    parser.add_argument("--jobs", default=os.cpu_count() or 4, type=int)
    options = parser.parse_args()

    if options.what == "compare":
        sys.exit(not compare(*(json.loads(it.read_text()) for it in options.paths)))

    folder = options.paths[0].resolve()
    if ROOT not in folder.parents:
        sys.exit(f"error: {folder} isn't inside {ROOT}")
    os.environ["JOBS"] = "2"
    build = rattle.Build()
    failed = 0
    with concurrent.futures.ThreadPoolExecutor(options.jobs) as programs, concurrent.futures.ThreadPoolExecutor(options.jobs) as cases:
        if options.what == "make":
            generator = build.crate(ROOT, "tests/random", "random_program")
            generator = build.cross(generator) if platform.machine() == "x86_64" else build.program(generator)
            first, _, last = options.seeds.partition("-")
            seeds = range(int(first), int(last or first) + 1)
            work = {programs.submit(make, build, generator, folder, topic, seed): f"{topic}-{seed}" for seed in seeds for topic in options.topics.split(",")}
        else:
            log = options.paths[1]
            found = json.loads(log.read_text()) if log.exists() else {}
            folders = [it.parent for it in sorted(folder.glob("*/cases")) if it.parent.name not in found]
            work = {programs.submit(run_program, build, it, options, cases): it.name for it in folders}
        for it in concurrent.futures.as_completed(work):
            try:
                result = it.result()
                if options.what == "run":
                    found[work[it]] = result
                    if not options.build_only:
                        log.write_text(json.dumps(found))
                    result = f"{work[it]}: {len(result)} cases"
                print(result, flush=True)
            except Exception as why:
                failed += 1
                print(f"FAILED {work[it]}: {str(why)[:700]}", flush=True)
    print(f"{len(work) - failed} programs, {failed} FAILED")
    sys.exit(failed > 0)


if __name__ == "__main__":
    main()
