# Emitted C contract

attoc-c emits strict C11 with no undefined behaviour for any input it accepts. The rules below apply to every generated translation unit. A construct that can't meet them is rejected with `E_C_UNSUPPORTED`.

| Rule | Status |
| --- | --- |
| Generated code includes only `atto_rt.h`, which includes only `<stdint.h>` and `<stddef.h>`. A program with doubles also includes `atto_rt_f64.h`, which adds `<float.h>`. One with string values also includes `atto_rt_str.h`, which adds `<string.h>`. One with class, `Option` or `Result` values includes `atto_rt_obj.h`, which includes the string header. One that starts actors includes `atto_rt_actor.h` | Implemented; checked by `tests/emit.rs` |
| Fixed-width types only: `int` is `int64_t`, `bool` is `int32_t` holding 0 or 1, `double` is C `double`, `string` is the struct `atto_str`, a class, `Option` or `Result` value is a pointer to `atto_slot`, an enum value is an `int32_t` holding the position of its variant, and an `ActorRef` is a `uint32_t` holding the actor's place in the program's table | Implemented |
| Signed `+ - *`, unary `-` and `Integer.div_trunc` only through `atto_add64`, `atto_sub64`, `atto_mul64`, `atto_neg64` and `atto_div64` | Implemented |
| Every subexpression with an effect gets its own temporary, emitted left to right | Implemented; checked by `tests/corpus/call_order.atto` |
| `And` and `Or` evaluate the second argument only when the first doesn't decide; `Xor` always evaluates both | Implemented; checked by `tests/corpus/bool_builtins_lazy.atto` |
| No GNU extensions (statement expressions, builtins outside `atto_rt.h`) | Implemented; compiled with `-std=c11 -pedantic-errors -Werror` |
| Loops lower to `for (;;)` with `break`, and `continue` lowers to `goto` a label before the update | Implemented |
| Output is a pure function of the source | Implemented; checked by `tests/emit.rs` |
| `#line` directives pointing at `.atto` source | Not yet: the typed IR carries no source spans |
| One translation unit per module, with mangled symbols | Partial: one unit per program; functions are `static atto_fn<i>_<name>`, and only those the program can reach are emitted |

## Checked arithmetic

`atto_rt.h` has two forms of the overflow helpers, and they give identical results:

- **builtin** on gcc and clang (`__builtin_*_overflow`);
- **portable** range checks on tcc, CompCert, or anywhere `ATTO_PORTABLE_CHECKED` is defined.

CI runs the parity corpus in both forms.

## Doubles

`/` on two ints converts each to the nearest double and divides ([decision](https://github.com/atto-lang/atto-spec/blob/main/decisions/2026-12-31-int-division.md)). Double arithmetic never panics: `1 / 0` is infinity and `0 / 0` is NaN.

- **One rounding per operation.** Each operation gets its own temporary. `atto_rt_f64.h` stops the build where C could still round differently: a `double` that isn't binary64, x87 excess precision, `-ffast-math`, or gcc outside an ISO mode such as `-std=c11`, where it fuses `a * b + c`.
- **Exact literals.** Constants are emitted in hexadecimal, so no C compiler's decimal parsing matters.
- **Printing** follows Java's `Double.toString`. `atto_print_f64` finds the shortest digits with the C library's `snprintf` and `strtod`, which must round correctly, as glibc, musl and macOS do.

## Strings

`atto_str` is a pointer and a byte length over valid UTF-8, passed by value. CompCert needs `-fstruct-passing` for that; this has not been tried.

- **Memory.** Literals point into the program's constant data and `trim` returns a view. Only `+` allocates, from one fixed area that is never freed. When it is full, the program panics with code 3. The area is 1 MiB less the program's literals, exactly as in the guest Wasm. `-DATTO_HEAP_BYTES=<n>` changes the size.
- **Ordering** gives the sign of Java's `String.compareTo`, which compares UTF-16 units. That differs from byte order only when a character above U+FFFF meets one from U+E000 to U+FFFF.
- **`trim`** drops characters up to U+0020 at both ends, like Java's `String.trim`.

## Objects

An object is an array of `atto_slot`, a union with one member per field type, with one slot per field. Reading a field copies it into a temporary straight away.

- **Memory.** Objects come from the same area as joined strings and are never freed. A slot counts as 8 bytes, as in the guest Wasm, whatever its size in C. So both panic with code 3 at the same allocation. On 64-bit targets a slot takes 16 bytes, so the default area takes 2 MiB of memory.
- **`Option` and `Result`** values are objects of two slots that never change: the variant's tag, then its payload. The memory is taken before the payload is evaluated, as in the guest Wasm, so both panic at the same point.
- **Struct values** (`type Point = struct`) are not objects. The shared frontend turns each field into a local variable, so they use no memory from the area.

## Actors

[ACTORS_AND_MEMORY.md](ACTORS_AND_MEMORY.md) explains the design. In the emitted C:

- **State** is an array of `int64_t`, one per field, and a `bool` is 0 or 1. Functions that use state, or call one that does, take it as the argument `self`. Others are unchanged.
- **Blocks inside an expression**, such as a `handle_state` block with a result, may assign a variable that an operand to their left has already read. In functions with such a block, every variable is copied to a temporary when it is read.
- **Turns** have the whole recursion limit and a whole memory area of their own, as in the guest Wasm, where each actor is a separate instance.
- **Failures:** a panic in a turn restarts the actor from its state before that turn. What the turn had sent and started is dropped. After 3 restarts in 10 seconds of processor time, the next one ends the actor. Neither ends the program. Time in which the process does not run does not count, so an actor can end sooner than by real time, but never later.
- **What `send` returns** is an `int64_t`: the message's sequence number, or -1 (`FULL`) or -3 (`TERMINATED`). A program that ignores it calls `atto_send`, which returns nothing. `Ack` and `SendError` are the same number.
- **`on_start`** runs before the next message is handled, as a step of its own, or after the last one. Its starting values wait in `atto_init` until then. When it panics, the actor ends, and the program goes on. When `main` fails, it does not run.
- **Limits:** 1,024 actors, 1,024 waiting messages, and 1,024 more that only actors can send. An actor's send beyond that is refused as `FULL`, or panics with code 16 if the program ignores the result, which the guest Wasm never uses. The reference host in `tests/support/reference.mjs` has the same limits and queue rule, so both print in the same order.

## Recursion

Only calls that can lead back to their caller count. A program may have 1,024 of them live at once, in any mix of functions, and the next one panics with code 6, exactly as in the guest Wasm.

- **How it counts.** A function that can recurse, or that calls one that can, takes the current depth as its first argument. Other functions are unchanged. There is no global counter, so library units stay safe to call from several threads.
- **Native stack.** The limit counts calls, not bytes. Each level needs room for its C frame: 8 MiB of stack gives 8 KiB per level. A build with a smaller stack can still run out first.

## Errors

`throw Error(message)` leaves every function up to the nearest `trap`, which gives `Some(value)`, or `None` if its operand threw. A panic is never trapped.

- **How it unwinds.** A function that a thrown Error can leave takes an `atto_error *`. `throw` fills it and returns, and each caller checks it right after the call. There is no `setjmp`, and functions that can't throw are unchanged.
- **Not trapped by `main`.** See the result protocol below.

## Panic and result protocol

Panic codes match the guest Wasm ABI `atto.browser.guest.v2`: 1 is integer overflow, 2 is division by zero, 3 is string and object memory full, and 6 is recursion too deep. The hosted runtime (`runtime/atto_rt.c`) writes one of these to stderr as its last line:

- `RESULT:<main result>`, then exit status 0;
- `UNCAUGHT`, after a line `Error: <message>`, for an Error that `main` doesn't trap, then exit status 103, with stdout flushed first;
- `PANIC:<code>`, then exit status 101, with stdout flushed first.

Programs with actors can write more lines before it. `<n>` is the actor's place in the order they were started, from 0, without those that a failed turn started:

- `ACTOR:<n> PANIC:<code> RESTARTED` or `ACTOR:<n> PANIC:<code> ENDED`, when a turn fails. An `on_start` that fails is always `ENDED`;
- `ACTOR:<n> ABANDONED:<messages>`, when no message is left, for each actor that ended with messages it never handled. It is not written when `main` fails.

`tests/parity.mjs` compares stdout and all these lines with the reference guest Wasm, compiled from the same source by the same frontend.

## Library units

`attoc-c --emit=c-library --unit <layer/name> --header <name.atto.h>` compiles one unit without `main`. `tests/library.rs` checks these rules:

- Each `pub fnc` gets the external symbol `atto_<unit with _ for />_<name>`. Everything else stays `static`.
- `int` is `int64_t` and `bool` is C `bool`, so a caller's value is 0 or 1 before guest code sees it.
- The unit includes the generated `.atto.h`. A type or parameter count that differs is a C compile error, and `-Wmissing-prototypes -Werror` also rejects an export the header lacks.
- A public declaration that is not a plain `int`/`bool` function is rejected, never left out. So are `main`, overloads and units that print.
- The client owns `main`. Build `runtime/atto_rt.c` with `-DATTO_RT_NO_MAIN`. A panic still writes `PANIC:<code>` and exits the whole process with status 101.

## Comparison with LLVM native output

`tests/llvm_parity.mjs` compares stdout and how the program ended with binaries built by `oreslang-llvmc`. Its exit protocol differs from ours, so the comparison has limits:

- **Overflow** there is `llvm.trap`: a signal with no panic code. The test requires a trap wherever attoc-c panics, but only the guest Wasm comparison checks the code.
- **Main's result** there is the exit status. Values outside 0 to 255 become 1, so the test fails any corpus program whose result is 1 or out of range instead of guessing.
