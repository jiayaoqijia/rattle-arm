#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only

# build.sh [COMPILER]: builds Rattle for an Apple silicon Mac, as build/native/rattle.
#
#   Stage 0 is antt and mirc, which Cargo builds.
#   Stage 1 is a compiler with no prover, whose MIR antt computes with the reference. This takes hours.
#   Stage 2 is the whole compiler, which stage 1 compiles to MIR, and mirc and clang to machine code.
#   Stage 3 is that again, which stage 2 compiles. The MIR of the two has to be equal, byte for byte.
#
# Given a COMPILER that runs here, as in `macos/build.sh build/native/rattle`, it takes the place of stage 1,
# and the rest takes minutes. It is then trusted.
#
# No theorem covers any of these executables. JOBS says how many of antt's or clang's processes may run at
# once; by default that depends on the memory.

set -euo pipefail

((BASH_VERSINFO[0] >= 5)) || { echo "error: this needs bash 5, as from \`brew install bash\`" >&2; exit 1; }
shopt -s inherit_errexit
given=${1:+$(realpath "$1")}
cd "$(dirname "${BASH_SOURCE[0]}")/.."

[ "$(uname -sm)" = "Darwin arm64" ] || { echo "error: this is for a Mac with Apple silicon" >&2; exit 1; }
[ "$(sw_vers -productVersion | awk -F. '{ print ($1 * 100 + $2 >= 1404) }')" = 1 ] || { echo "error: this needs macOS 14.4" >&2; exit 1; }
# rustup's cargo takes the toolchain from antt/rust-toolchain.toml, and another cargo wouldn't.
PATH=${CARGO_HOME:-$HOME/.cargo}/bin:$PATH
command -v clang > /dev/null && command -v rustup > /dev/null || { echo "error: this needs clang, from \`xcode-select --install\`, and rustup" >&2; exit 1; }

# The scripts of the bootstrap are for GNU's tools.
for package in coreutils findutils gawk gnu-sed; do
  tools=$(brew --prefix "$package" 2> /dev/null)/libexec/gnubin
  [ -d "$tools" ] || { echo "error: this needs \`brew install bash coreutils findutils gawk gnu-sed\`" >&2; exit 1; }
  PATH=$tools:$PATH
done

path=$PATH
source bootstrap/steps.sh
export PATH=$PWD/build/cargo/release:$path
# That one is for musl.
unset RUSTC_WRAPPER
export MACOSX_DEPLOYMENT_TARGET=14.4 ANTT_CACHE_DIR=$PWD/build/native/antt-cache

# Some of antt's processes take 4 GiB, and some of clang's take 2.
gigabytes=$(($(sysctl -n hw.memsize) >> 30)) cores=$(sysctl -n hw.ncpu)
at_most_cores() { echo $(($1 < 1 ? 1 : $1 < cores ? $1 : cores)); }
antt_jobs=${JOBS:-$(at_most_cores $((gigabytes / 5)))} clang_jobs=${JOBS:-$(at_most_cores $((gigabytes / 2)))}

native=build/native
mirc=$PWD/build/mirc/release/mirc
mkdir -p $native

echo "Stage 0"
# mirc has no dependencies, so it doesn't need antt's toolchain.
(cd ../antt && CARGO_TARGET_DIR=$PWD/../rattle/build/mirc cargo build --release --locked --manifest-path ../rattle/macos/mirc/Cargo.toml)
(cd ../antt && cargo build --release --locked --package antt)
generate_sources
bootstrap/mounts/generate.sh

if [ "$given" ]; then
  stage1=$given
else
  echo "Stage 1"
  stage1=$PWD/$native/stage1
  for crate in $(crates compiler/cli/bootstrap); do
    echo "$(name "$crate") $PWD/$(root "$crate")" $(for dependency in $(dependencies "$crate"); do name "$dependency"; done)
  done > "$stage1.crates"
  # If this stops, the next run goes on from there.
  JOBS=$antt_jobs WORK=$stage1.work SKIPPED=$PWD/bootstrap/skipped UNCOMPILED=$PWD/bootstrap/uncompiled \
    MIRC=$mirc BACKEND=$PWD/macos/compile-mir.sh reference/stage0/stage0.sh --unproved "$stage1.crates" "$stage1"
fi

# to_mir COMPILER FOLDER: compiles the whole compiler to MIR, and writes what antt's library needs.
to_mir() {
  rm -rf "$2"
  mkdir -p "$2"
  compile "$1" "$2" compiler/cli/rattle mir
  source_step "$1" "$2" compiler/antt shims
}

# antt and the facade over it, as a library. Its workspace is a folder of links.
build_library() {
  local folder=$native/image
  mkdir -p $folder
  ln -sfn "$(realpath ../antt)" $folder/antt
  ln -sfn "$(realpath compiler/antt-facade)" $folder/facade
  cp macos/image/{Cargo.toml,lib.rs} ../antt/Cargo.lock $folder/
  cp "$1/antt.shims" $folder/
  (cd ../antt && cargo rustc --release --manifest-path ../rattle/$folder/Cargo.toml --example image)
  require_same_crates $folder/Cargo.lock
}

# to_executable FOLDER OUTPUT: compiles the MIR in the folder, and links it with antt's library.
to_executable() {
  rm -rf "$2.c"
  mkdir "$2.c"
  "$mirc" crate rattle "$2.c" "$1"/*.mir
  JOBS=$clang_jobs macos/compile-c.sh "$2.c" "$2" build/cargo/release/examples/libimage.a
  rm -rf "$2.c"
}

echo "Stage 2"
to_mir "$stage1" $native/stage2
build_library $native/stage2
to_executable $native/stage2 $native/rattle.new

echo "Stage 3"
to_mir $PWD/$native/rattle.new $native/stage3
diff --recursive --brief $native/stage2 $native/stage3

# The compiler that was given may be the old one.
mv $native/rattle.new $native/rattle
echo "The MIR of stages 2 and 3 is equal. The compiler is $native/rattle, and no theorem covers it."
sha256sum $native/rattle
