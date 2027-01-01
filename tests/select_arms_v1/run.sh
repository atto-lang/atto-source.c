#!/usr/bin/env bash
# run.sh FILE: compile one select-arms program to C, build it and print what
# main returned. Used by check-corpus.mjs; ATTOC_C and CC select the tools.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
"${ATTOC_C:-$root/target/debug/attoc-c}" --select-arms-v1 "$1" -o "$work/main.c"
# shellcheck disable=SC2086
"${CC:-cc}" -std=c11 ${CFLAGS:--O1} -I "$root/runtime" "$work/main.c" "$root/runtime/atto_rt.c" -o "$work/main"
status=0
"$work/main" 2> "$work/err" || status=$?
cat "$work/err" >&2
[ "$status" = 0 ] || exit "$status"
sed -n 's/^RESULT://p' "$work/err"
