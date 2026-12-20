#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only

# compile-mir.sh OUTPUT: compiles the MIR in this folder to an executable for this machine, through C.
#
# The folder is the WORK of `stage0.sh`, which runs this if it is the BACKEND. No theorem covers what this
# makes: mirc, the runtime in `runtime` and clang are all trusted.

set -euo pipefail
shopt -s inherit_errexit

here=$(dirname "$(realpath "${BASH_SOURCE[0]}")") output=$1
mirc=${MIRC:-$here/../build/mirc/release/mirc}
[ -x "$mirc" ] || { echo "error: there is no $mirc, which macos/build.sh makes" >&2; exit 1; }
export imports=$here/imports
source "$here/../bootstrap/modules.sh"
rm -f "$output" BuiltIns* StepBuiltIns* src/StepBuiltIns*

# Built-in items, such as tuples and the impls of closures, are in no batch. Each round defines those that
# the last one named.
: > defined
for ((round = 1; ; round++)); do
  "$mirc" needs src/Mir*.antt $(ls BuiltIns* 2> /dev/null | grep -v '\.') | sort -u | comm -23 - <(sort -u defined) > needed
  [ -s needed ] || break
  echo "built-in items: $(wc -l < needed)" >&2
  terms=$(sed 's/.*/built_ins_at (trait_among BuiltIn) &/' needed | paste -sd'|' | sed 's/|/ ++ /g')
  echo "$terms" | evaluate "BuiltIns$round" 'List Definition' BuiltIn
  cat needed >> defined
done

rm -rf c && mkdir c
"$mirc" compile "$(cat Main)" "${MAX_TYPE_DEPTH:-128}" c src/Mir*.antt $(ls BuiltIns* 2> /dev/null | grep -v '\.')
mv c/stubs stubs
echo "$(wc -l < stubs) functions aren't compiled, and overflow if they are called; $PWD/stubs lists them" >&2
[ -z "${NO_CLANG:-}" ] || exit 0
"$here/compile-c.sh" c "$output"
echo "note: no theorem covers this executable, which clang compiled for $(uname -m)" >&2
