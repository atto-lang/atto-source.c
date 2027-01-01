// Run a reference guest Wasm module the way its contract describes
// (`atto.browser.guest.v2` in the frontend's wasm.rs): `main` first, then one
// message at a time, in the order sent. Every actor has an instance of its own.
//
// When a message fails, its actor restarts from the state it had before. The
// guest cannot hand that state over, so the host makes a new instance and gives
// it every message that succeeded so far again, with printing turned off.
import { javaDouble } from './java_double.mjs';

// As in runtime/atto_rt_actor.h: a send to a full queue first handles the
// oldest message.
const MAIL_CAPACITY = 1024;
// Also from there. The time limit is left out: no test runs for that long.
const MAX_RESTARTS = 3;

export async function reference(wasmBytes) {
  const module = await WebAssembly.compile(wasmBytes);
  const dec = new TextDecoder('utf-8', { ignoreBOM: true });
  const actors = [], queue = [];
  const notices = []; // what the runtime reports about actors
  let out = '', muted = false;
  const print = (text) => { if (!muted) out += text; };
  let running; // the instance whose code failed, if any

  const enter = (actor, run) => {
    const before = running;
    running = actor.instance;
    run();
    running = before; // not after a failure: the caller reads its panic code
  };
  const start = () => {
    let instance;
    const atto = {
      print_i64: (n) => { print(n.toString()); },
      print_f64: (v) => { print(javaDouble(v)); },
      print_bool: (b) => { print(b ? 'true' : 'false'); },
      print_str: (off, len) => {
        if (len === 0) return; // with only empty literals, no memory is exported
        print(dec.decode(new Uint8Array(instance.exports.memory.buffer, off, len)));
      },
      print_newline: () => { print('\n'); },
      actor_spawn: (type) => {
        const actor = { type, instance: start(), received: 0n, handled: [], restarts: 0, ended: false, abandoned: 0 };
        enter(actor, () => actor.instance.exports.actor_init(type));
        return actors.push(actor) - 1;
      },
      actor_send: (to, value) => {
        if (queue.length === MAIL_CAPACITY) turn();
        queue.push({ to, value });
      },
    };
    instance = new WebAssembly.Instance(module, { atto });
    return instance;
  };
  const turn = () => {
    const { to, value } = queue.shift();
    const actor = actors[to];
    if (actor.ended) { actor.abandoned++; return; }
    const mail = [value, actor.received++];
    const receive = ([v, sequence]) => actor.instance.exports.actor_receive(actor.type, v, sequence);
    const before = running;
    try {
      enter(actor, () => receive(mail));
      actor.handled.push(mail);
    } catch (e) {
      const code = panicCode(e);
      if (!code) throw e;
      actor.ended = actor.restarts++ === MAX_RESTARTS;
      notices.push(`ACTOR:${to} PANIC:${code} ${actor.ended ? 'ENDED' : 'RESTARTED'}`);
      if (!actor.ended) {
        actor.instance = start();
        muted = true;
        enter(actor, () => { actor.instance.exports.actor_init(actor.type); actor.handled.forEach(receive); });
        muted = false;
      }
      running = before;
    }
  };
  // The code of the panic that stopped the running instance; 0 for a trap
  // without one. Anything else is not the guest's doing.
  const panicCode = (e) => {
    const code = running.exports.panic_code?.value;
    if (!(e instanceof WebAssembly.RuntimeError) || code === undefined) throw e;
    return code;
  };
  const ended = (status) => ({ stdout: out, status: [...notices, status].join('; ') });

  const known = ['print_i64', 'print_f64', 'print_bool', 'print_str', 'print_newline', 'actor_spawn', 'actor_send'];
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
    actors.forEach((a, i) => { if (a.abandoned) notices.push(`ACTOR:${i} ABANDONED:${a.abandoned}`); });
    return ended(`RESULT:${result}`);
  } catch (e) {
    if (e instanceof WebAssembly.Exception) return ended('UNCAUGHT');
    const code = panicCode(e);
    // A trap without a panic code has nothing to compare.
    return code === 0 ? { stdout: out, status: `TRAP:${e.message}` } : ended(`PANIC:${code}`);
  }
}
