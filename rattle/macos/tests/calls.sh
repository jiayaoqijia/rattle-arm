#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only

# calls.sh: says which of the Linux system calls that Rattle's library names the runtime lacks on this system. A
# program that makes one of those compiles, and the call fails with ENOSYS.

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

calls=arm_linux prefix=
[ "$(uname -s)" != Darwin ] || calls=linux prefix=_
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
grep -rhoE --include='*.rt' 'system_call = "[a-z0-9_]+"' library | cut -d'"' -f2 | sort -u > "$work/named"
for it in rt "$calls"; do
  clang -std=gnu17 -w -c -I macos/runtime -o "$work/$it.o" "macos/runtime/$it.c"
done
nm -g "$work"/*.o | sed -nE "s/^[0-9a-f]+ T ${prefix}sys_//p" | sort -u > "$work/has"
comm -23 "$work/named" "$work/has"
echo "The runtime has $(comm -12 "$work/named" "$work/has" | wc -l | tr -d ' ') of $(wc -l < "$work/named" | tr -d ' ') system calls." >&2
