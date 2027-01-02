# Actors and memory

How attoc-c runs actors, how their memory is freed, and how the parts still missing fit in. Sections marked **Built** describe the code today. **Planned** sections are design only.

## Built: one thread, one queue

- `main` runs first. `spawn` adds an actor to a table, and `send` adds a message to one queue for the whole program.
- When `main` returns, messages are handled one at a time, in the order they were sent, until none is left. The program then ends with `main`'s result. This follows rules 1 and 4 of the proposal [What happens to actors when `main` ends](https://github.com/atto-lang/atto-spec/blob/main/proposals/program-end-after-main-v1.md), which the language owner has not confirmed yet.
- If `main` fails, waiting messages are dropped (rule 6).
- State is reached only through `handle_state`. The shared frontend checks that and lowers a guard to plain reads and writes. One message is handled at a time, so a guard needs no lock.

**Full queue.** 1,024 messages can wait (`-DATTO_MAIL_CAPACITY=<n>`). When `main` sends to a full queue, the oldest messages are handled first. Nothing is lost or refused. An actor can't do that: see below.

**Actor limit.** 1,024 actors (`-DATTO_MAX_ACTORS=<n>`). One more panics with code 3.

The tables are fixed arrays in `runtime/atto_rt_actor.h`, and only programs that start actors include it.

## Built: a turn frees all its memory

Handling one message is a *turn*. Strings and objects made in a turn come from a separate area, which is emptied when the turn ends.

This is safe because nothing can point into the area afterwards:

| Way out of a turn | Why it holds no pointer |
| --- | --- |
| Actor state | `int` and `bool` only. The emitter rejects any other type |
| Messages | `int` and `bool` only |
| The result of `receive` | `void` |
| `main`'s values | A turn can't reach them, and `main` has its own area |

So an actor can handle any number of messages in a fixed amount of memory. The reference guest Wasm never frees, so its actor in `tests/beyond/actor_turn_memory.atto` runs out of memory (panic 3) until it has used up its restarts. The C program finishes.

The area is emitted only when a turn can make strings or objects. Each turn has the full `ATTO_HEAP_BYTES`, whatever `main` has used.

## Built: a failed actor restarts

A panic in a turn does not end the program. This follows [Restarting a failed actor](https://github.com/atto-lang/atto-spec/blob/main/spec/18-runtime-guarantees.md#restarting-a-failed-actor):

- **State:** a turn works on a copy of the actor's fields. The copy is stored only when the turn succeeds, so a failed turn changes nothing, even in a `handle_state` block that had finished.
- **Messages it sent and actors it started** are dropped.
- **Mail:** the message that failed is not delivered again. Messages that were waiting stay in their order. The failed message keeps its sequence number, so the next message gets the next one.
- **Memory:** the turn's area is emptied, as after a successful turn.
- **Output** that the turn had printed stays.
- **Limit:** an actor restarts at most 3 times in 10 seconds of processor time (`-DATTO_MAX_RESTARTS=<n>`, `-DATTO_RESTART_WINDOW_MS=<n>`). The next failure ends it. Its waiting messages, and any sent later, are counted as abandoned. Other actors go on.
- **Reports:** every failure, and the number of abandoned messages, is written to stderr. See the [result protocol](C_CONTRACT.md#panic-and-result-protocol).

A panic in `main`, or in a field's first value, still ends the program. Every field is part of the stored state, so a restart does not work out first values again.

**How a turn stops.** `atto_attempt` in `runtime/atto_rt.c` runs the turn, and `atto_panic` jumps back to it with `longjmp`. Generated code has no jumps. The other choice was to check a flag after every call and every checked operation that can panic, which would slow down code that never fails. On an Apple silicon Mac, a message that only adds to a total takes about 6 ns instead of 2 ns. macOS has to use `_setjmp`: plain `setjmp` also saves the signal mask, which took 270 ns.

**What differs from the specification:**

- **No backoff.** The specification starts with a 10 ms wait that doubles. With one thread, waiting would hold up every other actor.
- **The limit is per actor.** The specification gives it to a supervisor, and there are no supervisors here yet.
- **Time is processor time**, from C's `clock()`, not elapsed time. It stands still while the process is paused, waits for a CPU or is blocked on output. Earlier failures then expire later, so an actor can end sooner than the specification says, but it never gets more restarts. In return, a busy machine does not change what a program does, and standard C is enough. Timers or I/O would need an elapsed-time clock. `tests/runtime/restart_limit.c` checks the exact boundary with a clock of its own.
- **`send` to an ended actor** fails as `TERMINATED` only if the program reads the result. Otherwise the message is counted as abandoned.
- **The exit status is still `main`'s**, even when an actor has ended. The specification leaves this open.

## Built: actors that send and start actors

An actor can start any actor of its file and send to it, and can pass the `ActorRef` to its own functions. It can't keep one in its state or in a message yet, because both hold only `int` and `bool`. So an actor can send only to actors that it started in the same turn.

- **A turn's sends and starts count only if it succeeds**, as the [commit rule](https://github.com/atto-lang/atto-spec/blob/main/spec/18-runtime-guarantees.md#commit) asks. No other code runs during a turn, so they go straight into the queue and the table. A failed turn cuts both back to where they were.
- **Order:** mail joins the one queue in the order the turns ran, and within a turn in the order it was sent.
- **Room:** turns have 1,024 places in the queue that `main` cannot fill (`-DATTO_TURN_MAIL_CAPACITY=<n>`). A turn can't handle a message to make room, because that would start a turn within a turn. So when every place is taken, its `send` panics with code 16, and the turn fails as above.

A turn that reads the result of `send` is told `FULL` instead and goes on, see [below](#built-a-result-for-send).

The reference host follows the same rules. When it restarts an actor, it gives it the earlier messages again, so it must ignore what those send and hand back the actors they started.

## Built: starting values

```
define actor Worker as
    init { int seed; int step; }
    state { let int count; }
    on_start(): void {
        const data = self.take_init();
        self.handle_state(critical-write |s| -> { s.count = data.seed + data.step; });
        return;
    }
    receive(ActorMail<int> mail): void { ... }
end
val w = spawn Worker() with { init { step = 2; seed = 40; } };
```

This is the [integer startup profile](https://github.com/atto-lang/atto-spec/blob/main/language/actor-spawn-options-v1.md#integer-startup-profile-and-recovery). The shared frontend checks it, so these rules hold in every backend that uses it:

- **Values:** up to 256, all `int`, and a spawn must give each one exactly once. They are evaluated in the order they are written, and copied when the actor is started.
- **Taking them:** only the first statement of `on_start` can do it.
- **Fields** are declared in the actor's `state { ... }` block. `let int count;` has no first value, so `on_start` must set it on every path, and may not read it before. Only an actor with `on_start` can have such a field. `on_start` can't set a field that already has a first value.
- **`on_start` only computes values and sets fields** for now. It can't print, call, send or start actors.

In the emitted C:

- **When it runs:** as a step of its own, before the next message that any actor handles. So an actor has started before its first message, and a turn never runs inside another. Actors start in the order they were spawned.
- **A failed turn** drops the actors it spawned before they start.
- **After a restart** `on_start` does not run again. The actor goes on with its last good state, which has everything that `on_start` set. Nobody can tell the difference, because `on_start` has no other effect.
- **When `on_start` fails,** the actor ends at once. The same values would fail in the same way again, so a restart can't help. Its messages are counted as abandoned.

**An open conflict in the specification.** Chapter 18 (decided) says that a restarted actor begins with its last committed state. The older sample `conformance/actor-init/restart.atto` expects it to begin with its starting values: 42 instead of 46. This backend follows chapter 18, and `tests/corpus/actor_start_restart.atto` shows it.

## Built: a result for `send`

```
match worker.send(42) over
    on Ok(ack) -> { stdio.println(ack.sequence); }
    on Err(err) -> { stdio.println(err.message); }
end
if worker.send(43).is_err() then return 1; fi
```

`send` returns `Result<Ack, SendError>`, as in [chapter 05](https://github.com/atto-lang/atto-spec/blob/main/spec/05-actors-and-state.md#mailboxes-and-sends). `Ok` means only that the message has a place in the queue, not that it was handled. `ack.sequence` is the `mail.sequence` that the receiver sees.

| `err.code` | Name | When |
| --- | --- | --- |
| 1 | `FULL` | An actor sends and every place in the queue is taken. `main` never gets this, because it makes room by handling the oldest messages. |
| 2 | `CLOSED` | Never in this backend, because nothing stops an actor but its own failures. |
| 3 | `TERMINATED` | The actor failed too often, or its `on_start` failed. |

The codes are those of the general actors in the LLVM backend. The words in `err.message` may differ between backends.

- **A refused message is the sender's problem.** It is not counted as abandoned. An accepted one still is, if its actor ends before handling it.
- **A program that ignores the result** behaves as before: a full queue makes the sending turn fail with code 16, and mail to an ended actor is counted as abandoned. So no message is lost silently.
- **A failed turn** takes back the messages it sent, so their sequence numbers are used again.
- **Not yet:** `ack` and `err` can't be stored in fields or sent, and there is no `unwrap()` or postfix `?` for this result.

## Planned: strings and objects in state and messages

The shared frontend has to accept these first. Two rules then keep the table above true:

- **Messages are copied on send** into the queue's own memory, and live until their turn ends.
- **State is copied at the end of a turn.** Each actor owns two halves. A successful turn copies everything its state still uses into the unused half, then switches to it. Old values need no separate freeing. A turn that changes no such field copies nothing.

Copying costs time in proportion to the state that is still in use, not to what the turn made. It needs no reference counts, no garbage collector and no write barrier.

## Planned: memory in `main` and in long loops

`main` still never frees. The next step is to give back what a function call made when nothing can refer to it afterwards: the result is a number, and the function stores no string or object in one it was given. This changes at which allocation a program runs out of memory, so those programs move to `tests/beyond/`.

## Planned: several threads

Actors share nothing, and every function receives its state as an argument, so turns of different actors could run in parallel. The queue, the actor table, output and the area in use are per program today and would become per thread or locked.
