// Differential parity against atto-source.llvm's native output.
//
// The reference is oreslang-llvmc: a C++ compiler with its own lexer, parser,
// checker and LLVM lowering. It shares no code with the Rust frontend attoc-c
// uses, so this lane can also expose frontend bugs that tests/parity.mjs cannot.
//
// Env:
//   LLVM_REF    directory from scripts/build_llvm_reference.sh
//               (default build/llvm-reference)
//   LLVM_CLANG  clang matching that LLVM version (default clang)
//   ATTOC_C, CC, OPT_LEVELS  as in tests/parity.mjs
//
// What is compared: stdout, and how the program ended. Two limits of the
// reference's exit protocol are handled explicitly:
//   - overflow is llvm.trap, which carries no panic code. Any attoc-c PANIC
//     must match a trap signal, but the code itself is only checked against
//     Wasm in tests/parity.mjs;
//   - main's result is the exit status. Results outside 0..255 become status 1,
//     so a corpus result of 1 or above 255 is an error here, not a pass.
// Programs the reference rejects must be listed in tests/llvm_unsupported.json
// with the expected diagnostic, and are reported as `unsupported`.
import { existsSync, readdirSync, readFileSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join, dirname, basename, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const attoc = process.env.ATTOC_C || join(root, 'target', 'debug', 'attoc-c');
const ref = resolve(process.env.LLVM_REF || join(root, 'build', 'llvm-reference'));
const llvmc = join(ref, 'oreslang-llvmc');
const clang = process.env.LLVM_CLANG || 'clang';
const cc = process.env.CC || 'cc';
const opts = (process.env.OPT_LEVELS || '-O0 -O2').split(/\s+/).filter(Boolean);
const unsupported = JSON.parse(readFileSync(join(root, 'tests', 'llvm_unsupported.json'), 'utf8'));

if (!existsSync(llvmc)) {
  console.log(`not executed: no ${llvmc}; run scripts/build_llvm_reference.sh first`);
  process.exit(1);
}
const pinned = /^atto-compiler-browser = .*rev = "([0-9a-f]{40})"/m.exec(readFileSync(join(root, 'Cargo.toml'), 'utf8'))?.[1];
const built = readFileSync(join(ref, 'REV'), 'utf8').trim();
if (!pinned || built !== pinned) {
  console.log(`not executed: reference is ${built}, but Cargo.toml pins ${pinned}`);
  process.exit(1);
}

function run(cmd, args, timeout = 60000) {
  const r = spawnSync(cmd, args, { encoding: 'utf8', timeout, killSignal: 'SIGKILL', maxBuffer: 1 << 26 });
  if (r.error) throw r.error;
  return r;
}
function must(cmd, args) {
  const r = run(cmd, args);
  if (r.status !== 0) throw new Error(`${basename(cmd)} failed: ${r.stderr.trim()}`);
  return r;
}

console.log(`# reference: oreslang-llvmc at atto-source.llvm ${built}`);
console.log(`# clang: ${must(clang, ['--version']).stdout.split('\n')[0]}`);
console.log(`# cc: ${cc} (${must(cc, ['--version']).stdout.split('\n')[0]})`);

// Programs that reach a limit the two backends set differently.
const DIFFERENT_LIMITS = {
  panic_option_memory: 'it allows 65,535 Option values and then exits with 1, without a panic',
  panic_recursion: 'it has no recursion limit',
  panic_string_memory: 'its string memory is larger than 1 MiB',
};
const TRAPS = new Set(['SIGILL', 'SIGTRAP']);
const count = { passed: 0, failed: 0, unsupported: 0 };
const report = (kind, text) => { count[kind]++; console.log(`${kind} ${text}`); };
const work = mkdtempSync(join(tmpdir(), 'atto-llvm-parity-'));
try {
  const programs = new Map(readdirSync(join(root, 'tests', 'corpus'))
    .filter((f) => f.endsWith('.atto')).map((f) => [basename(f, '.atto'), join(root, 'tests', 'corpus', f)]));
  const names = [...programs.keys()].sort();
  for (const name of Object.keys(unsupported)) {
    if (!names.includes(name)) report('failed', `${name}: listed as unsupported but not in the corpus`);
  }
  for (const name of names) {
    if (DIFFERENT_LIMITS[name]) { report('unsupported', `${name}: not compared, ${DIFFERENT_LIMITS[name]}`); continue; }
    try {
      const src = programs.get(name);
      const ir = run(llvmc, [src]);
      const reason = unsupported[name];
      if (ir.status !== 0) {
        if (reason && ir.stderr.includes(reason)) report('unsupported', `${name}: ${ir.stderr.trim()}`);
        else report('failed', `${name}: unexpected rejection by the reference: ${ir.stderr.trim()}`);
        continue;
      }
      if (reason) {
        report('failed', `${name}: the reference now accepts this; remove it from tests/llvm_unsupported.json`);
        continue;
      }
      const ll = join(work, `${name}.ll`);
      const refExe = join(work, `${name}-llvm`);
      writeFileSync(ll, ir.stdout);
      must(clang, ['-Wno-override-module', '-O2', '-pthread', '-I', ref, ll,
        join(ref, 'NativeStringRegion.c'), join(ref, 'NativeRecordRegion.c'), '-o', refExe]);
      const want = run(refExe, []);

      const c = join(work, `${name}.c`);
      must(attoc, [src, '-o', c]);
      for (const opt of opts) {
        const exe = join(work, `${name}-c${opt}`);
        must(cc, ['-std=c11', opt, '-I', join(root, 'runtime'), c, join(root, 'runtime', 'atto_rt.c'), '-o', exe]);
        const got = run(exe, []);
        const last = got.stderr.trim().split('\n').pop();
        const result = got.status === 0 ? /^RESULT:(-?\d+)$/.exec(last)?.[1] : undefined;
        const panicked = got.status === 101 && /^PANIC:\d+$/.test(last);
        let ended;
        if (panicked) {
          ended = want.signal !== null && TRAPS.has(want.signal);
        } else if (result !== undefined) {
          const n = BigInt(result);
          if (n === 1n || n < 0n || n > 255n) {
            report('failed', `${name} ${opt}: main result ${n} is ambiguous in the reference's exit status`);
            continue;
          }
          ended = want.signal === null && BigInt(want.status) === n;
        } else {
          ended = false;
        }
        if (ended && got.stdout === want.stdout) {
          report('passed', `${name} ${opt}: ${last} = llvm ${want.signal ?? `exit ${want.status}`}`);
        } else {
          report('failed', `${name} ${opt}:\n  attoc-c ${JSON.stringify({ stdout: got.stdout, status: got.status, signal: got.signal, last })}` +
            `\n  llvm    ${JSON.stringify({ stdout: want.stdout, status: want.status, signal: want.signal })}`);
        }
      }
    } catch (e) {
      report('failed', `${name}: ${e.message}`);
    }
  }
} finally {
  rmSync(work, { recursive: true, force: true });
}
console.log(`# summary: ${count.passed} passed, ${count.failed} failed, ${count.unsupported} unsupported by the reference`);
if (count.passed === 0) console.log('# no case executed: this is not a pass');
process.exit(count.failed || count.passed === 0 ? 1 : 0);
