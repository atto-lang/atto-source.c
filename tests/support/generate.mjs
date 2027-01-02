// Seeded generator of valid Atto scalar programs. The same seed and dialect
// always give the same program.
//
// Every program terminates: loops count a private counter to a literal bound,
// and functions call only functions defined before them. A cost budget bounds
// the work that nested loops and calls can multiply up to.
//
// Dialects:
//   full    everything attoc-c lowers, including doubles, strings, classes,
//           enums, `Option`, `Result`, `match`, recursion, `throw`, `trap` and actors
//   common  the subset oreslang-llvmc also accepts: no doubles, string values, classes,
//           enums, `match`, `while`, `else if`, `let mut`, void functions, shadowing or `,`/`|` conditions. A
//           `loop` comes first in its function, after its variables, and
//           holds only int writes without division and branches. A `for`
//           holds no `break` or `continue`. A conditional value calls no
//           function: LLVM refuses calls it can't prove free of writes.

const MAX = 9223372036854775807n;
const EDGES = [MAX, -MAX - 1n, MAX - 1n, -MAX, 4611686018427387904n, 3037000500n, -3037000499n, 4294967296n, 2147483648n, -2147483648n];
const DOUBLES = ['0.0', '0.5', '1.0', '2.5', '0.1', '3.0', '1000.0', '0.001', '1234567.875', '10000000.0', '123456789012345680.0'];
const STRINGS = ['', 'x', 'a b', '%d %s %n', '\\"q\\"', 'tab\\there', 'line\\nbreak', 'back\\\\slash', '??/', '*/ // /*', 'é→😀', ' pad ', '！', '😀', 'a'];
const BUDGET = 3000;
// The built-in types with a payload: {variant: payload type or null}.
const TAGGED = {
  'Option<int>': { None: null, Some: 'int' },
  'Result<int,string>': { Ok: 'int', Err: 'string' },
  'Option<Result<int,string>>': { None: null, Some: 'Result<int,string>' },
};

export function generate(seed, dialect) {
  const full = dialect === 'full';
  let state = (Math.imul(seed, 0x9e3779b1) ^ (full ? 0x5bd1e995 : 0x1b873593)) | 0;
  const rand = () => { // mulberry32
    state = (state + 0x6d2b79f5) | 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  const below = (n) => Math.floor(rand() * n);
  const chance = (p) => rand() < p;
  const pick = (a) => a[below(a.length)];

  const lines = [];
  const funcs = []; // {name, params: [type], ret, cost}
  const classes = []; // {name, fields: [{name, type}], params: [type], cost, methods: like funcs}
  const enums = {}; // type name: [variant]
  const actors = []; // {name, mail: type, cost}
  let fields = null; // of the actor whose code this is
  let refs = []; // started actors that this code can send to: {name, actor}
  let indent, vars, names, cost, mult, loopDepth, fn;
  let inMethod = false;
  let inClass = false; // also in a constructor
  let pure = false; // inside a `common` `loop`
  let arms = 0; // conditional values around this expression
  const emit = (s) => lines.push('    '.repeat(indent) + s);
  const fresh = (p) => `${p}${names++}`; // not i, u or f: `i8` is a type name
  const visible = (type, writable) => {
    const seen = new Set();
    return [...vars].reverse().filter((v) => !seen.has(v.name) && seen.add(v.name))
      // The frontend refuses a write to an object's field inside a loop.
      .filter((v) => v.type === type && (!writable || (v.writable && !(loopDepth > 0 && v.name.includes('.')))));
  };

  // Expressions are {s, p}: text and precedence. `at` adds parentheses only
  // where needed (or sometimes at random), so operator precedence and
  // associativity are tested too.
  const at = (e, min) => (e.p < min || chance(0.15) ? `(${e.s})` : e.s);
  const literal = () => {
    const n = chance(0.03) ? pick(EDGES) : BigInt(chance(0.8) ? below(12) - 3 : below(2001) - 1000);
    return { s: `${n}`, p: n < 0n ? 8 : 9 };
  };
  // Any int or double operand; only `float` decides what the operator gives.
  const number = (d) => expr(chance(0.4) ? 'int' : 'float', d);
  const callable = (ret) => funcs.filter((f) => f.ret === ret && f.cost * mult + cost < BUDGET);
  const call = (f, d) => {
    cost += f.cost * mult;
    const given = f.params.map((t) => expr(t, d - 1).s);
    // A cheap function sometimes recurses right up to the limit, or past it.
    if (f.recursive) given.unshift(`${f.cost < 60 && mult === 1 && chance(0.15) ? 1015 + below(15) : below(8)}`);
    return { s: `${f.name}(${given.join(', ')})`, p: 9 };
  };

  const args = (params, d) => params.map((t) => expr(t, d).s).join(', ');
  const create = (c, d) => {
    cost += c.cost * mult;
    return `new ${c.name}(${args(c.params, d)})`;
  };
  // A method call or field read, on a variable or on a new object.
  const member = (type, d) => {
    const from = [...visible('object').map((v) => [v.class, () => v.name]), ...classes.map((c) => [c, () => create(c, d - 1)])];
    const choices = from.flatMap(([c, object]) => [
      ...c.fields.filter((f) => f.type === type).map((f) => [0, () => `${object()}.${f.name}`]),
      ...c.methods.filter((m) => m.ret === type).map((m) => [m.cost, () => `${object()}.${m.name}(${args(m.params, d - 1)})`]),
    ]).filter(([c]) => c * mult + cost < BUDGET / 2);
    if (!choices.length) return null;
    const [c, text] = pick(choices);
    cost += c * mult;
    return { s: text(), p: 9 };
  };

  // `Some(...)` and friends are allowed only where the type is already known:
  // an initializer, an assigned value, an argument, a result or a payload.
  const tagged = (type, d) => {
    if (d > 0 && classes.length && chance(0.1)) {
      const e = member(type, d);
      if (e) return e;
    }
    // The frontend has no `trap` in a class.
    const inner = { 'Option<int>': 'int', 'Option<Result<int,string>>': 'Result<int,string>' }[type];
    if (d > 0 && inner && fn.ret !== undefined && !inClass && chance(0.45)) {
      const fs = callable(inner);
      if (fs.length) return { s: `trap ${call(pick(fs), d).s}`, p: 0 };
      if (inner === 'int') return { s: `trap (${expr('int', d - 1).s})`, p: 0 };
    }
    const names = visible(type);
    const fs = callable(type);
    if (d > 0 && fs.length && chance(0.4)) return call(pick(fs), d);
    if (names.length && chance(0.4)) {
      const [a, b] = [pick(names).name, pick(names).name];
      return { s: chance(0.3) ? `${at(expr('bool', d - 1), 1)} ? ${a} : ${b}` : a, p: 0 };
    }
    const [variant, payload] = pick(Object.entries(TAGGED[type]));
    return { s: payload ? `${variant}(${expr(payload, d - 1).s})` : variant, p: 9 };
  };
  // `value?`. The parser needs the parentheses in `(f()?) > 3`.
  const propagate = (d) => {
    const from = [...visible(fn.ret).map((v) => () => v.name), ...callable(fn.ret).map((f) => () => call(f, d).s)];
    return from.length ? { s: `(${pick(from)()}?)`, p: 9 } : null;
  };

  function expr(type, d) {
    if (TAGGED[type]) return tagged(type, d);
    const names = visible(type);
    if (d <= 0) {
      if (names.length && chance(0.75)) return { s: pick(names).name, p: 9 };
      if (type === 'int') return literal();
      if (type === 'float') return { s: pick(DOUBLES), p: 9 };
      if (type === 'string') return { s: `"${pick(STRINGS)}"`, p: 9 };
      if (enums[type]) return { s: `${type}.${pick(enums[type])}`, p: 9 };
      if (chance(0.3)) return { s: chance(0.5) ? 'true' : 'false', p: 9 };
      return { s: `${at(expr('int', 0), 6)} ${pick(['<', '>=', '!='])} ${at(expr('int', 0), 6)}`, p: 5 };
    }
    if (classes.length && chance(0.12)) {
      const e = member(type, d);
      if (e) return e;
    }
    const k = below(100);
    const fs = pure || (!full && arms > 0) ? [] : callable(type);
    if (k < 14 && fs.length) return call(pick(fs), d);
    if (k < 22) {
      arms++;
      const e = { s: `${at(expr('bool', d - 1), 1)} ? ${at(expr(type, d - 1), 1)} : ${at(expr(type, d - 1), 1)}`, p: 0 };
      arms--;
      return e;
    }
    if (enums[type]) return expr(type, 0);
    if (type === 'int' && (fn?.ret === 'Option<int>' || fn?.ret === 'Result<int,string>') && chance(0.15)) {
      const e = propagate(d);
      if (e) return e;
    }
    if (type === 'bool' && Object.keys(enums).length && chance(0.15)) {
      const t = pick(Object.keys(enums));
      return { s: `${at(expr(t, d - 1), 6)} ${pick(['==', '!='])} ${at(expr(t, d - 1), 6)}`, p: 5 };
    }
    if (type === 'int') {
      if (k < 34) return expr('int', 0);
      if (k < 40) {
        const e = expr('int', d - 1);
        return { s: `-${e.p < 9 || chance(0.2) ? `(${e.s})` : e.s}`, p: 8 };
      }
      if (k < 52 && !pure) {
        // Frontend rule: only literal divisors it can prove safe.
        const by = pick([1, 2, 3, 7, 10, 16, 1000, -2, -3, -10]);
        return { s: `Integer.div_trunc(${expr('int', d - 1).s}, ${by})`, p: 9 };
      }
      if (k < 64) return { s: `${at(expr('int', d - 1), 7)} * ${at(expr('int', d - 1), 8)}`, p: 7 };
      return { s: `${at(expr('int', d - 1), 6)} ${k < 83 ? '+' : '-'} ${at(expr('int', d - 1), 7)}`, p: 6 };
    }
    if (type === 'string') {
      if (k < 45) return expr('string', 0);
      if (k < 58) return { s: `${at(expr('string', d - 1), 9)}.trim()`, p: 9 };
      // In a loop, only add a literal: joining two variables there would
      // double the length each time round.
      const [l, r] = [expr('string', d - 1), mult > 1 ? { s: `"${pick(STRINGS)}"`, p: 9 } : expr('string', d - 1)];
      return { s: `${at(l, 6)} + ${at(r, 7)}`, p: 6 };
    }
    if (type === 'float') {
      if (k < 30) return expr('float', 0);
      if (k < 38) {
        const e = expr('float', d - 1);
        return { s: `-${e.p < 9 || chance(0.2) ? `(${e.s})` : e.s}`, p: 8 };
      }
      // `/` gives a double whatever its operands are. The other operators
      // need at least one double.
      if (k < 62) return { s: `${at(number(d - 1), 7)} / ${at(number(d - 1), 8)}`, p: 7 };
      const [op, p] = k < 78 ? ['*', 7] : k < 90 ? ['+', 6] : ['-', 6];
      const [l, r] = pick([['float', 'float'], ['float', 'int'], ['int', 'float']]);
      return { s: `${at(expr(l, d - 1), p)} ${op} ${at(expr(r, d - 1), p + 1)}`, p };
    }
    if (k < 28) return expr('bool', 0);
    if (full && k < 34) {
      const [l, r] = [expr('string', d - 1), expr('string', d - 1)];
      if (chance(0.5)) return { s: `${at(l, 9)}.${pick(['starts_with', 'ends_with', 'contains_literal'])}(${r.s})`, p: 9 };
      return { s: `${at(l, 6)} ${pick(['<', '<=', '>', '>=', '==', '!='])} ${at(r, 6)}`, p: 5 };
    }
    if (full && k < 46) {
      const [l, r] = [expr('float', d - 1), expr('float', d - 1)];
      return { s: `${at(l, 6)} ${pick(['<', '<=', '>', '>=', '==', '!='])} ${at(r, 6)}`, p: 5 };
    }
    if (k < 62) {
      return { s: `${at(expr('int', d - 1), 6)} ${pick(['<', '<=', '>', '>=', '==', '!='])} ${at(expr('int', d - 1), 6)}`, p: 5 };
    }
    if (k < 68) return { s: `${at(expr('bool', d - 1), 9)} ${pick(['==', '!='])} ${at(expr('bool', d - 1), 9)}`, p: 5 };
    if (k < 77) return { s: `!${at(expr('bool', d - 1), 9)}`, p: 8 };
    if (k < 80) return { s: `Xor(${expr('bool', d - 1).s}, ${expr('bool', d - 1).s})`, p: 9 };
    if (k < 85) return { s: `${pick(['And', 'Or'])}(${expr('bool', d - 1).s}, ${expr('bool', d - 1).s})`, p: 9 };
    return chance(0.5)
      ? { s: `${at(expr('bool', d - 1), 3)} && ${at(expr('bool', d - 1), 4)}`, p: 3 }
      : { s: `${at(expr('bool', d - 1), 2)} || ${at(expr('bool', d - 1), 3)}`, p: 2 };
  }

  const condition = () => {
    const operand = () => { const c = expr('bool', 1); return c.s.includes('?') ? `Or(false, ${c.s})` : at(c, 4); };
    if (full && chance(0.12)) return `${operand()}${pick([',', ' |'])} ${operand()}`;
    const c = expr('bool', 2).s;
    // The shared frontend rejects a condition that opens with a parenthesised
    // ternary, `if (a ? b : c) {`, so move such a condition into an argument.
    return c.includes('?') ? `And(true, ${c})` : c;
  };
  const type = () => (Object.keys(enums).length && chance(0.15) ? pick(Object.keys(enums)) : full && chance(0.32) ? pick(['float', 'string']) : chance(0.72) ? 'int' : 'bool');
  const anyType = () => (full && chance(0.15) ? pick(Object.keys(TAGGED)) : type());
  // An enum value can't be printed, but its comparison with a variant can.
  const printable = (t, d) => (enums[t] ? `${at(expr(t, d), 6)} == ${t}.${pick(enums[t])}` : expr(t, d).s);
  const print = () => {
    // The frontend prints no object with an enum field.
    const objects = visible('object').filter((v) => v.class.fields.every((f) => !enums[f.type]));
    if (objects.length && chance(0.25)) return emit(`stdio.println(${pick(objects).name});`);
    const what = chance(0.12) ? `"${pick(STRINGS)}"` : printable(type(), 3);
    emit(`stdio.${chance(0.85) ? 'println' : 'print'}(${what});`);
  };
  const block = (head, body) => {
    emit(`${head} {`);
    indent++;
    const scope = vars;
    vars = [...vars];
    body();
    vars = scope;
    indent--;
    emit('}');
  };
  // A variable takes a new value with `set a <- b`, a field with `a.b = c`.
  const assign = (name, value) => (name.includes('.') ? `${name} = ${value}` : `set ${name} <- ${value}`);
  const declare = (t, value, writable) => {
    const old = full && chance(0.08) ? visible(t).filter((v) => v.depth < indent && !v.name.includes('.')) : [];
    const name = old.length ? pick(old).name : fresh({ int: 'n', bool: 'b', float: 'x', string: 's' }[t] ?? (enums[t] ? 'e' : 'r'));
    const form = full && !TAGGED[t] && chance(0.5) ? (writable ? 'let mut' : 'let') : `let ${t}`;
    emit(`${form} ${name} = ${value};`);
    vars.push({ name, type: t, writable, depth: indent });
  };
  const declareObject = () => {
    const c = pick(classes);
    const same = visible('object').filter((v) => v.class === c);
    // Inside a method the frontend admits neither writes to a local object's
    // fields nor object copies.
    const writable = !inMethod && chance(0.6);
    const value = same.length && !inMethod && chance(0.4) ? `copy! ${pick(same).name}` : create(c, 2);
    const name = fresh('o');
    emit(`let ${writable ? 'mut ' : ''}${c.name} ${name} = ${value};`);
    vars.push({ name, type: 'object', class: c, writable, depth: indent });
    for (const f of c.fields) vars.push({ name: `${name}.${f.name}`, type: f.type, writable, depth: indent });
  };
  // Leave the function early, from the end of a branch.
  const leave = () => {
    if (full && !inClass && chance(fn.name === 'main' ? 0.1 : 0.5)) emit(`throw Error(${expr('string', 1).s});`);
    else giveBack();
  };
  const some = (n, d) => { for (let i = 0; i < n; i++) statement(d); };

  function branch(d) {
    const arm = () => {
      some(1 + below(2), d - 1);
      if (loopDepth > 0 && (full || pure) && chance(0.35)) emit(chance(0.5) ? 'continue;' : 'break;');
      else if (loopDepth === 0 && chance(0.12)) leave();
    };
    const c = condition();
    block(`if ${c}`, arm);
    // Extend the `if` just closed: `}` becomes `} else {`.
    const more = (head) => {
      lines.pop();
      const start = lines.length;
      block(head, arm);
      lines[start] = `${'    '.repeat(indent)}} ${head} {`;
    };
    if (full && chance(0.25)) more(`else if ${condition()}`);
    if (chance(0.5)) more('else');
  }

  // `match` on any type that has patterns. Every match covers all values.
  function match(d) {
    const t = pick(['int', 'bool', ...Object.keys(enums), ...Object.keys(enums), ...Object.keys(TAGGED)]);
    const subject = expr(t, TAGGED[t] ? 0 : 2);
    // A constructor needs a known type, so match on a variable or a call.
    let text = subject.s;
    if (TAGGED[t] && !visible(t).some((v) => v.name === text)) {
      const fs = callable(t);
      if (fs.length) text = call(pick(fs), 2).s;
      else {
        text = fresh('r');
        emit(`let ${t} ${text} = ${expr(t, 2).s};`);
        vars.push({ name: text, type: t, writable: true, depth: indent });
      }
    }
    emit(`match ${text} over`);
    indent++;
    const arm = (pattern, bound, guarded) => {
      const scope = vars;
      vars = [...vars];
      if (bound) vars.push({ ...bound, writable: false, depth: indent + 1 });
      const c = guarded ? expr('bool', 1).s : '';
      const guard = guarded ? ` when ${c.includes('?') ? `And(true, ${c})` : c}` : '';
      block(`on ${pattern}${guard} ->`, () => {
        some(1 + below(2), d - 1);
        if (loopDepth > 0 && chance(0.25)) emit(chance(0.5) ? 'continue;' : 'break;');
        else if (loopDepth === 0 && chance(0.12)) leave();
      });
      vars = scope;
    };
    const wild = () => {
      const name = chance(0.5) ? fresh('m') : null;
      arm(name ?? '_', name && { name, type: t }, false);
    };
    if (t === 'int') {
      const values = [...new Set(Array.from({ length: 1 + below(3) }, () => below(8)))];
      for (const v of values) arm(`${v}`, null, chance(0.2));
      if (chance(0.3)) { const name = fresh('m'); arm(name, { name, type: t }, true); }
      wild();
    } else {
      const patterns = enums[t]?.map((v) => [`${t}.${v}`, null])
        ?? (t === 'bool' ? [['true', null], ['false', null]] : Object.entries(TAGGED[t]));
      const all = chance(0.5) ? patterns : [...patterns].reverse();
      const last = chance(0.3) ? 1 : 0;
      for (const [variant, payload] of all.slice(0, all.length - last)) {
        for (const guarded of chance(0.3) ? [true, false] : [false]) {
          const name = payload && chance(0.8) ? fresh('m') : null;
          arm(payload ? `${variant}(${name ?? '_'})` : variant, name && { name, type: payload }, guarded);
        }
      }
      if (last) wild();
    }
    indent--;
    emit('end');
  }

  function loop(d, first = false) {
    const bound = 1 + below(6);
    const i = fresh('k');
    // A running total, printed after the loop, shows how often the body ran
    // to its end, so a wrong `break` or `continue` can't go unseen.
    const total = fresh('t');
    emit(`let ${full && chance(0.5) ? 'mut' : 'int'} ${total} = 0;`);
    const add = () => emit(`${assign(total, `${total} * 3 + ${i}`)};`);
    const outer = [mult, loopDepth];
    const enter = () => { mult *= bound + 1; loopDepth++; };
    const counter = () => vars.push({ name: i, type: 'int', writable: false, depth: indent });
    const kind = pick(full ? ['for', 'while', 'loop'] : first ? ['loop'] : ['for']);
    if (kind === 'for') {
      block(`for (let ${full && chance(0.5) ? 'mut' : 'int'} ${i} = 0; ${i} < ${bound}; ${assign(i, `${i} + 1`)})`, () => {
        enter(); counter(); some(1 + below(3), d - 1); add();
      });
    } else {
      emit(`let ${full && chance(0.5) ? 'mut' : 'int'} ${i} = 0;`);
      counter();
      block(kind === 'while' ? `while ${i} < ${bound}` : 'loop', () => {
        enter();
        // The counter moves before anything can `continue`.
        emit(`${assign(i, `${i} + 1`)};`);
        if (kind === 'loop') emit(`if ${i} > ${bound} { break; }`);
        pure = !full;
        some(1 + below(3), d - 1);
        pure = false;
        add();
      });
    }
    [mult, loopDepth] = outer;
    emit(`stdio.println(${total});`);
  }

  const giveBack = () => {
    if (fn.ret === 'void') return emit('return;');
    // main's result doubles as the LLVM exit status, so keep it 0 there.
    emit(fn.name === 'main' && !full ? 'return 0;' : `return ${expr(fn.ret, 2).s};`);
  };

  function statement(d) {
    cost += mult;
    if (pure) {
      if (d > 0 && chance(0.4)) return branch(d);
      const targets = visible('int', true).filter((v) => v.depth === 1);
      return emit(targets.length ? `${assign(pick(targets).name, expr('int', 3).s)};` : 'if false { break; }');
    }
    if (fields && chance(0.25)) return writeState();
    if (refs.length && chance(0.3)) {
      const to = pick(refs.filter((r) => r.actor.cost * mult + cost < BUDGET * 4));
      if (to) {
        cost += (to.actor.cost + 1) * mult;
        const send = `${to.name}.send(${expr(to.actor.mail, 2).s})`;
        if (chance(0.5)) return emit(`${send};`);
        if (chance(0.3)) return emit(`stdio.println(${send}.${pick(['is_ok', 'is_err'])}());`);
        const answer = fresh('r'), ack = fresh('p'), err = fresh('p');
        emit(`val ${answer} = ${send};`);
        emit(`match ${answer} over`);
        emit(`    on Ok(${ack}) -> { stdio.println(${ack}.sequence); }`);
        emit(`    on Err(${err}) -> { stdio.println(${err}.code); stdio.println(${err}.message); }`);
        return emit('end');
      }
    }
    if (classes.length && chance(0.15)) return declareObject();
    if (full && d > 0 && chance(0.12)) return match(d);
    const k = below(100);
    if (k < 24) return print();
    if (k < 46) {
      const t = anyType();
      const targets = visible(t, true);
      if (targets.length) {
        const { name } = pick(targets), value = expr(t, 3).s;
        // Not in the shared frontend yet: `set a <- b` with a named Option or Result.
        if (!/^(Option|Result)</.test(t) || !visible(t).some((v) => value.includes(v.name))) return emit(`${assign(name, value)};`);
      }
    }
    if (k < 62) { const t = anyType(); return declare(t, expr(t, 3).s, chance(0.7)); }
    if (k < 68) {
      const fs = funcs.filter((f) => f.cost * mult + cost < BUDGET);
      if (fs.length) return emit(`${call(pick(fs), 2).s};`);
    }
    if (d > 0 && k < 85) return branch(d);
    if (d > 0 && mult < 40) return loop(d);
    const t = type();
    declare(t, expr(t, 2).s, true);
  }

  // A method must copy a string field to return it, pass it on or store it.
  const ownField = (f) => ({
    name: f.type === 'string' ? `(copy! self.${f.name})` : `self.${f.name}`, type: f.type, writable: false, depth: 0,
  });
  const define = (f, params, size, self = null) => {
    fn = f; inMethod = inClass = self !== null; indent = self ? 1 : 0; names = 0; cost = 1; mult = 1; loopDepth = 0;
    vars = self ? self.fields.map(ownField) : fields ? stateReads() : [];
    if (f.name === 'receive') {
      vars.push({ name: 'mail.value', type: f.mail, writable: false, depth: 0 }, { name: 'mail.sequence', type: 'int', writable: false, depth: 0 });
    }
    const sig = params.map((t) => {
      const name = fresh('p');
      vars.push({ name, type: t, writable: false, depth: 0 });
      return `${t} ${name}`;
    });
    if (f.recursive) sig.unshift('int depth');
    if (fields) { inClass = true; indent = 1; } // an actor admits no `throw` or `trap` either
    const head = f.name === 'receive' ? `receive(ActorMail<${f.mail}> mail)`
      : `${self ? 'pub mtd' : f.name === 'main' ? 'pub fnc' : 'fnc'} ${f.name.replace('self.', '')}(${sig.join(', ')})`;
    block(`${head}: ${f.ret}`, () => {
      // An actor starts only the kinds before it, so every message leads to an end.
      refs = actors.map((actor, i) => ({ name: `a${i}`, actor })).filter(() => f.name === 'main' || (fields && chance(0.4)));
      for (const r of refs) emit(`val ${r.name} = spawn ${r.actor.name}()${startValues(r.actor)};`);
      if (!full && chance(0.4)) {
        for (let i = below(3); i >= 0; i--) declare('int', literal().s, true);
        loop(2, true);
      }
      const again = () => {
        // One call to itself, so the work grows only with the depth.
        const given = ['depth - 1', ...params.map((t) => expr(t, 1).s)].join(', ');
        if (f.ret === 'void') return emit(`${f.name}(${given});`);
        declare(f.ret, `${f.name}(${given})`, true);
      };
      if (f.recursive) block('if depth > 0', () => {
        again();
        if (f.ret !== 'void' && chance(0.5)) giveBack();
      });
      some(size, 2);
      // Print what the function computed, so a wrong value can't go unseen.
      if (f.name === 'main' || chance(0.5)) {
        for (const v of [...visible('int'), ...visible('bool'), ...visible('float'), ...visible('string')]) { cost += mult; emit(`stdio.println(${v.name});`); }
        for (const t of Object.keys(enums)) for (const v of visible(t)) { cost += mult; emit(`stdio.println(${v.name} == ${t}.${pick(enums[t])});`); }
      }
      if (f.ret !== 'void') giveBack();
    });
    f.cost = f.recursive ? cost * 8 : cost;
  };
  // Actor state is reached only through `handle_state`. These are used like
  // variables. The second form also changes the state, so it shows the order in
  // which operands are evaluated.
  const stateReads = () => fields.flatMap(({ name, type }) => [
    `self.handle_state(critical-read |s| -> s.${name})`,
    `self.handle_state(critical-write |s| -> { s.${name} = ${type === 'int' ? `s.${name} + 1` : `!s.${name}`}; return s.${name}; })`,
  ].map((text) => ({ name: text, type, writable: false, depth: 0 })));
  const writeState = () => {
    const f = pick(fields);
    const value = fresh('w'); // a guard may not call anything, so work it out first
    emit(`val ${value} = ${expr(f.type, 2).s};`);
    vars.push({ name: value, type: f.type, writable: false, depth: indent });
    const next = chance(0.5) ? value : f.type === 'int' ? `s.${f.name} - ${value}` : `s.${f.name} == ${value}`;
    emit(`self.handle_state(critical-write |s| -> { s.${f.name} = ${next}; });`);
  };
  // The starting values of a spawn, in any order.
  const startValues = ({ values }) => {
    if (!values) return chance(0.1) ? ' with { init { } }' : '';
    const order = Array.from({ length: values }, (_, i) => i).sort(() => rand() - 0.5);
    return ` with { init { ${order.map((i) => `v${i} = ${expr('int', 2).s};`).join(' ')} } }`;
  };
  // `on_start` may only compute values and set the fields that have none yet.
  const defineStart = (values, late) => {
    const known = [];
    const number = (d) => {
      if (d > 0 && chance(0.6)) return `(${number(d - 1)} ${pick(['+', '-', '*'])} ${number(d - 1)})`;
      if (values && chance(0.7)) return `data.v${below(values)}`;
      const set = known.filter((f) => f.type === 'int');
      return set.length && chance(0.5) ? `s.${pick(set).name}` : literal().s;
    };
    const value = (t) => (t === 'int' ? number(2) : `${number(1)} ${pick(['<', '<=', '==', '!='])} ${number(1)}`);
    if (values) lines.push(`    init { ${Array.from({ length: values }, (_, i) => `int v${i};`).join(' ')} }`);
    lines.push('    on_start(): void {');
    if (values) lines.push(`        ${pick(['const', 'val'])} data = self.take_init();`);
    lines.push('        self.handle_state(critical-write |s| -> {');
    for (const f of late) {
      if (chance(0.25)) lines.push(`            if ${value('bool')} then s.${f.name} = ${value(f.type)}; else s.${f.name} = ${value(f.type)}; fi`);
      else lines.push(`            s.${f.name} = ${value(f.type)};`);
      known.push(f);
    }
    lines.push('        });', '        return;', '    }');
  };
  // An actor can use nothing else in the file, so hide it meanwhile.
  const defineActor = () => {
    const hidden = [funcs.splice(0), classes.splice(0), { ...enums }];
    for (const t of Object.keys(enums)) delete enums[t];
    const scalar = () => pick(['int', 'int', 'bool']);
    const actor = { name: `A${actors.length}`, mail: scalar() };
    fields = Array.from({ length: 1 + below(4) }, (_, i) => ({ name: `f${i}`, type: scalar() }));
    lines.push(`define actor ${actor.name} as`);
    const late = chance(0.5) ? fields.filter(() => chance(0.6)) : [];
    lines.push('    state {');
    for (const f of fields) lines.push(`        let ${f.type} ${f.name}${late.includes(f) ? '' : ` = ${DEFAULTS[f.type]()}`};`);
    lines.push('    }');
    if (late.length) {
      actor.values = below(4);
      defineStart(actor.values, late);
    }
    for (let i = below(3); i > 0; i--) {
      const params = Array.from({ length: below(3) }, anyType);
      const m = { name: `self.m${i}`, params, ret: anyType(), recursive: chance(0.25) };
      define(m, params, 1 + below(2));
      funcs.push(m);
    }
    const receive = { name: 'receive', mail: actor.mail, ret: 'void' };
    define(receive, [], 2 + below(4));
    actor.cost = receive.cost;
    lines.push('end', '');
    fields = null;
    funcs.splice(0, Infinity, ...hidden[0]);
    classes.push(...hidden[1]);
    Object.assign(enums, hidden[2]);
    actors.push(actor);
  };
  const DEFAULTS = { int: () => literal().s, bool: () => pick(['true', 'false']), float: () => pick(DOUBLES), string: () => `"${pick(STRINGS)}"` };
  const initial = (t) => (enums[t] ? `${t}.${pick(enums[t])}` : DEFAULTS[t]());
  const defineClass = () => {
    const c = { name: `C${classes.length}`, params: [], methods: [], cost: 1 };
    c.fields = Array.from({ length: 1 + below(5) }, (_, i) => ({ name: `f${i}`, type: type() }));
    c.params = Array.from({ length: below(4) }, type);
    lines.push(`define class ${c.name} as`);
    for (const f of c.fields) lines.push(`    pub let ${f.type} ${f.name} = ${initial(f.type)};`);
    fn = { name: 'constructor', ret: 'void' };
    inClass = true;
    indent = 1; names = 0; cost = 1; mult = 1; loopDepth = 0; vars = [];
    const sig = c.params.map((t) => {
      const name = fresh('p');
      vars.push({ name, type: t, writable: false, depth: 0 });
      return `${t} ${name}`;
    });
    block(`constructor(${sig.join(', ')})`, () => {
      for (const f of c.fields) {
        if (chance(0.7)) emit(`self.${f.name} = ${expr(f.type, 2).s};`);
        vars.push(ownField(f));
      }
    });
    c.cost = cost;
    const methods = [];
    for (let i = below(3); i >= 0; i--) {
      const params = Array.from({ length: below(3) }, anyType);
      const m = { name: `m${i}`, params, ret: anyType() };
      define(m, params, 1 + below(2), c);
      methods.push(m);
    }
    c.methods = methods;
    lines.push('end', '');
    classes.push(c);
  };

  if (full) {
    for (let i = below(3); i > 0; i--) {
      const name = `E${i}`;
      const variants = Array.from({ length: 1 + below(4) }, (_, v) => `V${v}`);
      lines.push(`define enum ${name} as`, ...variants.map((v) => `    ${v}`), 'end', '');
      enums[name] = variants;
    }
  }
  const count = 1 + below(4);
  for (let i = 0; i < count; i++) {
    if (full && classes.length < 2 && chance(0.35)) defineClass();
    const params = Array.from({ length: below(4) }, anyType);
    const f = { name: `f${i}`, params, ret: full && chance(0.15) ? 'void' : anyType(), recursive: full && chance(0.25) };
    define(f, params, f.recursive ? below(2) : 1 + below(5));
    lines.push('');
    funcs.push(f);
  }
  if (full && chance(0.4)) for (let i = below(2); i >= 0; i--) defineActor();
  define({ name: 'main', ret: 'int' }, [], 4 + below(8));
  return lines.join('\n') + '\n';
}
