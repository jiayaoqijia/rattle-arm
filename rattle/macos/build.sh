#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only

# build.sh [COMPILER | FOLDER]: builds Rattle for an Apple silicon Mac or for Linux on ARM, as
# build/native/rattle.
#
#   Stage 0 is antt and mirc, which Cargo builds.
#   Stage 1 is a compiler with no prover, whose MIR antt computes with the reference. This takes hours.
#   Stage 2 is the whole compiler, which stage 1 compiles to MIR, and mirc and clang to machine code.
#   Stage 3 is that again, which stage 2 compiles. The MIR of the two has to be equal, byte for byte.
#
# Given a COMPILER that runs here, as in `macos/build.sh build/native/rattle`, it takes the place of stage 1,
# and the rest takes minutes. It is then trusted. So is the MIR of a compiler, in a FOLDER, which no system
# changes. A Mac's build/native/stage3 gives Linux its first compiler, and the other way round.
#
# On Linux for x86-64, COMPILER has to be one for that system, such as bootstrap.sh makes. Then this makes what a
# machine with Linux on ARM needs, in build/arm, to be copied into rattle/build of a checkout there.
#
# No theorem covers any of these executables. JOBS says how many of antt's or clang's processes may run at
# once; by default that depends on the memory.

set -euo pipefail

((BASH_VERSINFO[0] >= 5)) || { echo "error: this needs bash 5, as from \`brew install bash\`" >&2; exit 1; }
shopt -s inherit_errexit
given=${1:+$(realpath "$1")}
cd "$(dirname "${BASH_SOURCE[0]}")/.."

# rustup's cargo takes the toolchain from antt/rust-toolchain.toml, and another cargo wouldn't.
PATH=${CARGO_HOME:-$HOME/.cargo}/bin:$PATH
system=$(uname -sm)
# The target that Cargo compiles for, if it isn't this machine.
arm=
case $system in
  "Darwin arm64")
    [ "$(sw_vers -productVersion | awk -F. '{ print ($1 * 100 + $2 >= 1404) }')" = 1 ] || { echo "error: this needs macOS 14.4" >&2; exit 1; }
    command -v clang > /dev/null && command -v rustup > /dev/null || { echo "error: this needs clang, from \`xcode-select --install\`, and rustup" >&2; exit 1; }
    # The scripts of the bootstrap are for GNU's tools.
    for package in coreutils findutils gawk gnu-sed; do
      tools=$(brew --prefix "$package" 2> /dev/null)/libexec/gnubin
      [ -d "$tools" ] || { echo "error: this needs \`brew install bash coreutils findutils gawk gnu-sed\`" >&2; exit 1; }
      PATH=$tools:$PATH
    done
    memory=$(sysctl -n hw.memsize) ;;
  "Linux aarch64")
    for tool in clang rustup gawk python3; do
      command -v "$tool" > /dev/null || { echo "error: this needs $tool" >&2; exit 1; }
    done
    memory=$(awk '$1 == "MemTotal:" { print $2 * 1024 }' /proc/meminfo) ;;
  "Linux x86_64")
    for tool in clang rustup gawk python3 aarch64-linux-gnu-gcc; do
      command -v "$tool" > /dev/null || { echo "error: this needs $tool" >&2; exit 1; }
    done
    [ -f "$given" ] || { echo "error: on this system, give it the compiler that bootstrap.sh made" >&2; exit 1; }
    arm=aarch64-unknown-linux-gnu
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc
    memory=$(awk '$1 == "MemTotal:" { print $2 * 1024 }' /proc/meminfo) ;;
  *) echo "error: this is for a Mac with Apple silicon, or for Linux" >&2; exit 1 ;;
esac

path=$PATH
source bootstrap/steps.sh
export PATH=$PWD/build/cargo/release:$path
# That one is for musl.
unset RUSTC_WRAPPER
export MACOSX_DEPLOYMENT_TARGET=14.4 ANTT_CACHE_DIR=$PWD/build/native/antt-cache

# Some of antt's processes take 4 GiB, and some of clang's take 2.
gigabytes=$((memory >> 30)) cores=$(getconf _NPROCESSORS_ONLN)
at_most_cores() { echo $(($1 < 1 ? 1 : $1 < cores ? $1 : cores)); }
antt_jobs=${JOBS:-$(at_most_cores $((gigabytes / 5)))} clang_jobs=${JOBS:-$(at_most_cores $((gigabytes / 2)))}

native=build/native
mirc=$PWD/build/mirc/release/mirc
mkdir -p $native

echo "Stage 0"
[ -z "$arm" ] || (cd ../antt && rustup target add $arm)
# mirc has no dependencies, so it doesn't need antt's toolchain.
(cd ../antt && CARGO_TARGET_DIR=$PWD/../rattle/build/mirc cargo build --release --locked --manifest-path ../rattle/macos/mirc/Cargo.toml)
(cd ../antt && cargo build --release --locked --package antt)
generate_sources
bootstrap/mounts/generate.sh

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
  (cd ../antt && cargo rustc --release ${arm:+--target $arm} --manifest-path ../rattle/$folder/Cargo.toml --example image)
  require_same_crates $folder/Cargo.lock
}

# to_executable FOLDER OUTPUT: compiles the MIR in the folder, and links it with antt's library.
to_executable() {
  rm -rf "$2.c"
  mkdir "$2.c"
  "$mirc" crate rattle "$2.c" "$1"/*.mir
  JOBS=$clang_jobs macos/compile-c.sh "$2.c" "$2" build/cargo/${arm:+$arm/}release/examples/libimage.a
  rm -rf "$2.c"
}

if [ -d "$given" ]; then
  stage1=$PWD/$native/given
  build_library "$given"
  to_executable "$given" $native/given
elif [ "$given" ]; then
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

echo "Stage 2"
to_mir "$stage1" $native/stage2
build_library $native/stage2
to_executable $native/stage2 $native/rattle.new

if [ "$arm" ]; then
  (cd ../antt && CARGO_TARGET_DIR=$PWD/../rattle/build/mirc cargo build --release --locked --target $arm --manifest-path ../rattle/macos/mirc/Cargo.toml)
  rm -rf build/arm
  mkdir -p build/arm/{native,mirc/release}
  mv $native/rattle.new build/arm/native/rattle
  cp build/mirc/$arm/release/mirc build/arm/mirc/release/
  cp -R build/call-table build/arm/
  echo "build/arm is for rattle/build on a machine with Linux on ARM. No theorem covers its compiler."
  exit
fi

echo "Stage 3"
to_mir $PWD/$native/rattle.new $native/stage3
diff --recursive --brief $native/stage2 $native/stage3

# The compiler that was given may be the old one.
mv $native/rattle.new $native/rattle
echo "The MIR of stages 2 and 3 is equal. The compiler is $native/rattle, and no theorem covers it."
sha256sum $native/rattle
