#!/usr/bin/env bash
# Build the independent C++ LLVM compiler (oreslang-llvmc) from atto-source.llvm
# at the same commit Cargo.toml pins for the shared frontend.
#
# usage: scripts/build_llvm_reference.sh <output-dir>
# env:   LLVM_DIR  LLVM's CMake package directory (required), for example
#                  /usr/lib/llvm-18/lib/cmake/llvm
# Writes <output-dir>/{oreslang-llvmc,Native{String,Record}Region.c,<their headers>,REV}.
set -euo pipefail
out=${1:?usage: build_llvm_reference.sh <output-dir>}
: "${LLVM_DIR:?set LLVM_DIR to the LLVM CMake package directory}"
root=$(cd "$(dirname "$0")/.." && pwd)
rev=$(sed -nE 's/^atto-compiler-browser = .*rev = "([0-9a-f]{40})".*/\1/p' "$root/Cargo.toml")
[ ${#rev} -eq 40 ] || { echo "cannot read the pinned frontend commit from Cargo.toml" >&2; exit 1; }

mkdir -p "$out"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
git init -q "$work/src"
git -C "$work/src" fetch -q --depth 1 https://github.com/atto-lang/atto-source.llvm "$rev"
git -C "$work/src" checkout -q --detach FETCH_HEAD
[ "$(git -C "$work/src" rev-parse HEAD)" = "$rev" ]
cmake -S "$work/src" -B "$work/build" -G Ninja -DCMAKE_BUILD_TYPE=Release \
    -DBUILD_TESTING=OFF -DLLVM_DIR="$LLVM_DIR"
cmake --build "$work/build" --target oreslang-llvmc
cp "$work/build/oreslang-llvmc" "$out/"
# The runtime sources and every header they include, however deep.
runtime="$work/src/src/main/cpp/oreslang/runtime"
copy_with_headers() {
    cp "$runtime/$1" "$out/"
    local header
    for header in $(sed -nE 's/^[[:space:]]*#[[:space:]]*include[[:space:]]*"([^"]+)".*/\1/p' "$runtime/$1"); do
        [ -e "$out/$header" ] || copy_with_headers "$header"
    done
}
copy_with_headers NativeStringRegion.c
copy_with_headers NativeRecordRegion.c
echo "$rev" > "$out/REV"
echo "built oreslang-llvmc at $rev in $out"
