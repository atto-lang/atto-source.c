// Run one reference guest Wasm module and print {stdout, status} as JSON.
// A separate process, so the caller can put a time limit on it.
import { readFileSync } from 'node:fs';
import { javaDouble } from './java_double.mjs';

let out = '';
let instance;
const imports = {
  atto: {
    print_i64: (n) => { out += n.toString(); },
    print_f64: (v) => { out += javaDouble(v); },
    print_bool: (b) => { out += b ? 'true' : 'false'; },
    print_str: (off, len) => {
      if (len === 0) return; // with only empty literals, no memory is exported
      out += new TextDecoder('utf-8', { ignoreBOM: true }).decode(new Uint8Array(instance.exports.memory.buffer, off, len));
    },
    print_newline: () => { out += '\n'; },
  },
};
instance = (await WebAssembly.instantiate(readFileSync(process.argv[2]), imports)).instance;
let status;
try {
  status = `RESULT:${BigInt(instance.exports.main() ?? 0)}`;
} catch (e) {
  const code = instance.exports.panic_code?.value;
  if (e instanceof WebAssembly.Exception) status = 'UNCAUGHT';
  else if (e instanceof WebAssembly.RuntimeError && code) status = `PANIC:${code}`;
  else throw e;
}
process.stdout.write(JSON.stringify({ stdout: out, status }));
