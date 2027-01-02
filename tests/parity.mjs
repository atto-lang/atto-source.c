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
//   ONLY        run only the cases whose name contains this text
//   STRICT=0    drop -pedantic-errors and -Werror (for compilers without them)
//
// Every compared case prints one line: `passed`, `failed` or `not executed`.
import { readdirSync, readFileSync, mkdtempSync, rmSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join, dirname, basename } from 'node:path';
import { fileURLToPath } from 'node:url';
import { nativeStatus } from './support/native_status.mjs';
import { reference } from './support/reference.mjs';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const attoc = process.env.ATTOC_C || join(root, 'target', 'debug', 'attoc-c');
const cc = process.env.CC || 'cc';
const opts = (process.env.OPT_LEVELS || '-O0 -O2').split(/\s+/).filter(Boolean);
const strict = process.env.STRICT !== '0';
const sanitize = process.env.SANITIZE === '1';
const soft = process.env.SOFT_I64 === '1';
const portable = process.env.PORTABLE === '1';
const chosen = (file) => file.endsWith('.atto') && file.includes(process.env.ONLY || '');

function run(cmd, args, opts = {}) {
  const r = spawnSync(cmd, args, { encoding: 'utf8', timeout: 60000, ...opts });
  if (r.error) throw r.error;
  return r;
}

const ccVersion = run(cc, ['--version']).stdout.split('\n')[0];
console.log(`# attoc-c: ${run(attoc, ['--version']).stdout.trim()}`);
console.log(`# cc: ${cc} (${ccVersion})`);
console.log(`# node: ${process.version}; flags: ${opts.join(' ')}${sanitize ? ' +ubsan/asan' : ''}${portable ? ' +portable-checked' : ''}${soft ? ' +soft-i64' : ''}`);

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

  // Programs in tests/beyond/ need more than the reference can do. Their first
  // lines say what the native binary must print and how the reference stops. A
  // `flags` line adds C compiler flags, to build with other limits.
  const corpus = join(root, 'tests', 'corpus'), beyond = join(root, 'tests', 'beyond');
  const cases = [corpus, beyond].flatMap((dir) => readdirSync(dir).filter(chosen).sort().map((f) => join(dir, f)));
  for (const src of cases) {
    const name = basename(src, '.atto');
    const c = join(work, `${name}.c`);
    const wasm = join(work, `${name}.wasm`);
    let r = run(attoc, [src, '-o', c]);
    if (r.status !== 0) { console.log(`failed ${name}: attoc-c: ${r.stderr.trim()}`); failed++; continue; }
    r = run(attoc, ['--emit=reference-wasm', src, '-o', wasm]);
    if (r.status !== 0) { console.log(`not executed ${name}: reference: ${r.stderr.trim()}`); notExecuted++; continue; }
    let ref = await reference(readFileSync(wasm));
    let flags = [];
    if (ref.notExecuted) { console.log(`not executed ${name}: ${ref.notExecuted}`); notExecuted++; continue; }
    // These two cases also pin the expected result independently of the
    // shared frontend and its Wasm reference. Both must restore committed
    // state, drop the failed turn and preserve the other actor's mailbox.
    const startupTrace = {
      actor_start_restart: '44\n46\n',
      actor_start_signed_siblings: '-2\n42\n44\n-42\n-40\n46\n',
    }[name];
    if (startupTrace !== undefined &&
        (ref.stdout !== startupTrace || ref.status !== 'ACTOR:0 PANIC:1 RESTARTED; RESULT:0')) {
      console.log(`failed ${name}: unexpected startup recovery ${JSON.stringify(ref)}`);
      failed++;
      continue;
    }
    if (dirname(src) === beyond) {
      const text = readFileSync(src, 'utf8');
      const want = (key, other) => JSON.parse(text.match(new RegExp(`^// ${key}: (.*)$`, 'm'))?.[1] ?? other);
      if (ref.status !== want('reference')) {
        console.log(`failed ${name}: the reference ended with ${ref.status}; move this program to tests/corpus/?`);
        failed++;
        continue;
      }
      ref = { stdout: want('stdout'), status: want('status') };
      flags = want('flags', '[]');
    }

    for (const opt of opts) {
      const exe = join(work, `${name}${opt}`);
      r = run(cc, [...rtObjFlags(opt), ...flags, c, join(root, 'runtime', 'atto_rt.c'), '-o', exe]);
      if (r.status !== 0) { console.log(`failed ${name} ${opt}: cc: ${r.stderr.trim()}`); failed++; continue; }
      const g = run(exe, [], { env: { ...process.env, ASAN_OPTIONS: 'detect_leaks=0' } });
      const got = { stdout: g.stdout, status: nativeStatus(g) ?? `UNEXPECTED(status=${g.status} signal=${g.signal}): ${g.stderr.trim()}` };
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
  for (const file of readdirSync(unsupported).filter(chosen).sort()) {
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
