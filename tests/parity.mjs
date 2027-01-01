// Differential parity: attoc-c -> C -> native binary versus the shared
// frontend's guest Wasm, both from the same .atto source. No host-side
// interpretation of Atto: the reference is real compiled guest code.
//
// Env:
//   ATTOC_C     path to the attoc-c binary (default target/debug/attoc-c)
//   CC          C compiler (default cc)
//   OPT_LEVELS  space-separated optimisation flags (default "-O0 -O2")
//   SANITIZE=1  add -fsanitize=undefined,address with no recovery
//   PORTABLE=1  force the portable checked-math form (-DATTO_PORTABLE_CHECKED)
//   SOFT_I64=1  use freestanding shift-based arithmetic
//   STRICT=0    drop -pedantic-errors and -Werror (for compilers without them)
//
// Every compared case prints one line: `passed`, `failed` or `not executed`.
import { readdirSync, readFileSync, mkdtempSync, rmSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join, dirname, basename } from 'node:path';
import { fileURLToPath } from 'node:url';
import { javaDouble } from './support/java_double.mjs';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const attoc = process.env.ATTOC_C || join(root, 'target', 'debug', 'attoc-c');
const cc = process.env.CC || 'cc';
const opts = (process.env.OPT_LEVELS || '-O0 -O2').split(/\s+/).filter(Boolean);
const strict = process.env.STRICT !== '0';
const sanitize = process.env.SANITIZE === '1';
const soft = process.env.SOFT_I64 === '1';
const portable = process.env.PORTABLE === '1';

function run(cmd, args, opts = {}) {
  const r = spawnSync(cmd, args, { encoding: 'utf8', timeout: 60000, ...opts });
  if (r.error) throw r.error;
  return r;
}

const ccVersion = run(cc, ['--version']).stdout.split('\n')[0];
console.log(`# attoc-c: ${run(attoc, ['--version']).stdout.trim()}`);
console.log(`# cc: ${cc} (${ccVersion})`);
console.log(`# node: ${process.version}; flags: ${opts.join(' ')}${sanitize ? ' +ubsan/asan' : ''}${portable ? ' +portable-checked' : ''}${soft ? ' +soft-i64' : ''}`);

async function reference(wasmBytes) {
  let out = '';
  let instance;
  const dec = new TextDecoder('utf-8', { ignoreBOM: true });
  const imports = {
    atto: {
      print_i64: (n) => { out += n.toString(); },
      print_f64: (v) => { out += javaDouble(v); },
      print_bool: (b) => { out += b ? 'true' : 'false'; },
      print_str: (off, len) => {
        if (len === 0) return; // with only empty literals, no memory is exported
        out += dec.decode(new Uint8Array(instance.exports.memory.buffer, off, len));
      },
      print_newline: () => { out += '\n'; },
    },
  };
  const module = await WebAssembly.compile(wasmBytes);
  const wanted = {};
  for (const imp of WebAssembly.Module.imports(module)) {
    if (!imports[imp.module] || !imports[imp.module][imp.name]) {
      return { notExecuted: `reference import ${imp.module}.${imp.name} unsupported by harness` };
    }
    (wanted[imp.module] ||= {})[imp.name] = imports[imp.module][imp.name];
  }
  instance = await WebAssembly.instantiate(module, wanted);
  try {
    const result = instance.exports.main();
    return { stdout: out, status: `RESULT:${BigInt(result)}` };
  } catch (e) {
    if (e instanceof WebAssembly.Exception) return { stdout: out, status: 'UNCAUGHT' };
    const code = instance.exports.panic_code?.value;
    if (!(e instanceof WebAssembly.RuntimeError) || code === undefined) throw e;
    // A trap without a panic code has nothing to compare.
    return { stdout: out, status: code === 0 ? `TRAP:${e.message}` : `PANIC:${code}` };
  }
}

function nativeStatus(r) {
  const lines = r.stderr.trim().split('\n');
  const last = lines[lines.length - 1] || '';
  if (r.status === 0 && last.startsWith('RESULT:')) return last;
  if (r.status === 101 && last.startsWith('PANIC:')) return last;
  if (r.status === 103 && last === 'UNCAUGHT') return last;
  return `UNEXPECTED(status=${r.status} signal=${r.signal}): ${r.stderr.trim()}`;
}

const work = mkdtempSync(join(tmpdir(), 'atto-c-parity-'));
let failed = 0, passed = 0, notExecuted = 0;
try {
  const rtObjFlags = (opt) => [
    '-std=c11', opt, '-I', join(root, 'runtime'),
    ...(strict ? ['-pedantic-errors', '-Wall', '-Wextra', '-Werror', '-Wno-unused-parameter',
                  '-Wno-unused-variable', '-Wno-unused-but-set-variable'] : []),
    ...(sanitize ? ['-fsanitize=undefined,address', '-fno-sanitize-recover=all'] : []),
    ...(soft ? ['-DATTO_SOFT_I64'] : []),
    ...(portable ? ['-DATTO_PORTABLE_CHECKED'] : []),
  ];

  const corpus = join(root, 'tests', 'corpus');
  for (const file of readdirSync(corpus).filter((f) => f.endsWith('.atto')).sort()) {
    const src = join(corpus, file);
    const name = basename(file, '.atto');
    const c = join(work, `${name}.c`);
    const wasm = join(work, `${name}.wasm`);
    let r = run(attoc, [src, '-o', c]);
    if (r.status !== 0) { console.log(`failed ${name}: attoc-c: ${r.stderr.trim()}`); failed++; continue; }
    r = run(attoc, ['--emit=reference-wasm', src, '-o', wasm]);
    if (r.status !== 0) { console.log(`not executed ${name}: reference: ${r.stderr.trim()}`); notExecuted++; continue; }
    const ref = await reference(readFileSync(wasm));
    if (ref.notExecuted) { console.log(`not executed ${name}: ${ref.notExecuted}`); notExecuted++; continue; }

    for (const opt of opts) {
      const exe = join(work, `${name}${opt}`);
      r = run(cc, [...rtObjFlags(opt), c, join(root, 'runtime', 'atto_rt.c'), '-o', exe]);
      if (r.status !== 0) { console.log(`failed ${name} ${opt}: cc: ${r.stderr.trim()}`); failed++; continue; }
      const g = run(exe, [], { env: { ...process.env, ASAN_OPTIONS: 'detect_leaks=0' } });
      const got = { stdout: g.stdout, status: nativeStatus(g) };
      if (got.stdout === ref.stdout && got.status === ref.status) {
        console.log(`passed ${name} ${opt}: ${got.status}`);
        passed++;
      } else {
        console.log(`failed ${name} ${opt}:\n  native    ${JSON.stringify(got)}\n  reference ${JSON.stringify(ref)}`);
        failed++;
      }
    }
  }

  // Negative cases: unsupported constructs must fail closed, never emit C.
  const unsupported = join(root, 'tests', 'unsupported');
  for (const file of readdirSync(unsupported).filter((f) => f.endsWith('.atto')).sort()) {
    const name = basename(file, '.atto');
    const r = run(attoc, [join(unsupported, file), '-o', join(work, `${name}.c`)]);
    if (r.status === 1 && /E_C_UNSUPPORTED/.test(r.stderr)) {
      console.log(`passed unsupported/${name}: rejected`);
      passed++;
    } else {
      console.log(`failed unsupported/${name}: expected E_C_UNSUPPORTED, got status ${r.status}: ${r.stderr.trim()}`);
      failed++;
    }
  }
} finally {
  rmSync(work, { recursive: true, force: true });
}

console.log(`# summary: ${passed} passed, ${failed} failed, ${notExecuted} not executed`);
if (passed === 0) { console.log('# no case executed: this is not a pass'); process.exit(1); }
process.exit(failed || notExecuted ? 1 : 0);
