// How a program built by attoc-c ended, in the form reference.mjs uses: what the
// runtime reported about actors, then the last line. Null if the last line and
// the exit status do not fit together.
export function nativeStatus({ status, signal, stderr }) {
  const lines = stderr.trim().split('\n');
  const last = lines.at(-1);
  const exit = last.startsWith('RESULT:') ? 0 : last.startsWith('PANIC:') ? 101 : last === 'UNCAUGHT' ? 103 : null;
  if (signal !== null || status !== exit) return null;
  return [...lines.filter((l) => /^ACTOR:\d+ /.test(l)), last].join('; ');
}
