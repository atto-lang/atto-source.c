// Run a reference guest Wasm module the way its contract describes
// (`atto.browser.guest.v2` in the frontend's wasm.rs): `main` first, then one
// message at a time, in the order sent. Every actor has an instance of its own.
import { javaDouble } from './java_double.mjs';

// As in runtime/atto_rt_actor.h: a send to a full queue first handles the
// oldest message.
const MAIL_CAPACITY = 1024;

export async function reference(wasmBytes) {
  const module = await WebAssembly.compile(wasmBytes);
  const dec = new TextDecoder('utf-8', { ignoreBOM: true });
  const actors = [], queue = [];
  let out = '';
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
      print_i64: (n) => { out += n.toString(); },
      print_f64: (v) => { out += javaDouble(v); },
      print_bool: (b) => { out += b ? 'true' : 'false'; },
      print_str: (off, len) => {
        if (len === 0) return; // with only empty literals, no memory is exported
        out += dec.decode(new Uint8Array(instance.exports.memory.buffer, off, len));
      },
      print_newline: () => { out += '\n'; },
      actor_spawn: (type) => {
        const actor = { type, instance: start(), received: 0n };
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
    enter(actor, () => actor.instance.exports.actor_receive(actor.type, value, actor.received++));
  };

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
    return { stdout: out, status: `RESULT:${result}` };
  } catch (e) {
    if (e instanceof WebAssembly.Exception) return { stdout: out, status: 'UNCAUGHT' };
    const code = running.exports.panic_code?.value;
    if (!(e instanceof WebAssembly.RuntimeError) || code === undefined) throw e;
    // A trap without a panic code has nothing to compare.
    return { stdout: out, status: code === 0 ? `TRAP:${e.message}` : `PANIC:${code}` };
  }
}
