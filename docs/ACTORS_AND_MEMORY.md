# Actors and memory

How attoc-c runs actors, how their memory is freed, and how the parts still missing fit in. Sections marked **Built** describe the code today. **Planned** sections are design only.

## Built: one thread, one queue

- `main` runs first. `spawn` adds an actor to a table, and `send` adds a message to one queue for the whole program.
- When `main` returns, messages are handled one at a time, in the order they were sent, until none is left. The program then ends with `main`'s result. This follows rules 1 and 4 of the proposal [What happens to actors when `main` ends](https://github.com/atto-lang/atto-spec/blob/main/proposals/program-end-after-main-v1.md), which the language owner has not confirmed yet.
- If `main` fails, waiting messages are dropped (rule 6).
- State is reached only through `handle_state`. The shared frontend checks that and lowers a guard to plain reads and writes. One message is handled at a time, so a guard needs no lock.

**Full queue.** 1,024 messages can wait (`-DATTO_MAIL_CAPACITY=<n>`). A `send` to a full queue first handles the oldest message. Nothing is lost or refused. It is safe because only `main` can send today, so no turn is running at that moment. When actors can send, this must change: see below.

**Actor limit.** 1,024 actors (`-DATTO_MAX_ACTORS=<n>`). One more panics with code 3.

The tables are fixed arrays in `runtime/atto_rt_actor.h`, and only programs that start actors include it.

## Built: a turn frees all its memory

Handling one message is a *turn*. Strings and objects made in a turn come from a separate area, which is emptied when the turn ends.

This is safe because nothing can point into the area afterwards:

| Way out of a turn | Why it holds no pointer |
| --- | --- |
| Actor state | `int` and `bool` only. The emitter rejects any other type |
| Messages | `int` and `bool` only, and actors can't send |
| The result of `receive` | `void` |
| `main`'s values | A turn can't reach them, and `main` has its own area |

So an actor can handle any number of messages in a fixed amount of memory. The reference guest Wasm never frees, and stops with panic 3 in `tests/beyond/actor_turn_memory.atto`, where the C program finishes.

The area is emitted only when a turn can make strings or objects. Each turn has the full `ATTO_HEAP_BYTES`, whatever `main` has used.

## Planned: strings and objects in state and messages

The shared frontend has to accept these first. Two rules then keep the table above true:

- **Messages are copied on send** into the queue's own memory, and live until their turn ends.
- **State is copied at the end of a turn.** Each actor owns two halves. A successful turn copies everything its state still uses into the unused half, then switches to it. Old values need no separate freeing. A turn that changes no such field copies nothing.

Copying costs time in proportion to the state that is still in use, not to what the turn made. It needs no reference counts, no garbage collector and no write barrier.

## Planned: a failed actor restarts

Today a panic in a turn ends the program. The [runtime guarantees](https://github.com/atto-lang/atto-spec/blob/main/spec/18-runtime-guarantees.md) want the actor to restart from its last committed state, keep its waiting messages and leave other actors running. Until then, do not run untrusted actors on this backend.

- **State:** keep the values from before the turn and put them back on failure. With two halves, that means not switching.
- **Memory:** empty the turn's area, as after a successful turn.
- **Unwinding:** panics inside a turn have to return to the queue loop. Either each call checks a flag, as `throw` does now, or `atto_panic` uses `longjmp`. The flag works on every C compiler and target. `longjmp` adds nothing to calls that succeed. To be measured before choosing.

## Planned: actors that send and start actors

- Mail sent in a turn is held back and joins the queue only if the turn succeeds.
- A full queue can no longer be emptied from inside `send`, because that would start a turn within a turn. `send` must then return the typed `FULL` result the specification asks for.

## Planned: memory in `main` and in long loops

`main` still never frees. The next step is to give back what a function call made when nothing can refer to it afterwards: the result is a number, and the function stores no string or object in one it was given. This changes at which allocation a program runs out of memory, so those programs move to `tests/beyond/`.

## Planned: several threads

Actors share nothing, and every function receives its state as an argument, so turns of different actors could run in parallel. The queue, the actor table, output and the area in use are per program today and would become per thread or locked.
