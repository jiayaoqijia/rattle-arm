#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only

"""Builds, runs and proves Rattle crates on an Apple silicon Mac or on Linux for ARM, without Bazel.

    rattle.py build TARGET...            compile programs for this machine, with no proofs
    rattle.py run TARGET [ARGUMENT...]   build a program and run it
    rattle.py check TARGET [OPTION...]   prove a crate as you edit it, like `bazel run TARGET.dev`.
                                         OPTION goes to the theorem step, as in `--only PREFIX`
    rattle.py verdict TARGET             prove a program and all the crates below it, and compile the MIR
                                         that this verified
    rattle.py cross [-O3] TARGET...      compile programs for Linux on x86-64, with no proofs

A TARGET is a label like //tests/programs/cat, a package's folder, or one .rt file, which may use std. It
reads BUILD.bazel files as Python, which Starlark nearly is, and knows only Rattle's own rules.

Proofs run one at a time, since the library's take up to 8 GB. With more memory, set PROOFS to how many may.

A verdict is about the program's MIR, under the model of Linux on x86-64. No theorem covers the ARM
executable: macos/mirc, clang, macos/runtime and the system are trusted to run that MIR as the model says.
"""

import collections
import concurrent.futures
import fcntl
import hashlib
import json
import os
import pathlib
import shutil
import subprocess
import sys
import threading
import time

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent
LIBRARY = ["core", "os", "access", "heap", "global", "alloc", "std"]
NATIVE = ROOT / "build/native"


class Failure(Exception):
    pass


# ---- Build files


class Names(dict):
    """The variables of a build file. A rule that isn't known does nothing."""

    def __missing__(self, name):
        return lambda *args, **kwargs: None


def matches(folder, include, exclude=(), **_):
    """What `glob` finds, as paths from the folder."""

    def find(patterns):
        found = set()
        for pattern in patterns:
            # For Python before 3.13, a last `**` matches only folders.
            pattern = pattern + "/*" if pattern.endswith("**") else pattern
            found |= {str(it.relative_to(folder)) for it in folder.glob(pattern) if it.is_file()}
        return found

    return sorted(find(include) - find(exclude))


class Package:
    """A folder's crates, programs and C libraries."""

    def __init__(self, workspace, folder):
        self.folder = workspace / folder
        self.crates, self.programs, self.c, self.logics, self.made, self.aliases = {}, [], {}, {}, {}, {}
        self.unit_tests, self.error_tests, self.file_tests = [], [], []
        file = self.folder / "BUILD.bazel"
        if not file.exists():
            raise Failure(f"{self.folder} has no BUILD.bazel")
        builtins = __builtins__ if isinstance(__builtins__, dict) else vars(__builtins__)
        self.names = names = Names(
            load=self.load,
            alias=self.alias,
            rattle_test=self.unit_test,
            printed_crate=self.printed_crate,
            runfile=lambda path: path,
            errors_test=lambda **test: self.error_tests.append(test),
            rattle_library=self.library,
            rattle_binary=self.binary,
            program_test=self.program,
            cc_library=self.c_library,
            logic=self.logic,
            genrule=self.generated,
            glob=lambda include, exclude=(), **options: matches(self.folder, include, exclude),
            # No flag is set, so each choice is the default one.
            select=lambda cases: cases.get("//conditions:default", next(iter(cases.values()))),
            PANICKED=132,
            OVERFLOWED=133,
            LIMITS=[],
        )
        plain = ("dict", "enumerate", "len", "list", "max", "min", "range", "reversed", "sorted", "str", "tuple", "zip")
        names["__builtins__"] = {key: builtins[key] for key in plain}
        exec(compile(file.read_text(), str(file), "exec"), names)

    def load(self, label, *names, **_):
        """Reads constants, such as a PROCESSOR, from a .bzl file of Rattle's. The rules are those above."""
        wanted = [it for it in names if it.isupper() and it not in self.names]
        if not wanted:
            return
        folder, _, file = label.rpartition("//")[2].partition(":")
        path = (ROOT / folder if "//" in label else self.folder) / file
        loaded = Names(self.names)
        exec(compile(path.read_text(), str(path), "exec"), loaded)
        self.names.update({it: loaded[it] for it in wanted})

    def alias(self, name, actual, **_):
        self.aliases[name] = actual

    def root(self, stem, options):
        if "root" in options:
            return options["root"]
        return stem + (".rs" if (self.folder / (stem + ".rs")).exists() else ".rt")

    def library(self, name, deps=(), uses_core=True, **options):
        core = ["@rattle//library/core"] if uses_core else []
        self.add(name, {**options, "root": self.root("src/lib", options), "deps": core + list(deps), "is_program": False})

    def binary(self, name, deps=(), **options):
        deps = ["@rattle//library/core", *deps]
        self.add(name, {**options, "root": self.root("src/main", options), "deps": deps, "is_program": True})

    def add(self, name, options):
        """Adds a crate, and NAME.tests, which is the same one with its tests."""
        own = {"keeps_tests": True, "is_program": False, "sliced": False}
        own["deps"] = options["deps"] + list(options.pop("test_deps", ()))
        own["unproved"] = [*options.get("unproved", ()), *options.pop("unproved_tests", ())]
        self.crates[name] = options
        self.crates[name + ".tests"] = {**options, **own}

    def printed_crate(self, name, deps, **options):
        """Declares a crate whose text AnTT computes, which the bootstrap writes to a folder of its own."""
        root = ROOT / "build" / self.folder.relative_to(ROOT) / "src/lib.rt"
        if not root.exists():
            raise Failure(f"{root} doesn't exist; macos/build.sh makes it")
        self.library(name, deps, root=str(root), logic=options["logic"])

    def unit_test(self, name, crate, args=(), **options):
        """Declares the two programs that run a crate's tests, as `rattle_test` does."""
        repository, slashes, rest = crate.rpartition("//")
        folder, colon, own = rest.partition(":")
        crate = repository + slashes + folder + ":" + (own or folder.rsplit("/", 1)[-1]) + ".tests"
        harnesses = []
        for suffix, root in (("_harness", "plain"), ("_io_harness", "with_io")):
            harnesses.append(name.replace(".", "_") + suffix)
            options["root"] = f"//bazel/harness:{root}.rt"
            self.crates[harnesses[-1]] = {**options, "deps": ["@rattle//library/core", crate, "@rattle//library/std"], "is_program": True}
        self.unit_tests.append({"name": name, "crate": crate, "harnesses": harnesses, "arguments": args, "options": options})

    def program(self, name, status=0, input=None, output=None, arguments=(), variables=None, signal=None, loopback=False, ulimits=("-s 8192",), **options):
        if "program" in options:
            # Another rule of this name, in compiler/typeck/tests, runs a program from elsewhere on some files.
            self.file_tests.append({"name": name, "program": options["program"], "arguments": options.get("args", ())})
            return
        for of_test in ("interpret", "optimize_too"):
            options.pop(of_test, None)
        self.binary(name, **options)
        self.programs.append(dict(name=name, status=status, input=input, output=output, arguments=arguments, variables=variables or {}, signal=signal, loopback=loopback, ulimits=ulimits, options=options))

    def c_library(self, name, srcs=(), copts=(), deps=(), **_):
        self.c[name] = {"srcs": srcs, "copts": copts, "deps": deps}

    def generated(self, name, outs=(), cmd="", srcs=(), **_):
        for it in outs:
            self.made[it] = {"outs": outs, "cmd": cmd, "srcs": srcs}

    def logic(self, name, libraries, base=None, **_):
        below = self.logics[base.lstrip(":")] if base else {}
        self.logics[name] = {**below, **{library: label for label, library in libraries.items()}}


class Crate:
    """A crate, or with a `file`, one that is only that file."""

    def __init__(self, workspace, package, name, options, folder):
        self.workspace, self.package, self.name, self.options, self.folder = workspace, package, name, options, folder
        self.short = name.partition(".")[0]
        self.is_library = workspace == ROOT and package == f"library/{self.short}"
        self.is_program = options["is_program"]
        self.out = output_folder(workspace) / (package or "_") / name

    def __str__(self):
        return f"//{self.package}:{self.name}"

    def root(self):
        label = self.options["root"]
        if "//" not in label:
            return self.folder / label.lstrip(":")
        package, _, file = label.rpartition("//")[2].partition(":")
        return ROOT / package / file

    def files(self, folder, attribute):
        """The pairs of a file's name for the prover and its path, of specs/ or of proofs/."""
        given = self.options.get(attribute)
        if given is None:
            patterns = ["specs/**/*.antt", "lemmas/**/*.antt"] if folder == "specs" else ["proofs/**/*.antt"]
            given = matches(self.folder, patterns)
        pairs = []
        for it in given:
            it = it.lstrip(":")
            name = "Lemmas/" + it[len("lemmas/") :] if it.startswith("lemmas/") else it
            pairs.append((name[len(folder) + 1 :] if name.startswith(folder + "/") else name, self.folder / it))
        return pairs

    def specs(self):
        """The files that the contracts step reads, with the proofs that give its impls' members."""
        impls = [it for it in self.files("proofs", "proofs") if it[0] == "Impls.antt" or it[0].startswith("Impls/")]
        return self.files("specs", "specs") + [("../proofs/" + name, path) for name, path in impls]

    def words(self):
        """The options that name the crate and its conditions."""
        options, words = self.options, ["--crate-name", self.short]
        for feature in options.get("crate_features", ()):
            words += ["--feature", f"{self.short}/{feature}"]
        if not options.get("debug_assertions", True):
            words += ["--no-debug-assertions", self.short]
        if options.get("crate_edition"):
            words += ["--edition", f"{self.short}/{options['crate_edition']}"]
        for variable, value in options.get("crate_env", {}).items():
            words += ["--env", f"{self.short}/{variable}={value}"]
        return words + (["--tests"] if options.get("keeps_tests") else [])

    def sources(self):
        """All that its compilation may read: its package's src/, its root's folder and its `srcs`."""
        root = self.root()
        if self.options.get("is_file"):
            return [root]
        found = {it for folder in {self.folder / "src", root.parent} if folder != self.folder for it in folder.rglob("*") if it.is_file()}
        for it in self.options.get("srcs", ()):
            path = ROOT / it.rpartition("//")[2].replace(":", "/") if "//" in it else self.folder / it.lstrip(":")
            found |= {path} if path.is_file() else set()
        return sorted(found | {root})


def output_folder(workspace):
    return NATIVE / "out" if workspace == ROOT else workspace / "build/rattle-native"


# ---- Steps


class Build:
    def __init__(self, compiler=NATIVE / "rattle", mirc=ROOT / "build/mirc/release/mirc", verbose=False):
        self.compiler, self.mirc, self.verbose = pathlib.Path(compiler), pathlib.Path(mirc), verbose
        if not self.compiler.exists():
            raise Failure(f"{self.compiler} doesn't exist; macos/build.sh makes it")
        self.lock, self.futures, self.hashes, self.packages = threading.Lock(), {}, {}, {}
        # One lock for each output, since two tests may share a program.
        self.making = collections.defaultdict(threading.Lock)
        # Two builds at once would replace each other's files, as with different compilers. This is held until
        # the process ends or becomes the program that it built.
        NATIVE.mkdir(parents=True, exist_ok=True)
        self.only = open(NATIVE / "out.lock", "w")
        try:
            fcntl.flock(self.only, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            print("waiting for another build to end ..", file=sys.stderr)
            fcntl.flock(self.only, fcntl.LOCK_EX)
        # More flags for clang when it compiles and links a program.
        self.flags = []
        # A proof takes gigabytes of memory, and many threads.
        self.proving = threading.Semaphore(int(os.environ.get("PROOFS", 1)))

    # -- Targets

    def package(self, workspace, folder):
        with self.lock:
            key = (workspace, folder)
            if key not in self.packages:
                self.packages[key] = Package(workspace, folder)
            return self.packages[key]

    def resolve(self, label, workspace, package):
        """The workspace, package and name of a label."""
        repository, slashes, rest = label.rpartition("//")
        if not slashes:
            return workspace, package, label.lstrip(":")
        folder, _, name = rest.partition(":")
        if repository.lstrip("@") == "rattle" or workspace == ROOT:
            workspace = ROOT
        elif repository:
            raise Failure(f"{label} is in another repository, which this script can't find")
        return workspace, folder, name or folder.rsplit("/", 1)[-1]

    def crate(self, workspace, package, name):
        read = self.package(workspace, package)
        if name in read.aliases:
            return self.crate(*self.resolve(read.aliases[name], workspace, package))
        if name not in read.crates:
            raise Failure(f"no crate //{package}:{name} that this script knows")
        return Crate(workspace, package, name, read.crates[name], read.folder)

    def target(self, text):
        """The crate that a user's word means."""
        path = pathlib.Path(text).resolve()
        if path.is_file() and path.suffix in (".rt", ".rs"):
            name = path.stem if path.stem != "main" else (path.parent.parent if path.parent.name == "src" else path.parent).name
            name = "".join(it if it.isalnum() else "_" for it in name)
            options = {"root": path.name, "deps": ["@rattle//library/core", "@rattle//library/std"], "is_program": True, "is_file": True}
            options.update(specs=[], proofs=[])
            return Crate(path.parent, "", name, options, path.parent)
        workspace = next((it for it in [pathlib.Path.cwd(), *pathlib.Path.cwd().parents] if (it / "MODULE.bazel").exists()), ROOT)
        if "//" in text:
            return self.crate(*self.resolve(text, workspace, ""))
        folder, _, name = text.partition(":")
        path = pathlib.Path(folder or ".").resolve()
        workspace = next((it for it in [path, *path.parents] if (it / "MODULE.bazel").exists()), workspace)
        if workspace not in [path, *path.parents]:
            raise Failure(f"{text} is neither a target nor a file")
        return self.crate(workspace, "" if path == workspace else str(path.relative_to(workspace)), name or path.name)

    def dependencies(self, crate):
        return [self.crate(*self.resolve(it, crate.workspace, crate.package)) for it in crate.options["deps"]]

    def below(self, crate):
        """The crates below one, each after its own dependencies."""
        found = {}

        def visit(it):
            if str(it.out) not in found:
                for dependency in self.dependencies(it):
                    visit(dependency)
                found[str(it.out)] = it

        for dependency in self.dependencies(crate):
            visit(dependency)
        return list(found.values())

    # -- Running

    def hash(self, path):
        """A file's hash, which is computed again only if its time or size changes."""
        path = pathlib.Path(path)
        stat = path.stat()
        known = self.hashes.get(path)
        if known and known[0] == (stat.st_mtime_ns, stat.st_size):
            return known[1]
        digest = hashlib.sha256()
        with open(path, "rb") as file:
            for block in iter(lambda: file.read(1 << 20), b""):
                digest.update(block)
        self.hashes[path] = ((stat.st_mtime_ns, stat.st_size), digest.hexdigest())
        return digest.hexdigest()

    def once(self, key, make):
        """Makes something once, however many threads ask for it."""
        with self.lock:
            future = self.futures.get(key)
            is_mine = future is None
            if is_mine:
                future = self.futures[key] = concurrent.futures.Future()
        if is_mine:
            try:
                future.set_result(make())
            except BaseException as why:
                future.set_exception(why)
        return future.result()

    def run(self, command, **options):
        if self.verbose:
            print("+", *command, file=sys.stderr)
        done = subprocess.run([str(it) for it in command], capture_output=True, text=True, errors="replace", **options)
        if done.returncode != 0:
            text = (done.stderr + done.stdout).strip() or f"it ended with status {done.returncode}"
            raise Failure(f"{pathlib.Path(str(command[0])).name} {command[1]}: {text}")
        return done

    def step(self, output, command, files, keys, others=(), is_proof=False, note=None):
        """Runs a step if its output isn't there for the same command, files and earlier steps. Gives its key."""
        output = pathlib.Path(output)
        with self.lock:
            making = self.making[output]
        with making:
            return self.step_now(output, command, files, keys, others, is_proof, note)

    def step_now(self, output, command, files, keys, others, is_proof, note):
        about = [[str(it) for it in command], [(str(it), self.hash(it)) for it in files], list(keys), self.hash(command[0])]
        key = hashlib.sha256(json.dumps(about).encode()).hexdigest()
        record = output.with_name(output.name + ".key")
        if record.exists() and record.read_text() == key and all(pathlib.Path(it).exists() for it in (output, *others)):
            return key
        output.parent.mkdir(parents=True, exist_ok=True)
        record.unlink(missing_ok=True)
        if is_proof:
            with self.proving:
                start = time.time()
                if note:
                    print(f"  {note} ..", file=sys.stderr, flush=True)
                # The prover trusts the cache beside its output, so a verdict starts with none.
                shutil.rmtree(output.with_name(output.name + ".cache"), ignore_errors=True)
                self.run(command, cwd=ROOT)
                shutil.rmtree(output.with_name(output.name + ".cache"), ignore_errors=True)
                if note:
                    print(f"  {note}: {time.time() - start:.0f} s", file=sys.stderr, flush=True)
        else:
            self.run(command, cwd=ROOT)
        record.write_text(key)
        return key

    # -- Compiling

    def compile(self, crate):
        """Writes a crate's interfaces and MIR, after those below it. Gives their keys by step."""
        return self.once(("compile", crate.out), lambda: self.compile_now(crate))

    def compile_now(self, crate):
        interfaces, keys = [], []
        for it in self.dependencies(crate):
            below = self.compile(it)
            interfaces += ["--interface", f"{it.out}.interface", "--codegen-interface", f"{it.out}.codegen-interface"]
            keys += [below["interface"], below["codegen-interface"]]
        files, made = crate.sources(), {}
        for step in ("interface", "codegen-interface", "mir", *(["test-list"] if crate.options.get("keeps_tests") else [])):
            command = [self.compiler, step, *crate.words(), "--library-crates", ",".join(LIBRARY)]
            made[step] = self.step(f"{crate.out}.{step}", [*command, "--output", f"{crate.out}.{step}", *interfaces, crate.root()], files, keys)
        return made

    def c_files(self, label, workspace, package):
        """The sources and options of a C library, and of those below it."""
        workspace, package, name = self.resolve(label, workspace, package)
        read = self.package(workspace, package)
        if name not in read.c:
            raise Failure(f"no C library {label} that this script knows")
        library = read.c[name]
        # clang for ARM has no code model by the name that x86-64's files ask for.
        own = [read.folder / it.lstrip(":") for it in library["srcs"]]
        own += [it for it in library["copts"] if not it.startswith("-mcmodel")]
        return own + [it for dep in library["deps"] for it in self.c_files(dep, workspace, package)]

    def program(self, crate, mir=None, key=None):
        """Compiles a program for this machine, from its crates' MIR or from what a verdict wrote. Gives its path."""
        if not crate.is_program:
            raise Failure(f"{crate} is a library, so it can't be run")
        if not self.mirc.exists():
            raise Failure(f"{self.mirc} doesn't exist; macos/build.sh makes it")
        crates, foreign = [*self.below(crate), crate], []
        for it in crates:
            if it.options.get("rust_deps"):
                raise Failure(f"skipped: {it} calls Rust, which this script can't link")
            foreign += [file for dep in it.options.get("cc_deps") or () for file in self.c_files(dep, it.workspace, it.package)]
        if mir is None:
            keys = [self.compile(it)["mir"] for it in crates]
            mir = [f"{it.out}.mir" for it in crates]
            # mirc assumes what the next step on Linux checks, such as that no type contains itself.
            for it in crates:
                self.bodies(it)
        else:
            keys, mir = [key], [mir]
        executable = crate.out.with_name(crate.out.name + (".verified" if key else ".unproved"))
        own = [self.mirc, HERE / "compile-c.sh", *sorted((HERE / "runtime").iterdir())]
        files = own + [it for it in foreign if isinstance(it, pathlib.Path)]
        folder = executable.with_name(executable.name + ".c")

        # Both steps are one, as only the executable is kept.
        script = 'set -e; rm -rf "$1"; mkdir -p "$1"; "$2" "${@:5:$4}"; bash "$3" "$1" "$0" "${@:5+$4}"; rm -rf "$1"'
        what = ["program", folder, *mir] if key else ["crate", crate.short, folder, *mir]
        command = ["/bin/bash", "-c", script, executable, folder, self.mirc, HERE / "compile-c.sh", len(what), *what, *foreign, *self.flags]
        level = os.environ.get("OPTIMIZE")
        self.step(executable, command, files, [*keys, *([level] if level else [])])
        return executable

    def object(self, crate, level):
        """Compiles a crate's machine code for Linux, as Bazel does: the library at O3, and the rest at a level."""
        return self.once(("object", crate.out, level), lambda: self.object_now(crate, level))

    def bodies(self, crate):
        return self.once(("bodies", crate.out), lambda: self.bodies_now(crate))

    def bodies_now(self, crate):
        interfaces, keys = [], []
        for it in self.dependencies(crate):
            below = self.compile(it)
            interfaces += ["--interface", f"{it.out}.interface", "--codegen-interface", f"{it.out}.codegen-interface"]
            keys += [below["interface"], below["codegen-interface"]]
        command = [self.compiler, "bodies", *crate.words(), "--library-crates", ",".join(LIBRARY), "--output", f"{crate.out}.rtb"]
        command += ["--export-output", f"{crate.out}.rtg", *interfaces, crate.root()]
        return self.step(f"{crate.out}.rtb", command, crate.sources(), keys, [f"{crate.out}.rtg"])

    def object_now(self, crate, level):
        level = "-O3" if crate.is_library else level
        below = self.below(crate)
        keys = [self.bodies(it) for it in [*below, crate]]
        output = f"{crate.out}{level}.rts"
        command = [self.compiler, "object", *crate.words(), "--library-crates", ",".join(LIBRARY), "--output", output, *([level] if level else [])]
        command += [f"{crate.out}.rtb", *(f"{it.out}.{'rtb' if level else 'rtg'}" for it in below)]
        return output, self.step(output, command, [], keys)

    def cross(self, crate, level=""):
        """Compiles a program for Linux on x86-64 with the compiler's own backend. Gives its path."""
        if not crate.is_program:
            raise Failure(f"{crate} is a library, so it can't be run")
        crates = [*self.below(crate), crate]
        for it in crates:
            if it.options.get("cc_deps") is not None or it.options.get("rust_deps") is not None:
                raise Failure(f"skipped: {it} calls foreign code, and only Linux can link that")
        objects = [self.object(it, level) for it in crates]
        output = crate.out.with_name(f"{crate.out.name}.linux{level}")
        command = [self.compiler, "link", "--unproved", "--library-crates", ",".join(LIBRARY), "--crate-name", crate.short, "--output", output]
        for name in ("stack_size", "table_space"):
            if crate.options.get(name):
                command += ["--" + name.replace("_", "-"), crate.options[name]]
        self.step(output, [*command, *(it[0] for it in objects)], [], [it[1] for it in objects])
        output.chmod(0o755)
        return output

    # -- Proving

    def logic(self, name):
        """Checks the logic's libraries. Gives the options that name them, and the key."""
        return self.once(("logic", name), lambda: self.logic_now(name))

    def logic_now(self, name):
        package = self.package(ROOT, "bazel")
        folder = NATIVE / "out/logic" / name
        folder.mkdir(parents=True, exist_ok=True)
        lines, options, files = [], [], []
        for library, label in package.logics[name].items():
            sources = logic_folder(label)
            paths = sorted(str(it.relative_to(sources)) for it in sources.rglob("*.antt"))
            if not paths:
                raise Failure(f"the logic's library {label} isn't at {sources}; macos/build.sh makes the generated one")
            lines.append(self.run(["bash", ROOT / "bazel/hash_library.sh", library, sources, *paths]).stdout)
            options += ["--logic", f"{library}={sources}"]
            files += [sources / it for it in paths]
        hashes = folder / "hashes"
        if not hashes.exists() or hashes.read_text() != "".join(lines):
            hashes.write_text("".join(lines))
        options = ["--logic-hashes", hashes, *options]
        command = [self.compiler, "logic", "--crate-name", "logic", "--output", folder / "checked", "--threads", threads(), *options]
        key = self.step(folder / "checked", command, files, [], is_proof=True, note="the logic")
        return ["--checked-logic", folder / "checked", *options], key

    def prover(self, step, crate, logic="logic", is_fixed=True):
        """The start of a prover's command for a crate, and the key of its logic."""
        options, key = self.logic(logic)
        command = [self.compiler, step, *crate.words(), *options, "--threads", threads()]
        depth = crate.options.get("needs_type_depth", -1)
        if is_fixed and depth >= 0:
            command += ["--max-type-depth", depth]
        for axiom in crate.options.get("axioms", ()):
            command += ["--axiom", axiom]
        return command, key

    def about_dependencies(self, crate):
        """What a crate's proofs read of those below it, with the keys of the steps that made that."""
        words, keys = [], []
        for it in self.dependencies(crate):
            made = self.compile(it)
            words += ["--interface", f"{it.out}.interface", "--codegen-interface", f"{it.out}.codegen-interface"]
            keys += [made["interface"], made["codegen-interface"]]
        # No crate passes on the standard library's contracts.
        read = {str(it.out): it for it in [*self.below(crate)] if it.is_library}
        read.update({str(it.out): it for it in self.dependencies(crate)})
        for it in read.values():
            keys.append(self.contracts(it))
            words += ["--contracts", f"{it.out}.contracts"]
        return words, keys

    def contracts(self, crate):
        return self.once(("contracts", crate.out), lambda: self.contracts_now(crate))

    def contracts_now(self, crate):
        self.refuse_unproved(crate)
        command, key = self.prover("contracts", crate)
        library = [it.short for it in [*self.below(crate), crate] if it.is_library]
        command += ["--library-crates", ",".join(library)] if library else []
        words, keys = self.about_dependencies(crate)
        specs = crate.specs()
        words += [word for name, path in specs for word in ("--antt", f"{name}={path}")]
        output = f"{crate.out}.contracts"
        others = [output + it for it in (".below", ".layouts", ".records")]
        command = [*command, *words, "--output", output, "--untracked", crate.root()]
        files = crate.sources() + [it[1] for it in specs]
        return self.step(output, command, files, [key, *keys], others, is_proof=True, note=f"{crate.short}'s contracts")

    def theorem_command(self, crate, is_shared):
        self.refuse_unproved(crate)
        command, key = self.prover("theorem", crate)
        # Only a crate of the library has to say so.
        command += ["--library-crates", crate.short] if crate.is_library else []
        words, keys = self.about_dependencies(crate)
        specs, proofs = crate.specs(), crate.files("proofs", "proofs")
        if crate.options.get("processor"):
            command += ["--processor", crate.options["processor"]]
        command += [word for it in crate.options.get("unproved", ()) for word in ("--unproved-module", it)]
        words += [word for name, path in proofs for word in ("--antt", f"{name}={path}")]
        if is_shared:
            keys.append(self.contracts(crate))
            words += ["--contracts", f"{crate.out}.contracts"]
            command += ["--sliced"] if crate.options.get("sliced") else []
        else:
            words += [word for name, path in specs for word in ("--spec", f"{name}={path}")]
        return [*command, *words, "--untracked"], crate.sources() + [it[1] for it in specs + proofs], [key, *keys]

    def theorem(self, crate):
        return self.once(("theorem", crate.out), lambda: self.theorem_now(crate))

    def theorem_now(self, crate):
        command, files, keys = self.theorem_command(crate, not crate.is_program)
        output = f"{crate.out}.theorem"
        command = [*command, "--output", output, crate.root()]
        return self.step(output, command, files, keys, is_proof=True, note=f"{crate.short}'s theorem")

    def refuse_unproved(self, crate):
        if not crate.options.get("proved", True):
            raise Failure(f"{crate} says `proved = False`, so it has no proofs to check")
        if crate.options.get("logic"):
            raise Failure(f"{crate} adds to the logic, which this script can't do")

    def check(self, crate, options):
        """Proves one crate over a cache that is kept between runs. It gives no verdict."""
        command, _, _ = self.theorem_command(crate, is_shared=False)
        for it in self.below(crate):
            self.contracts(it)
            command += ["--records", f"{it.out}.contracts.records"]
        state = crate.out.with_name(crate.out.name + ".dev")
        state.mkdir(parents=True, exist_ok=True)
        hashes = command[command.index("--logic-hashes") + 1]
        if not (state / "logic").exists() or (state / "logic").read_bytes() != hashes.read_bytes():
            shutil.rmtree(state / "theorem.cache", ignore_errors=True)
            shutil.copyfile(hashes, state / "logic")
        command = [*command, "--trial", *options, "--output", state / "theorem", crate.root()]
        if self.verbose:
            print("+", *command, file=sys.stderr)
        status = subprocess.run([str(it) for it in command], cwd=ROOT).returncode
        if status == 0:
            given = ", given " + " ".join(options) if options else ""
            print(f"{crate.short} passes its trial{given}. Only `verdict` checks the rest.")
        return status

    def verdict(self, crate):
        """Proves a program and all below it, and compiles the MIR that this verified."""
        return self.program(crate, *self.proved_mir(crate))

    def proved_mir(self, crate):
        """Proves a program and all below it. Gives the file of MIR that this verified, and its key."""
        if not crate.is_program:
            raise Failure(f"{crate} is a library, so it has no verdict; `check` proves it")
        crates = [*self.below(crate), crate]
        for it in crates:
            if it.options.get("cc_deps") is not None or it.options.get("rust_deps") is not None:
                raise Failure(f"{it} calls foreign code, and a verdict on it needs an image for Linux")
        keys = [self.theorem(it) for it in crates]
        command, key = self.prover("verdict", crate, "linux_logic", is_fixed=False)
        if crate.options.get("processor"):
            command += ["--processor", crate.options["processor"]]
        output = f"{crate.out}.verified.mir"
        command = [*command, "--mir", "--output", output, *(f"{it.out}.theorem" for it in crates)]
        return output, self.step(output, command, [], [key, *keys], is_proof=True, note=f"{crate.short}'s verdict")


def threads():
    return os.cpu_count() or 4


def logic_folder(label):
    """The sources of one of the logic's libraries, as `bazel/antt.BUILD.bazel` and `logic` lay them out."""
    antt = ROOT.parent / "antt"
    known = {
        "//antt:std": antt / "lib/src",
        "//antt:native": antt / "lib/native/src",
        "//antt:reals": antt / "lib/reals/src",
        "//antt:text": antt / "lib/native-text/src",
        # It is generated from the model of x86.
        "//logic/linux/table": ROOT / "build/call-table/src",
    }
    if label.startswith("//antt:") and label not in known:
        return antt / "port" / label[len("//antt:") :] / "src"
    return known.get(label, ROOT / label[2:] / "src")


def main(words):
    verbose = "--verbose" in words[:1]
    words = words[1:] if verbose else words
    if len(words) < 2 or words[0] not in ("build", "run", "check", "verdict", "cross"):
        print(__doc__.strip(), file=sys.stderr)
        return 2
    command, build = words[0], Build(verbose=verbose)
    if command == "build":
        for it in words[1:]:
            print(os.path.relpath(build.program(build.target(it))))
        return 0
    if command == "cross":
        level = words.pop(1) if words[1] == "-O3" else ""
        for it in words[1:]:
            print(os.path.relpath(build.cross(build.target(it), level)))
        return 0
    crate = build.target(words[1])
    if command == "run":
        program = build.program(crate)
        sys.stdout.flush()
        os.execv(program, [str(program), *words[2:]])
    if command == "check":
        return build.check(crate, words[2:])
    program = build.verdict(crate)
    print(f"{os.path.relpath(program)}: its MIR is proved. No theorem covers this ARM executable.")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except Failure as why:
        print(f"error: {why}", file=sys.stderr)
        sys.exit(1)
    except KeyboardInterrupt:
        sys.exit(130)
