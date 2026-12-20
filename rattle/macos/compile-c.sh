#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only

# compile-c.sh FOLDER OUTPUT [LINKED...]: compiles the C that mirc wrote to FOLDER, with the runtime.
# OPTIMIZE is clang's level. LINKED are more files and flags for the linker. On Linux for x86-64, the executable
# is for Linux on ARM, and this needs gcc-aarch64-linux-gnu for its libraries and linker.

set -euo pipefail

here=$(dirname "$(realpath "${BASH_SOURCE[0]}")") folder=$1 output=$2
shift 2
# MIR's overflows wrap, its pointers alias, and its null and dangling ones may be added to. The proofs don't
# know of C's rules, so each flag turns off one that MIR lacks. Without tail calls, endless recursion ends in a
# stack overflow, as it does on Linux, and not in an endless loop.
flags=(
  "${OPTIMIZE:--O2}" -std=gnu17 -w -I "$here/runtime"
  -fwrapv -fno-strict-aliasing -fno-delete-null-pointer-checks -ffp-contract=off
  -fno-math-errno -fno-strict-overflow -fvisibility=hidden -fno-stack-protector -fno-ident
  -fno-optimize-sibling-calls -fbracket-depth=2048
)
# Clang before version 20 may take a local that isn't set yet for another value, as in
# https://github.com/llvm/llvm-project/issues/114879. MIR often copies a struct with such bytes, like an enum with a
# short variant. So there, locals start as 0. For those above 1 KiB, that would make some programs take minutes.
if [ "$(clang -E -P -x c - <<< __clang_major__)" -lt 20 ]; then
  zero=(-ftrivial-auto-var-init=zero) limit=-ftrivial-auto-var-init-max-size=1024
  ! clang "${zero[@]}" "$limit" -fsyntax-only -x c /dev/null 2> /dev/null || zero+=("$limit")
  flags+=("${zero[@]}")
fi
if [ "$(uname -s)" = Darwin ]; then
  calls=linux flags+=(-mmacosx-version-min=14.4 -fwrapv-pointer)
  linking=(-mmacosx-version-min=14.4) last=(-Wl,-dead_strip)
else
  for_arm=()
  [ "$(uname -m)" = aarch64 ] || for_arm=(--target=aarch64-linux-gnu)
  # A frame that is larger than the guard below a stack has to touch it. macOS's clang always does that.
  calls=arm_linux flags+=("${for_arm[@]}" -fstack-clash-protection -ffunction-sections -fdata-sections -pthread)
  linking=("${for_arm[@]}" -pthread) last=(-Wl,--gc-sections -lm -ldl)
  # Before version 20, -fwrapv is about pointers too.
  ! clang -fwrapv-pointer -fsyntax-only -x c /dev/null 2> /dev/null || flags+=(-fwrapv-pointer)
fi
printf '%s\0' "$folder"/*.c "$here"/runtime/{rt,"$calls"}.c |
  xargs -0 -P "${JOBS:-8}" -I {} bash -c '
    source=$1 folder=$2; shift 2
    clang "$@" -c "$source" -o "$folder/$(basename "$source" .c).o"' _ {} "$folder" "${flags[@]}"
clang "${linking[@]}" "$folder"/*.o "$@" "${last[@]}" -o "$output"
