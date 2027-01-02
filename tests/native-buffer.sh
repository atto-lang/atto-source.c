#!/bin/sh
# Build with ATTO_LLVM_ROOT=/trusted/llvm cargo build --locked --features native-session-v1
set -eu
driver=${ATTO_C_DRIVER:-target/debug/attoc-c}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
hash=$(printf '%064d' 0)
src=$tmp/test.atto
cat > "$src" <<'ATTO'
import codec from "native:reverse";
pub fnc main(Bytes payload): Bytes { return codec.reverse_blocking(payload); }
ATTO
buffer() { "$driver" --native-dep-v1 "$1" reverse reverse_blocking "$hash" "$src" "$2"; }
buffer regular 'bytes->bytes' > "$tmp/guest.c"
grep -q 'return atto_native_launch_buffer' "$tmp/guest.c"
"${CC:-cc}" -std=c11 -Wall -Wextra -Werror -pedantic -c "$tmp/guest.c" -o "$tmp/guest.o"
for profile in regular tenant; do
    if buffer "$profile" 'bytes->i64' > "$tmp/out" 2>/dev/null; then exit 1; fi
    test ! -s "$tmp/out"
done
if buffer tenant 'bytes->bytes' > "$tmp/out" 2>/dev/null; then exit 1; fi
test ! -s "$tmp/out"
sed -i 's/reverse_blocking(payload)/reverse_blocking(codec)/' "$src"
if buffer regular 'bytes->bytes' > "$tmp/out" 2>/dev/null; then exit 1; fi
test ! -s "$tmp/out"
