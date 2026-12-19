#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only

# compile-c.sh FOLDER OUTPUT [LINKED...]: compiles the C that mirc wrote to FOLDER, with the runtime.
# OPTIMIZE is clang's level. LINKED are more files and flags for the linker.

set -euo pipefail

here=$(dirname "$(realpath "${BASH_SOURCE[0]}")") folder=$1 output=$2
shift 2
# MIR's overflows wrap, its pointers alias, and its null and dangling ones may be added to. The proofs don't
# know of C's rules, so each flag turns off one that MIR lacks. Without tail calls, endless recursion ends in a
# stack overflow, as it does on Linux, and not in an endless loop.
flags=(
  "${OPTIMIZE:--O2}" -std=gnu17 -w -I "$here/runtime" -mmacosx-version-min=14.4
  -fwrapv -fwrapv-pointer -fno-strict-aliasing -fno-delete-null-pointer-checks -ffp-contract=off
  -fno-math-errno -fno-strict-overflow -fvisibility=hidden -fno-stack-protector -fno-ident
  -fno-optimize-sibling-calls
)
printf '%s\0' "$folder"/*.c "$here"/runtime/{rt,linux}.c |
  xargs -0 -P "${JOBS:-8}" -I {} bash -c '
    source=$1 folder=$2; shift 2
    clang "$@" -c "$source" -o "$folder/$(basename "$source" .c).o"' _ {} "$folder" "${flags[@]}"
clang -mmacosx-version-min=14.4 "$folder"/*.o "$@" -Wl,-dead_strip -o "$output"
