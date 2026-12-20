#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only

"""Runs the tests that aren't programs, with a compiler for this machine.

    others.py [--compiler FILE] [--jobs N] [PACKAGE...]
    others.py --linux [--build-only] [--hashes FILE] ...

These are `errors_test` rules, where the compiler has to refuse a file with exactly the expected message,
`rattle_test` rules, which run the #[test] functions of a crate, and the compiler's tests that run a program on
files. Tests that need AnTT or other Rust linked in are skipped.

With --linux, it builds the `rattle_test` rules' programs for x86-64 Linux, and runs no other tests. As in
programs.py, --build-only is for a Mac, and the hashes show whether it and Linux write the same bytes.

A PACKAGE is a folder with a BUILD.bazel, or one that has some below it. The default is all that have such tests.
"""

import argparse
import concurrent.futures
import difflib
import os
import pathlib
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))
import rattle  # noqa: E402
from rattle import ROOT, Failure  # noqa: E402


def with_gnu_tools():
    """The environment for `run_tests.sh`, which is for GNU's tools. On a Mac, Homebrew has them in folders of their own."""
    if sys.platform != "darwin":
        return dict(os.environ)
    folders = []
    for package in ("coreutils", "gnu-sed"):
        done = subprocess.run(["brew", "--prefix", package], capture_output=True, text=True, env={**os.environ, "PATH": os.environ["PATH"] + ":/opt/homebrew/bin"})
        folders.append(done.stdout.strip() + "/libexec/gnubin")
        if not os.path.isdir(folders[-1]):
            raise Failure("this needs `brew install coreutils gnu-sed`")
    return {**os.environ, "PATH": ":".join([*folders, os.environ["PATH"]])}


def run_error_test(build, package, test):
    """Does as `_errors_test` in tests/defs.bzl."""
    folder = ROOT / package
    source, expected = folder / test["src"], folder / test["expected"]
    with_constants = test.get("const_eval", True)
    command = [build.compiler, *(["object", "--baseline"] if with_constants else ["interface"]), "--crate-name", "app", "--output", "/dev/null"]
    deps = [build.crate(*build.resolve(it, ROOT, package)) for it in test.get("deps", ())]
    command += [] if deps else ["--library-crates", "app"]
    for it in deps:
        build.compile(it)
        command += ["--interface", f"{it.out}.interface"]
        command += ["--codegen-interface", f"{it.out}.codegen-interface"] if with_constants else []
    done = subprocess.run([str(it) for it in [*command, source.name]], cwd=source.parent, capture_output=True, text=True, timeout=600)
    if done.returncode != 1:
        raise Failure(f"status {done.returncode}, not 1; {done.stderr[:300]}")
    if done.stderr != expected.read_text():
        lines = difflib.unified_diff(expected.read_text().splitlines(), done.stderr.splitlines(), "expected", "found", lineterm="", n=0)
        raise Failure("another message:\n" + "\n".join(list(lines)[:12]))
    return "refused, as expected"


def run_unit_tests(build, package, test, options=None, hashes=None):
    crate = build.crate(*build.resolve(test["crate"], ROOT, package))
    build.compile(crate)
    for_this = build.cross if options else build.program
    harnesses = [for_this(build.crate(ROOT, package, it)) for it in test["harnesses"]]
    if options:
        hashes.update({f"//{package}:{it}": build.hash(program) for it, program in zip(test["harnesses"], harnesses)})
        if options.build_only:
            return "built"
    command = ["bash", ROOT / "bazel/run_tests.sh", *harnesses, f"{crate.out}.test-list", *test["arguments"]]
    done = subprocess.run([str(it) for it in command], cwd=ROOT, capture_output=True, text=True, errors="replace", env=build.once("tools", with_gnu_tools))
    lines = done.stdout.splitlines() or [f"no output; {done.stderr[:300]}"]
    if done.returncode:
        raise Failure("\n".join([lines[-1], *(it for it in lines if it.startswith("FAILED"))][:12]))
    return lines[-1]


def run_on_files(build, package, test):
    program = build.program(build.crate(*build.resolve(test["program"], ROOT, package)))
    done = subprocess.run([str(program), *test["arguments"]], cwd=ROOT, capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=600)
    if done.returncode:
        raise Failure(f"status {done.returncode}; {(done.stdout + done.stderr)[-600:]}")
    return (done.stdout.splitlines() or ["status 0"])[-1]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--compiler", default=rattle.NATIVE / "rattle", type=pathlib.Path)
    parser.add_argument("--jobs", default=os.cpu_count() or 4, type=int)
    parser.add_argument("--linux", action="store_true")
    parser.add_argument("--build-only", action="store_true")
    parser.add_argument("--hashes", type=pathlib.Path)
    parser.add_argument("packages", nargs="*", default=["tests", "library", "examples", "compiler", "tools"])
    options = parser.parse_args()
    os.environ["JOBS"] = "2"

    build = rattle.Build(options.compiler.resolve())
    tests = []
    for start in options.packages:
        for file in sorted((ROOT / start).rglob("BUILD.bazel")):
            package = str(file.parent.relative_to(ROOT))
            try:
                read = build.package(ROOT, package)
            except Exception as why:
                print(f"UNREAD  //{package}: {why}")
                continue
            tests += [(run_error_test, package, it) for it in read.error_tests]
            tests += [(run_unit_tests, package, it) for it in read.unit_tests]
            tests += [(run_on_files, package, it) for it in read.file_tests]

    hashes = {}
    if options.linux:
        tests = [it for it in tests if it[0] is run_unit_tests]

    def run(it):
        run_test, package, test = it
        try:
            if options.linux:
                return "ok", run_unit_tests(build, package, test, options, hashes)
            return "ok", run_test(build, package, test)
        except Exception as why:
            if str(why).startswith("skipped: "):
                return "skipped", str(why)[len("skipped: ") :]
            return "FAILED", str(why) if isinstance(why, Failure) else f"{type(why).__name__}: {why}"

    counts = {"ok": 0, "skipped": 0, "FAILED": 0}
    with concurrent.futures.ThreadPoolExecutor(options.jobs) as pool:
        for (_, package, test), (kind, why) in zip(tests, pool.map(run, tests)):
            counts[kind] += 1
            print(f"{kind:8}//{package}:{test['name']}: {why}", flush=True)
    if options.hashes:
        options.hashes.write_text("".join(f"{digest}  {name}\n" for name, digest in sorted(hashes.items())))
    print(", ".join(f"{count} {kind}" for kind, count in counts.items()))
    return counts["FAILED"] > 0


if __name__ == "__main__":
    sys.exit(main())
