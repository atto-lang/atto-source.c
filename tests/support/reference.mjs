// Run a reference guest Wasm module the way its contract describes
// (`atto.browser.guest.v2` in the frontend's wasm.rs): `main` first, then one
// message at a time, in the order sent. Every actor has an instance of its own.
//
// When a message fails, its actor restarts from the state it had before. The
// guest cannot hand that state over, so the host makes a new instance and gives
// it every message that succeeded so far again. Nothing it prints or sends then
// counts, and a spawn gives the actor that it started the first time.
//
// What a failed message sent and started is dropped.
//
// An actor's on_start runs before the next message is handled, as a step of its
// own. When it fails, the actor ends, because it would fail in the same way again.
import { javaDouble } from './java_double.mjs';

// As in runtime/atto_rt_actor.h: when `main` sends to a full queue, the oldest
// messages are handled first. An actor has more places, and then its send panics.
// So does one spawn too many, in `main` as well.
const MAIL_CAPACITY = 1024, TURN_MAIL_CAPACITY = 1024, PANIC_MAIL = 16;
const MAX_ACTORS = 1024, PANIC_HEAP = 3;
class HostPanic extends Error {
  constructor(code) { super(`panic ${code}`); this.code = code; }
}
// Also from there. The time limit is left out: no test runs for that long.
const MAX_RESTARTS = 3;

export async function reference(wasmBytes) {
  const module = await WebAssembly.compile(wasmBytes);
  const dec = new TextDecoder('utf-8', { ignoreBOM: true });
  const actors = [], queue = [];
  const notices = []; // what the runtime reports about actors
  let out = '';
  let spawned = null; // actors that the running message has started; null in `main`
  let replay = null; // while a message is given again: those it started the first time
  const print = (text) => { if (!replay) out += text; };
  let running; // the instance whose code failed, if any

  const enter = (actor, run) => {
    const before = running;
    running = actor.instance;
    run();
    running = before; // not after a failure: the caller reads its panic code
  };
  let put = []; // starting values for the next spawn
  let unstarted = 0; // the first actor whose on_start has not run
  const start = (init = []) => {
    let instance;
    const atto = {
      actor_init_put: (value, index) => { put[index] = value; },
      actor_init_get: (index) => init[index],
      print_i64: (n) => { print(n.toString()); },
      print_f64: (v) => { print(javaDouble(v)); },
      print_bool: (b) => { print(b ? 'true' : 'false'); },
      print_str: (off, len) => {
        if (len === 0) return; // with only empty literals, no memory is exported
        print(dec.decode(new Uint8Array(instance.exports.memory.buffer, off, len)));
      },
      print_newline: () => { print('\n'); },
      actor_spawn: (type) => {
        const values = put;
        put = [];
        if (replay) return replay.shift();
        if (actors.length === MAX_ACTORS) throw new HostPanic(PANIC_HEAP);
        const actor = { type, values, instance: start(values), received: 0n, handled: [], restarts: 0, ended: false, abandoned: 0 };
        enter(actor, () => actor.instance.exports.actor_init(type));
        spawned?.push(actors.length);
        return actors.push(actor) - 1;
      },
      actor_send: (to, value) => {
        if (replay) return;
        if (spawned) {
          if (queue.length === MAIL_CAPACITY + TURN_MAIL_CAPACITY) throw new HostPanic(PANIC_MAIL);
        } else {
          while (queue.length >= MAIL_CAPACITY) turn();
        }
        queue.push({ to, value });
      },
    };
    instance = new WebAssembly.Instance(module, { atto });
    return instance;
  };
  const onStart = (actor) => actor.instance.exports.actor_start?.(actor.type);
  const startActors = () => {
    for (; unstarted < actors.length; unstarted++) {
      const actor = actors[unstarted], before = running;
      try {
        enter(actor, () => onStart(actor));
      } catch (e) {
        const code = panicCode(e);
        if (!code) throw e;
        actor.ended = true;
        notices.push(`ACTOR:${unstarted} PANIC:${code} ENDED`);
        running = before;
      }
    }
  };
  const turn = () => {
    startActors();
    const { to, value } = queue.shift();
    const actor = actors[to];
    if (actor.ended) { actor.abandoned++; return; }
    const mail = [value, actor.received++];
    const receive = ([v, sequence]) => actor.instance.exports.actor_receive(actor.type, v, sequence);
    const before = running, waiting = queue.length, started = actors.length;
    try {
      spawned = [];
      enter(actor, () => receive(mail));
      actor.handled.push({ mail, spawned });
    } catch (e) {
      const code = panicCode(e);
      if (!code) throw e;
      queue.length = waiting;
      actors.length = started;
      actor.ended = actor.restarts++ === MAX_RESTARTS;
      notices.push(`ACTOR:${to} PANIC:${code} ${actor.ended ? 'ENDED' : 'RESTARTED'}`);
      if (!actor.ended) {
        actor.instance = start(actor.values);
        replay = [];
        enter(actor, () => {
          actor.instance.exports.actor_init(actor.type);
          onStart(actor);
          for (const h of actor.handled) { replay = [...h.spawned]; receive(h.mail); }
        });
        replay = null;
      }
      running = before;
    } finally {
      spawned = null;
    }
  };
  // The code of the panic that stopped the running instance; 0 for a trap
  // without one. Anything else is not the guest's doing.
  const panicCode = (e) => {
    if (e instanceof HostPanic) return e.code;
    const code = running.exports.panic_code?.value;
    if (!(e instanceof WebAssembly.RuntimeError) || code === undefined) throw e;
    return code;
  };
  const ended = (status) => ({ stdout: out, status: [...notices, status].join('; ') });

  const known = ['print_i64', 'print_f64', 'print_bool', 'print_str', 'print_newline', 'actor_spawn', 'actor_send',
    'actor_init_put', 'actor_init_get'];
  for (const { module: from, name } of WebAssembly.Module.imports(module)) {
    if (from !== 'atto' || !known.includes(name)) {
      return { notExecuted: `reference import ${from}.${name} unsupported by harness` };
    }
  }
  const main = start();
  running = main;
  try {
    const result = BigInt(main.exports.main() ?? 0);
    while (queue.length) turn();
    startActors();
    actors.forEach((a, i) => { if (a.abandoned) notices.push(`ACTOR:${i} ABANDONED:${a.abandoned}`); });
    return ended(`RESULT:${result}`);
  } catch (e) {
    if (e instanceof WebAssembly.Exception) return ended('UNCAUGHT');
    const code = panicCode(e);
    // A trap without a panic code has nothing to compare.
    return code === 0 ? { stdout: out, status: `TRAP:${e.message}` } : ended(`PANIC:${code}`);
  }
}
