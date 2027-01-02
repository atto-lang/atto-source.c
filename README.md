> **AI agent instructions (organization-wide):** Before working on code, issues, or pull requests, read and follow the [organization `AGENTS.md`](https://github.com/atto-lang/.github/blob/main/AGENTS.md), including its **merge-first stealth-development policy**. Honor any repository-local `AGENTS.md`, explicit holds, and GitHub-enforced rules.

# atto-source.c

AttoLang backend that lowers checked typed IR to portable C11, built by gcc, clang, tcc or CompCert. **Status: M0 plus doubles, strings, classes, enums and basic actors, in closed programs.** See [Current scope](#current-scope) for exactly what runs today.

## Backend design role

**Reach and verifiability — C11 emission.** atto-source.c targets any chip with a C11 compiler and, through CompCert, a formally verified C-to-assembly step. It does not compete with [atto-source.llvm](https://github.com/atto-lang/atto-source.llvm) on peak throughput or with [atto-source.cranelift](https://github.com/atto-lang/atto-source.cranelift) on compile latency.

## Canonical AttoLang naming and specification

- **Normative contract:** [atto-spec](https://github.com/atto-lang/atto-spec). Specification targets are not claims of executable support in this backend.
- **Guest parity:** [atto-platform-conformance](https://github.com/atto-lang/atto-platform-conformance) and [atto-compilers-parity-testing](https://github.com/atto-lang/atto-compilers-parity-testing). Pin exact source tree and toolchain; report `passed`, `failed`, `unsupported` or `not executed`.
- **Shared and target requirements:** [atto-common-source](https://github.com/atto-lang/atto-common-source) and [atto-target-profiles](https://github.com/atto-lang/atto-target-profiles).

## Current scope

`attoc-c` takes one `.atto` file through the shared checked frontend from [atto-source.llvm](https://github.com/atto-lang/atto-source.llvm) (`frontend/`, crate `atto-compiler-browser`, pinned by commit in `Cargo.toml`). It then emits one C11 translation unit.

- **Lowered:** `int` (checked signed 64-bit), `bool`, `string` and `double` (IEEE binary64; the shared frontend only accepts the name `float` so far); functions and recursion; `if`/`else`; `while`, `for` and `loop` with `break`/`continue`; the ternary operator; comparisons; eager `,` and `|` condition combinators; `And`/`Or`/`Xor`; classes with fields, constructors, methods and `copy!`/`copy!!`; attached struct values (`type Point = struct { ... } with { ... }`) in the forms the shared frontend accepts; plain enums, `Option<int>`, `Result<int,string>` and `Option<Result<int,string>>` with postfix `?`; `match` with guards; `throw Error(...)` and `trap`; recursion up to 1,024 live calls; file-local modules with plain or dotted names (`define module foo.bar`); `/`, which always gives a double; string `+`, comparisons, `trim`, `starts_with`, `ends_with` and `contains_literal`; `Integer.div_trunc` by divisors the checker proves safe; `stdio.print`/`println` of all four types.
- **Actors:** `spawn` and `send` from ordinary functions and from actors, with `int` and `bool` state and messages. State is reached only through `handle_state`. Each message's memory is freed once it has been handled. A panic in an actor undoes what that message did, including its sends, and restarts the actor from its last good state, up to 3 times in 10 seconds of processor time. See [docs/ACTORS_AND_MEMORY.md](docs/ACTORS_AND_MEMORY.md).
- **Rejected with `E_C_UNSUPPORTED`:** generators, actors in C ABI library units, and unsupported host imports. Unsupported static library imports fail before emission.
- **Rejected by the shared frontend**, so in every backend that uses it: enum variants with their own payload (`Run: int`), other `Option` and `Result` types, other types in actor state and messages, `ActorRef` in both, and actors that `throw`.
- **Library units:** `--emit=c-library` compiles a file without `main` whose public functions use only `int` and `bool`. Units with string or class values are rejected for now, because joined strings and objects are never freed. See [Linking a unit from C](#linking-a-unit-from-c).
- **Not yet:** `#line` mapping (the typed IR has no spans), supervisors, CompCert and embedded targets.

The emitted-C rules are in [docs/C_CONTRACT.md](docs/C_CONTRACT.md).

## Building and testing

```bash
cargo build
cargo test
node tests/parity.mjs                   # CC=cc, -O0 and -O2
CC=gcc SANITIZE=1 node tests/parity.mjs # UBSan + ASan
PORTABLE=1 node tests/parity.mjs        # portable checked-math form
CC=tcc STRICT=0 OPT_LEVELS=-O0 node tests/parity.mjs
```

`tests/parity.mjs` compiles every program in `tests/corpus/` two ways: attoc-c to a native binary, and the shared frontend to its reference guest Wasm, run under Node. It then compares stdout, the final `RESULT:`/`PANIC:` line and what was reported about actors. Programs in `tests/beyond/` need more than the reference can do, so each one states the output it must give and how the reference stops. Programs in `tests/unsupported/` must be rejected. Each case reports `passed`, `failed` or `not executed`, and a run where nothing executed is a failure.

### Shared core, alloc and std sources

Portable source in `library/` is pinned from [atto-common-source](https://github.com/atto-lang/atto-common-source) using `vendor/atto-stdlib/lock.json`. The selection ships eighteen allocation-free units: core borrow ranges, bounds, budgets, cell borrow policy, deterministic hashing, identity, integer comparisons, probe IDs, size arithmetic and Unicode; alloc interval, layout, dense-index and arena lifecycle policies; and std filesystem and HTTP response policies.

All eighteen units can also be used by a guest through registered static namespace imports. For example:

```atto
import namespace byte_bounds as bytes from core.byte_bounds;
import ns layout_policy from 'alloc.layout_policy';
import fs_io_policy from "std.fs_io_policy";

pub fnc main(): int {
  if !bytes.byte_range_valid(8, 2, 6) do return 1; fi
  if !layout_policy.valid_shape(1, 2, 3, 8, 8, 1) do return 2; fi
  if fs_io_policy.fs_io_next_chunk(10, 4, 8) != 4 do return 3; fi
  return 42;
}
```

The leading namespace-from syntax accepts a single explicit binding per statement, optional `as` alias, and bare or quoted builtin selectors. The registry exposes the unit's public functions and resolves them through the shared module typechecker. The physical `alloc/policy/arena_lifecycle.atto` unit has the flat selector `alloc.arena_lifecycle`. Duplicate bindings and repeated imports of the same unit are rejected in this profile. Package, filesystem, network and typed selective imports remain unsupported. Each source is embedded at build time from the verified canonical bytes. Resource allocation, filesystem access and networking require separate runtime providers.

Five core units have the canonical generated C headers beside their source. They can be compiled with the existing `--emit=c-library` entry point and linked into C applications. A C ABI unit can also call a registered pure namespace, and only its export-reachable helpers receive C linkage.

`cargo test --test library` checks source fixture and header blob identities, executes all eighteen staged upstream guests through native C, and links a C client against the five core header ABIs. `ONLY=shared-import node tests/parity.mjs` executes the eighteen canonical guest fixtures again through actual namespace imports in both C and reference Wasm, requiring result 42 on each. CI also compares copied headers and guest fixtures to the trusted common-source Git revision. To refresh the source lock, use common-source's `tools/atto-stdlib` sync command, refresh the listed fixture/header blobs from that same revision, and requalify the staged and linked guests.

### Parity with LLVM native output

```bash
LLVM_DIR=/usr/lib/llvm-18/lib/cmake/llvm scripts/build_llvm_reference.sh build/llvm-reference
LLVM_CLANG=clang-18 node tests/llvm_parity.mjs
```

`tests/llvm_parity.mjs` compares the same corpus with native binaries from `oreslang-llvmc`, the C++ compiler in atto-source.llvm, built at the commit pinned in `Cargo.toml`. That compiler has its own parser and checker, so it can expose frontend bugs that the guest Wasm comparison can't. Programs it rejects are listed with their expected diagnostic in `tests/llvm_unsupported.json` and reported as `unsupported`; any other rejection fails. See [docs/C_CONTRACT.md](docs/C_CONTRACT.md#comparison-with-llvm-native-output) for what is and isn't compared.

### Random programs

```bash
node tests/fuzz.mjs --count 200                        # C against guest Wasm
FUZZ_LLVM=1 LLVM_CLANG=clang-18 node tests/fuzz.mjs    # and against LLVM native
node tests/fuzz.mjs --seed 42 --count 1                # replay one program
```

`tests/fuzz.mjs` generates valid programs, compiles each one every way and compares the results. The same seed always gives the same program. A failing program is shrunk and saved in `build/fuzz-failures/`. `FUZZ_LLVM=1` switches to the smaller set of syntax that `oreslang-llvmc` also accepts, which has no doubles, and no string values, classes, enums or `match` here.

Manual compile:

```bash
target/debug/attoc-c program.atto -o program.c
cc -std=c11 -O2 -I runtime program.c runtime/atto_rt.c -o program
```

### Linking a unit from C

The header comes from `attoc` in [atto-source.rs](https://github.com/atto-lang/atto-source.rs), and this compiler supplies the code behind it:

```bash
attoc --emit-header=c --unit core/scale tests/library/scale.atto > scale.atto.h
target/debug/attoc-c --emit=c-library --unit core/scale --header scale.atto.h tests/library/scale.atto -o scale.c
cc -std=c11 -Wmissing-prototypes -Werror -DATTO_RT_NO_MAIN -I runtime -I . \
  tests/library/client.c scale.c runtime/atto_rt.c -o client
```

The generated C includes the header, so a C compiler rejects any signature the two compilers disagree on. The shared frontend accepts file-local modules as implementation details. Public C ABI functions are still file-scope declarations. Rules are in [docs/C_CONTRACT.md](docs/C_CONTRACT.md#library-units).

## Optional Linux native sessions

The default C11 compiler still denies native sessions. For the hosted preview
set ATTO_LLVM_ROOT to an absolute trusted checkout of atto-source.llvm with
native-deps/handle_plan.hpp. Build with
`cargo build --locked --features native-session-v1`. This uses a digest-pinned
C++17 header at build time, independent of the existing scalar frontend pin.
Use a native Linux build with GNU sha256sum, ar and libstdc++. Run
`sh tests/native-session.sh` to check the feature.

Use `attoc-c --native-session-v1 regular archive_store session_blocking HASH /absolute/input.atto`
to emit C11. Link with the matching LLVM native-deps/launch.c and session.h.
Follow the host grant and invocation contract in LLVM native-deps/README.md.
Tenant execution is prohibited. This host-specific path is outside portable
and CompCert qualification. It supports the straight-line archive session
profile and does not change ordinary Atto import resolution.
