import { startup } from './frontend.mjs';

const lit = (n) => (n === '-9223372036854775808' ? 'INT64_MIN' : n + 'LL');
export function emit(p) {
  if (p.isolated) throw Error('E_UNSUPPORTED: isoactor scheduling');
  const expr = startup(
    p,
    (k) => 'in.v[' + k + ']',
    (op, a, b) => (op === '+' ? 'atto_add64' : 'atto_sub64') + '(' + a + ',' + b + ')',
  );
  const lines = [
    '#include "atto_rt.h"',
    '#include <inttypes.h>',
    '#include <stdio.h>',
    'typedef struct { int64_t v[' + p.fields.length + ']; } Snapshot;',
    'typedef struct { int64_t state; int ready; } Child;',
    'static Child spawn(Snapshot in){',
    p.guard ? ' if(in.v[' + p.guard.slot + ']==' + lit(p.guard.excluded) + ')atto_unreachable();' : '',
    ' return (Child){' + expr + ',1};',
    '}',
    'static int64_t receive(Child* a,int64_t n){',
    ' if(!a->ready)atto_unreachable();',
    p.counter ? ' if(!n){a->ready=0;return 0;} a->state=atto_add64(a->state,n);' : ' (void)n; a->ready=0;',
    ' return a->state;',
    '}',
    'int64_t atto_guest_main(void){',
  ];
  for (const [i, { args }] of p.instances.entries()) {
    lines.push(' Snapshot s' + i + '={0};');
    for (const a of args) {
      const slot = 's' + i + '.v[' + a.slot + ']';
      lines.push(' ' + slot + '=' + lit(a.value) + ';');
      if (a.trace) lines.push(' atto_print_i64(' + slot + ');');
    }
    lines.push(' Child a' + i + '=spawn(s' + i + ');');
    if (!p.counter) lines.push(' s' + i + '=(Snapshot){0};');
  }
  if (p.counter)
    lines.push(
      ' unsigned restarts=0;int64_t n;while(scanf("%" SCNd64,&n)==1){',
      '  int64_t value=receive(&a0,n);if(!a0.ready){if(restarts++==16){fputs("E_RESTART_LIMIT",stderr);atto_unreachable();}a0=spawn(s0);continue;}',
      '  atto_print_i64(value);atto_print_newline();',
      ' }',
    );
  else {
    for (const i of p.instances.keys()) lines.push(' int64_t r' + i + '=receive(&a' + i + ',0);');
    for (const w of p.writes)
      lines.push(
        typeof w === 'string'
          ? ' atto_print_str((const unsigned char*)' + JSON.stringify(w) + ',' + w.length + ');'
          : ' atto_print_i64(r' + w + ');',
      );
  }
  return [...lines, ' return 0;', '}'].join('\n');
}
