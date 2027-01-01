// Random differential testing: generated programs must behave the same through
// attoc-c, the reference guest Wasm and, optionally, LLVM native output.
//
// usage: node tests/fuzz.mjs [--seed N] [--count N] [--print]
//   --seed   first seed (default 1); program i uses seed N+i
//   --count  number of programs (default 200)
//   --print  print the program for --seed and exit
//
// The same seeds always give the same programs, so CI runs are repeatable and
// `--seed N --count 1` replays a failure. A failing program is shrunk and
// written to build/fuzz-failures/.
//
// Env:
//   ATTOC_C, CC          as in tests/parity.mjs
//   SANITIZE=0           build only -O2, without the second UBSan + ASan build
//   FUZZ_LLVM=1          use the dialect oreslang-llvmc accepts and compare
//                        with it too (LLVM_REF, LLVM_CLANG as in
//                        tests/llvm_parity.mjs)
//   JOBS                 programs tested at once (default: half the CPUs)
//   RUN_TIMEOUT_MS       how long one generated program may run (default 20000)
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync, existsSync } from 'node:fs';
import { spawn } from 'node:child_process';
import { availableParallelism, tmpdir } from 'node:os';
import { join, dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { generate } from './support/generate.mjs';

const { values: args } = parseArgs({ options: {
  seed: { type: 'string', default: '1' }, count: { type: 'string', default: '200' }, print: { type: 'boolean' },
} });
const first = Number(args.seed);
const total = Number(args.count);
if (!Number.isSafeInteger(first) || !Number.isSafeInteger(total) || total < 1) {
  console.error('--seed and --count must be whole numbers, and --count at least 1');
  process.exit(2);
}
const useLlvm = process.env.FUZZ_LLVM === '1';
const dialect = useLlvm ? 'common' : 'full';
if (args.print) { process.stdout.write(generate(first, dialect)); process.exit(0); }

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const attoc = process.env.ATTOC_C || join(root, 'target', 'debug', 'attoc-c');
const cc = process.env.CC || 'cc';
const ref = resolve(process.env.LLVM_REF || join(root, 'build', 'llvm-reference'));
const clang = process.env.LLVM_CLANG || 'clang';
const jobs = Number(process.env.JOBS) || Math.max(1, Math.floor(availableParallelism() / 2));
// No -Wall -Werror: a valid program may compare a variable with itself, and
// compilers warn about that. tests/parity.mjs covers the warning rules.
const strict = ['-std=c11', '-pedantic-errors'];
const builds = [['-O2', ['-O2']]];
if (process.env.SANITIZE !== '0') {
  builds.push(['-O1 sanitized', ['-O1', '-fsanitize=undefined,address', '-fno-sanitize-recover=all']]);
}

// How long a generated program may run. macOS scans every new executable on its
// first launch, which can take longer than this on a busy machine.
const limit = Number(process.env.RUN_TIMEOUT_MS ?? 20000);
if (!Number.isSafeInteger(limit) || limit < 1) {
  console.error('RUN_TIMEOUT_MS must be a whole number, at least 1');
  process.exit(2);
}

function run(cmd, argv, timeout = Math.max(60000, limit)) {
  return new Promise((done, reject) => {
    const p = spawn(cmd, argv, {
      timeout, killSignal: 'SIGKILL', stdio: ['ignore', 'pipe', 'pipe'],
      env: { ...process.env, ASAN_OPTIONS: 'detect_leaks=0' },
    });
    let stdout = '', stderr = '';
    p.stdout.setEncoding('utf8').on('data', (d) => { stdout += d; });
    p.stderr.setEncoding('utf8').on('data', (d) => { stderr += d; });
    p.on('error', reject);
    p.on('close', (status, signal) => done({ status, signal, stdout, stderr, timedOut: p.killed }));
  });
}
const firstLine = (s) => s.trim().split('\n')[0];

// Shared parts are compiled once per run.
const work = mkdtempSync(join(tmpdir(), 'atto-fuzz-'));
async function must(cmd, argv) {
  const r = await run(cmd, argv);
  if (r.status !== 0) throw new Error(`${cmd} failed: ${r.stderr.trim()}`);
  return r.stdout;
}
async function prepare() {
  console.log(`# attoc-c: ${(await must(attoc, ['--version'])).trim()}`);
  console.log(`# cc: ${cc} (${firstLine(await must(cc, ['--version']))}); builds: ${builds.map((b) => b[0]).join(', ')}`);
  for (const [i, [, flags]] of builds.entries()) {
    await must(cc, [...strict, ...flags, '-I', join(root, 'runtime'), '-c', join(root, 'runtime', 'atto_rt.c'), '-o', join(work, `rt${i}.o`)]);
  }
  if (!useLlvm) return;
  const pinned = /^atto-compiler-browser = .*rev = "([0-9a-f]{40})"/m.exec(readFileSync(join(root, 'Cargo.toml'), 'utf8'))?.[1];
  const rev = existsSync(join(ref, 'REV')) ? readFileSync(join(ref, 'REV'), 'utf8').trim() : 'missing';
  if (rev !== pinned) throw new Error(`LLVM reference is ${rev}, but Cargo.toml pins ${pinned}; run scripts/build_llvm_reference.sh`);
  console.log(`# llvm: oreslang-llvmc at ${rev}; ${firstLine(await must(clang, ['--version']))}`);
  await must(clang, ['-O2', '-pthread', '-c', join(ref, 'NativeStringRegion.c'), '-o', join(work, 'region.o')]);
}

/// Test one program. Returns {kind: 'passed' | <kind of failure>, detail, panicked}.
async function check(source, id) {
  const f = (ext) => join(work, `${id}${ext}`);
  const made = ['.atto', '.wasm', '.c', '.ll', '.llvm', ...builds.map((_, i) => `.exe${i}`)].map(f);
  try {
    writeFileSync(f('.atto'), source);
    let r = await run(attoc, [f('.atto'), '-o', f('.c')]);
    if (r.status !== 0) return { kind: 'attoc-c rejected', detail: r.stderr.trim() };
    r = await run(attoc, ['--emit=reference-wasm', f('.atto'), '-o', f('.wasm')]);
    if (r.status !== 0) return { kind: 'reference rejected', detail: r.stderr.trim() };
    r = await run(process.execPath, [join(root, 'tests', 'support', 'run_reference.mjs'), f('.wasm')], limit);
    if (r.status !== 0) return { kind: 'reference did not finish', detail: `${r.signal ?? ''} ${r.stderr.trim()}` };
    const want = JSON.parse(r.stdout);
    const panicked = want.status.startsWith('PANIC:');

    for (const [i, [name, flags]] of builds.entries()) {
      r = await run(cc, [...strict, ...flags, '-I', join(root, 'runtime'), f('.c'), join(work, `rt${i}.o`), '-o', f(`.exe${i}`)]);
      if (r.status !== 0) return { kind: `cc failed (${name})`, detail: r.stderr.trim() };
      r = await run(f(`.exe${i}`), [], limit);
      if (r.timedOut) return { kind: `C (${name}) did not finish`, detail: `stopped after ${limit} ms` };
      const last = r.stderr.trim().split('\n').pop();
      const expectedExit = last.startsWith('RESULT:') ? 0 : last.startsWith('PANIC:') ? 101 : last === 'UNCAUGHT' ? 103 : null;
      const status = r.status === expectedExit && r.signal === null ? last : `status=${r.status} signal=${r.signal} ${r.stderr.trim()}`;
      if (r.stdout !== want.stdout || status !== want.status) {
        return { kind: `C (${name}) differs from Wasm`, detail: describe({ stdout: r.stdout, status }, want) };
      }
    }
    if (useLlvm) {
      r = await run(join(ref, 'oreslang-llvmc'), [f('.atto')]);
      if (r.status !== 0) return { kind: 'LLVM reference rejected', detail: r.stderr.trim() };
      writeFileSync(f('.ll'), r.stdout);
      r = await run(clang, ['-Wno-override-module', '-O2', '-pthread', f('.ll'), join(work, 'region.o'), '-o', f('.llvm')]);
      if (r.status !== 0) return { kind: 'LLVM link failed', detail: r.stderr.trim() };
      r = await run(f('.llvm'), [], limit);
      if (r.timedOut) return { kind: 'LLVM did not finish', detail: `stopped after ${limit} ms` };
      // Overflow there is a bare trap, and the generated main returns 0.
      const status = ['SIGILL', 'SIGTRAP'].includes(r.signal) ? 'PANIC' : `RESULT:${r.status ?? r.signal}`;
      if (r.stdout !== want.stdout || status !== (panicked ? 'PANIC' : want.status)) {
        return { kind: 'LLVM differs from C and Wasm', detail: describe({ stdout: r.stdout, status }, want) };
      }
    }
    return { kind: 'passed', panicked, lines: want.stdout.split('\n').length - 1 };
  } finally {
    for (const p of made) rmSync(p, { force: true });
  }
}
function describe(got, want) {
  const a = got.stdout.split('\n'), b = want.stdout.split('\n');
  const i = a.findIndex((line, k) => line !== b[k]);
  const at = got.stdout === want.stdout ? 'output is the same' : `first difference at output line ${(i < 0 ? a.length : i) + 1}: ${JSON.stringify(a[i])} vs ${JSON.stringify(b[i])}`;
  return `${at}; ended ${got.status} vs ${want.status}`;
}

/// Delete ever smaller runs of lines while the same kind of failure remains.
async function shrink(source, kind, deadline) {
  let lines = source.split('\n');
  for (let size = lines.length >> 1; size >= 1; size = size > 1 ? size >> 1 : 0) {
    for (let at = 0; at < lines.length && Date.now() < deadline;) {
      const next = [...lines.slice(0, at), ...lines.slice(at + size)];
      if ((await check(next.join('\n'), 'shrink')).kind === kind) lines = next;
      else at += size;
    }
  }
  return lines.join('\n');
}

let failed = 0, passed = 0, panics = 0, outputLines = 0;
try {
  await prepare();
  console.log(`# ${total} programs, dialect ${dialect}, seeds ${first}..${first + total - 1}, ${jobs} at once`);
  const failures = [];
  let next = 0;
  await Promise.all(Array.from({ length: jobs }, async () => {
    while (next < total) {
      const seed = first + next++;
      const source = generate(seed, dialect);
      const r = await check(source, `s${seed}`);
      if (r.kind === 'passed') { passed++; panics += r.panicked ? 1 : 0; outputLines += r.lines; }
      else { failed++; failures.push({ seed, source, ...r }); }
    }
  }));
  // One report per kind of failure: the rest are usually the same bug.
  failures.sort((a, b) => a.seed - b.seed);
  const kinds = [...new Set(failures.map((x) => x.kind))];
  const deadline = Date.now() + 60000; // for all shrinking together
  for (const kind of kinds) {
    const same = failures.filter((x) => x.kind === kind);
    const { seed, source, detail } = same[0];
    const out = join(root, 'build', 'fuzz-failures');
    mkdirSync(out, { recursive: true });
    const small = await shrink(source, kind, deadline);
    writeFileSync(join(out, `${dialect}-${seed}.atto`), source);
    writeFileSync(join(out, `${dialect}-${seed}.min.atto`), small);
    console.log(`failed ${kind}: ${same.length} programs, seeds ${same.slice(0, 10).map((x) => x.seed).join(' ')}${same.length > 10 ? ' ...' : ''}`);
    console.log(`  seed ${seed}: ${detail.split('\n').slice(0, 6).join('\n  ')}`);
    console.log(`  shrunk from ${source.split('\n').length} to ${small.split('\n').length} lines in build/fuzz-failures/${dialect}-${seed}.min.atto:\n${small.trimEnd().replace(/^/gm, '    ')}`);
  }
} catch (e) {
  console.log(`not executed: ${e.message}`);
  process.exitCode = 1;
} finally {
  rmSync(work, { recursive: true, force: true });
}
console.log(`# summary: ${passed} passed, ${failed} failed; ${panics} of the passing programs panicked, ${outputLines} output lines compared`);
if (failed || passed === 0) process.exitCode = 1;
