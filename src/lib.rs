//! atto-source.c: checked typed IR -> portable C11.
//!
//! Scope: closed programs (`int`, `bool`, `double`, `string`, classes, enums,
//! `Option` and `Result`, functions, `if`, `match`, loops, `throw`, `trap`, `stdio.print`/`println` of those types and string literals, and actors with
//! `int` and `bool` state and messages). Every other construct is rejected with `E_C_UNSUPPORTED`; nothing is approximated.
//!
//! Emitted-C contract (see `docs/C_CONTRACT.md`):
//! * strict C11, no GNU extensions, so tcc and CompCert accept it;
//! * every subexpression with an effect gets its own named temporary, so C's
//!   unsequenced evaluation order never matters;
//! * signed arithmetic only through the checked helpers in `atto_rt.h`;
//! * `double` is IEEE binary64: one C operation per temporary, never fused;
//! * output is a pure function of the source (no hash maps, clocks, randomness).

mod select_arms_v1;

use atto_compiler::ast::{BinOp, Type};
use atto_compiler::check::{Import, PrintPiece, StrOp, TExpr, TFunc, TProgram, TStmt, TE};
use atto_compiler::lexer::Tok;
use atto_compiler::{lexer, module_lower, Diagnostic, Pos};

/// Parse and check one `.atto` source: the program the guest Wasm is made from.
pub use atto_compiler::check_source;
use std::fmt::Write;

type R<T> = Result<T, Diagnostic>;

/// How `module_lower` starts the name of a flattened module member.
const MODULE_MEMBER: &str = "__atto_internal_module_";

/// Version of the shared frontend this emitter was built against.
pub const FRONTEND_VERSION: &str = atto_compiler::COMPILER_VERSION;
pub const EMITTER_VERSION: &str = env!("CARGO_PKG_VERSION");

fn unsupported(what: impl std::fmt::Display) -> Diagnostic {
    Diagnostic::new(
        // The typed IR carries no source spans yet.
        Pos { line: 1, col: 1 },
        "E_C_UNSUPPORTED",
        format!("atto-source.c does not lower {what}"),
    )
}

/// Compile one `.atto` source to a C11 translation unit.
pub fn compile_to_c(source: &str) -> R<String> {
    emit(&check_source(source)?)
}

/// Check the portable static select arms of a closed `main` and lower it to
/// scalar Atto for [`compile_to_c`] or [`compile_reference_wasm`].
///
/// # Errors
/// The shared `E_SELECT_ARMS_*` line.
pub fn lower_select_arms_v1(source: &str) -> Result<String, String> {
    select_arms_v1::lower(source)
}

/// The exports of a library unit and the generated header that declares them.
struct Library<'a> {
    unit: &'a str,
    header: &'a str,
    exports: Vec<String>,
}

/// Names of the unit's `pub fnc` declarations. The checked program does not
/// keep visibility, so it is read from the tokens. Other public declarations
/// are refused instead of being left out. A plain module is local to its file,
/// so its members are not exports.
fn public_functions(source: &str) -> R<Vec<String>> {
    let lowered = module_lower::lower_with_manifest(lexer::lex(source)?)?;
    if lowered.modules.iter().any(|m| m.inline_public) {
        return Err(unsupported("a public module in a library unit"));
    }
    let toks = lowered.tokens;
    let mut depth = 0usize;
    let mut names: Vec<String> = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        match &t.tok {
            Tok::LBrace => depth += 1,
            Tok::RBrace => depth = depth.saturating_sub(1),
            Tok::Ident(w) if depth == 0 && matches!(w.as_str(), "pub" | "export") => {
                let next = |n: usize| toks.get(i + n).map(|t| &t.tok);
                match (w.as_str(), next(1), next(2)) {
                    ("pub", Some(Tok::Ident(f)), Some(Tok::Ident(name))) if f == "fnc" => {
                        if name.starts_with(MODULE_MEMBER) {
                            continue;
                        }
                        if names.contains(name) {
                            return Err(unsupported(format!("overloads of the library export {name}")));
                        }
                        names.push(name.clone());
                    }
                    _ => return Err(unsupported("a library export other than 'pub fnc'")),
                }
            }
            _ => {}
        }
    }
    if names.is_empty() {
        return Err(unsupported("a library unit without public functions"));
    }
    Ok(names)
}

/// Compile one unit without `main` to a C11 library. Every public function gets
/// the external symbol `atto_<unit>_<name>`, with `/` in the unit written as `_`.
///
/// `header` is the `.atto.h` that `attoc --emit-header=c` wrote for the same
/// unit. The output includes it, so a C compiler rejects any signature on which
/// the two compilers disagree.
pub fn compile_library(source: &str, unit: &str, header: &str) -> R<String> {
    let segment = |s: &str| {
        s.starts_with(|c: char| c.is_ascii_lowercase())
            && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    };
    if !unit.split('/').all(segment) {
        return Err(unsupported("a unit name that is not like core/cmp"));
    }
    if !header.ends_with(".atto.h") || !header.chars().all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c)) {
        return Err(unsupported("a library header name that is not a plain .atto.h path"));
    }
    let exports = public_functions(source)?;
    if exports.iter().any(|n| n == "main") {
        return Err(unsupported("main in a library unit"));
    }
    // The shared checker wants an entry point. This one is never emitted.
    let entry = check_source(&format!("{source}\npub fnc main(): int {{ return 0; }}\n"))?;
    emit_unit(&entry, Some(&Library { unit, header, exports }))
}

/// Reference guest Wasm from the same frontend, used by the parity harness.
pub fn compile_reference_wasm(source: &str) -> R<Vec<u8>> {
    atto_compiler::compile(source)
}

fn cty(t: Type) -> R<&'static str> {
    match t {
        Type::Int | Type::SendResult | Type::SendAck | Type::SendError => Ok("int64_t"),
        // An enum value is the position of its variant.
        Type::Bool | Type::Enum(_) => Ok("int32_t"),
        Type::Float => Ok("double"),
        Type::Str => Ok("atto_str"),
        Type::Class(_) => Ok("atto_slot *"),
        t if tagged(t) => Ok("atto_slot *"),
        // The position of the actor in the program's table.
        Type::ActorRef(_) => Ok("uint32_t"),
        Type::Void => Ok("void"),
        other => Err(unsupported(format!("values of type {other:?}"))),
    }
}

/// `Option` and `Result` values: an object with the variant's tag in its first
/// slot and the payload, if any, in its second. They never change once built.
fn tagged(t: Type) -> bool {
    matches!(t, Type::OptionInt | Type::ResultIntStr | Type::OptionResultIntStr)
}
const TAG: u32 = 0;
const PAYLOAD: u32 = FIELD_BYTES;

/// Initializer for a local or temporary; `atto_str` is a struct.
fn zero(c: &str) -> &'static str {
    if c == "atto_str" { "{NULL, 0}" } else { "0" }
}

/// Exact C11 hexadecimal constant, so no C compiler's decimal rounding matters.
fn c_double(v: f64) -> R<String> {
    if !v.is_finite() {
        return Err(unsupported("a double literal that is not finite"));
    }
    let bits = v.to_bits();
    let sign = if bits >> 63 == 1 { "-" } else { "" };
    let fraction = bits & ((1 << 52) - 1);
    let hex = match (bits >> 52) & 0x7ff {
        0 if fraction == 0 => "0.0".to_string(),
        0 => format!("0x0.{fraction:013x}p-1022"),
        exponent => format!("0x1.{fraction:013x}p{}", exponent as i64 - 1023),
    };
    Ok(if sign.is_empty() { hex } else { format!("({sign}{hex})") })
}

/// Size of a field in the typed IR, whose field offsets are in bytes.
const FIELD_BYTES: u32 = 8;

/// The C lvalue for the field at `offset`, as a member of the slot union.
fn field(obj: &str, offset: u32, t: Type) -> R<String> {
    let member = match t {
        Type::Int => "i",
        Type::Bool | Type::Enum(_) => "b",
        Type::Float => "d",
        Type::Str => "s",
        Type::Class(_) => "o",
        t if tagged(t) => "o",
        other => return Err(unsupported(format!("a field of type {other:?}"))),
    };
    if offset % FIELD_BYTES != 0 {
        return Err(unsupported(format!("a field at byte {offset}")));
    }
    Ok(format!("{obj}[{}].{member}", offset / FIELD_BYTES))
}

fn print_function(t: Type) -> R<&'static str> {
    match t {
        Type::Int => Ok("atto_print_i64"),
        Type::Bool => Ok("atto_print_bool"),
        Type::Float => Ok("atto_print_f64"),
        other => Err(unsupported(format!("printing {other:?}"))),
    }
}

fn variant_name<T: std::fmt::Debug>(v: &T) -> String {
    let s = format!("{v:?}");
    let end = s.find(|c: char| c == '(' || c == '{' || c == ' ').unwrap_or(s.len());
    s[..end].to_string()
}

fn c_ident(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .collect();
    if s.is_empty() { "anon".into() } else { s }
}

/// Facts about the whole program that change how calls are emitted.
#[derive(Default)]
struct Graph {
    /// reach[u][v]: a call in u can lead to v.
    reach: Vec<Vec<bool>>,
    /// Functions that count live recursive calls, or call one that does.
    counts: Vec<bool>,
    /// Functions a thrown Error can leave.
    throws: Vec<bool>,
    /// Functions that use actor state, or call one that does.
    state: Vec<bool>,
    /// Functions with a block inside an expression.
    blocks: Vec<bool>,
}

impl Graph {
    fn new(bodies: &[Emitted]) -> Graph {
        let n = bodies.len();
        let called = |f: &Emitted| -> Vec<usize> { f.calls.iter().map(|c| c.to as usize).collect() };
        let reach: Vec<Vec<bool>> = bodies
            .iter()
            .map(|f| {
                let mut seen = vec![false; n];
                let mut work = called(f);
                while let Some(v) = work.pop() {
                    if !std::mem::replace(&mut seen[v], true) {
                        work.extend(called(&bodies[v]));
                    }
                }
                seen
            })
            .collect();
        let cyclic: Vec<bool> = (0..n).map(|u| reach[u][u]).collect();
        let counts = (0..n).map(|u| (0..n).any(|v| reach[u][v] && cyclic[v])).collect();
        let state = (0..n).map(|u| bodies[u].state || reach[u].iter().zip(bodies).any(|(r, b)| *r && b.state)).collect();
        let mut throws: Vec<bool> = bodies.iter().map(|f| f.throws).collect();
        loop {
            let more: Vec<usize> = (0..n)
                .filter(|&u| !throws[u] && bodies[u].calls.iter().any(|c| !c.trapped && throws[c.to as usize]))
                .collect();
            if more.is_empty() {
                let blocks = bodies.iter().map(|f| f.blocks).collect();
                return Graph { reach, counts, throws, state, blocks };
            }
            more.into_iter().for_each(|u| throws[u] = true);
        }
    }

    /// Like the guest Wasm, count only calls that can lead back to the caller.
    fn recursive(&self, from: usize, to: u32) -> bool {
        self.reach.get(to as usize).is_some_and(|r| r[from])
    }

    fn counts(&self, i: u32) -> bool {
        self.counts.get(i as usize) == Some(&true)
    }

    fn throws(&self, i: u32) -> bool {
        self.throws.get(i as usize) == Some(&true)
    }

    fn state(&self, i: u32) -> bool {
        self.state.get(i as usize) == Some(&true)
    }
}

#[derive(Clone, Copy)]
struct CallTo {
    to: u32,
    /// Inside a `trap`, which stops a thrown Error.
    trapped: bool,
}

/// One emitted function.
struct Emitted {
    text: String,
    uses: Uses,
    calls: Vec<CallTo>,
    /// Holds a `throw` of its own.
    throws: bool,
    /// Reads or writes actor state itself.
    state: bool,
    /// Actor types it starts.
    spawns: Vec<u32>,
    /// Sends a message.
    sends: bool,
    /// Sends one and uses the answer.
    asks: bool,
    /// Has a block inside an expression.
    blocks: bool,
}

/// The state of an actor is an array with one `int64_t` per field. The typed IR
/// numbers the fields of all actor types together.
fn state_field(p: &TProgram, global: u32) -> R<String> {
    let place = p.actors.iter().find_map(|a| a.inits.iter().position(|(g, _)| *g == global));
    match (place, p.globals.get(global as usize)) {
        // Nothing here can point into the memory that a turn frees.
        (Some(k), Some(Type::Int | Type::Bool)) => Ok(format!("self[{k}]")),
        _ => Err(unsupported("actor state other than int and bool")),
    }
}

fn fn_name(p: &TProgram, i: u32) -> R<String> {
    let f = p.funcs.get(i as usize).ok_or_else(|| unsupported("a call to an unknown function"))?;
    Ok(format!("atto_fn{i}_{}", c_ident(&f.name)))
}

struct FnCx<'p> {
    p: &'p TProgram,
    graph: &'p Graph,
    /// Index of this function.
    i: usize,
    body: String,
    temps: Vec<&'static str>,
    labels: usize,
    /// Open loops: (label id, whether a `continue` targets it).
    loops: Vec<(usize, bool)>,
    depth: usize,
    uses: Uses,
    calls: Vec<CallTo>,
    throws: bool,
    state: bool,
    spawns: Vec<u32>,
    sends: bool,
    /// Sends one and uses the answer.
    asks: bool,
    blocks: bool,
    /// Open `trap`s: (label id, whether a throw jumps to it).
    traps: Vec<(usize, bool)>,
    /// Needs an error record of its own, for a `trap`.
    catches: bool,
}

/// Value types that need their own runtime header.
#[derive(Clone, Copy, Default)]
struct Uses {
    doubles: bool,
    strings: bool,
    objects: bool,
    /// Makes joined strings or objects, rather than only using them.
    allocates: bool,
}

impl Uses {
    fn add(&mut self, other: Uses) {
        self.doubles |= other.doubles;
        self.strings |= other.strings;
        self.objects |= other.objects;
        self.allocates |= other.allocates;
    }

    fn note(&mut self, t: Type) {
        self.doubles |= t == Type::Float;
        self.strings |= t == Type::Str;
        self.objects |= matches!(t, Type::Class(_)) || tagged(t);
    }
}

impl<'p> FnCx<'p> {
    fn new(p: &'p TProgram, graph: &'p Graph, i: usize) -> Self {
        FnCx { p, graph, i, throws: false, traps: Vec::new(), catches: false, body: String::new(), temps: Vec::new(), labels: 0, loops: Vec::new(), depth: 1, uses: Uses::default(), calls: Vec::new(), state: false, spawns: Vec::new(), sends: false, asks: false, blocks: false }
    }

    fn declare_temps(&self, out: &mut String) {
        for (j, c) in self.temps.iter().enumerate() {
            writeln!(out, "    {c} t{j} = {};", zero(c)).unwrap();
        }
    }

    fn line(&mut self, s: &str) {
        for _ in 0..self.depth {
            self.body.push_str("    ");
        }
        self.body.push_str(s);
        self.body.push('\n');
    }

    fn temp(&mut self, t: Type) -> R<String> {
        let c = cty(t)?;
        if c == "void" {
            return Err(unsupported("a void value used as an operand"));
        }
        self.temps.push(c);
        Ok(format!("t{}", self.temps.len() - 1))
    }

    fn open(&mut self, head: &str) {
        self.line(&if head.is_empty() { "{".to_string() } else { format!("{head} {{") });
        self.depth += 1;
    }

    fn close(&mut self, tail: &str) {
        self.depth -= 1;
        self.line(&format!("}}{tail}"));
    }

    /// Leave for the enclosing `trap`, or this function, if `err` is set.
    fn thrown(&mut self) -> R<()> {
        let leave = match self.traps.last_mut() {
            Some(trap) => {
                trap.1 = true;
                format!("goto atto_trap_{};", trap.0)
            }
            None => self.return_nothing()?,
        };
        self.line(&format!("if (err->thrown) {leave}"));
        Ok(())
    }

    /// The caller does not look at the result of a function that threw.
    fn return_nothing(&self) -> R<String> {
        Ok(match cty(self.p.funcs[self.i].ret)? {
            "void" => "return;".into(),
            "atto_str" => "return (atto_str){NULL, 0};".into(),
            _ => "return 0;".into(),
        })
    }

    fn in_data(&self, offset: u32, len: u32) -> R<()> {
        match offset.checked_add(len) {
            Some(end) if end as usize <= self.p.data.len() => Ok(()),
            _ => Err(unsupported("a string literal outside the module data")),
        }
    }

    /// Lower `e` and return a side-effect-free C operand (literal, local or
    /// temporary). Effects are emitted as statements, left to right.
    /// Void expressions return an empty string.
    fn atom(&mut self, e: &TE) -> R<String> {
        self.uses.note(e.ty);
        Ok(match &e.e {
            TExpr::I64(n) if *n == i64::MIN => "INT64_MIN".into(),
            TExpr::I64(n) => format!("INT64_C({n})"),
            TExpr::F64(v) => c_double(*v)?,
            TExpr::Bool(b) => (if *b { "1" } else { "0" }).into(),
            TExpr::StrConst(offset, len) => {
                self.in_data(*offset, *len)?;
                format!("((atto_str){{atto_data + {offset}, {len}}})")
            }
            // A block in a later operand may assign the variable, so read it now.
            TExpr::Local(i) if self.graph.blocks.get(self.i) == Some(&true) => {
                let t = self.temp(e.ty)?;
                self.line(&format!("{t} = v{i};"));
                t
            }
            TExpr::Local(i) => format!("v{i}"),
            TExpr::InlineTask { body, value } => {
                self.blocks = true;
                self.stmts(body)?;
                match value {
                    Some(value) => self.atom(value)?,
                    None => String::new(),
                }
            }
            TExpr::Str(op, a, b) => {
                let f = match op {
                    StrOp::Eq => "atto_str_eq",
                    StrOp::StartsWith => "atto_str_starts_with",
                    StrOp::EndsWith => "atto_str_ends_with",
                    StrOp::Contains => "atto_str_contains",
                    StrOp::Trim => "atto_str_trim",
                    StrOp::Concat => "atto_str_concat",
                    StrOp::Cmp => "atto_str_cmp",
                };
                self.uses.allocates |= *op == StrOp::Concat;
                let mut args = self.atom(a)?;
                if let Some(b) = b {
                    args = format!("{args}, {}", self.atom(b)?);
                }
                let t = self.temp(e.ty)?;
                self.line(&format!("{t} = {f}({args});"));
                t
            }
            TExpr::Neg(a) => {
                let x = self.atom(a)?;
                let t = self.temp(e.ty)?;
                self.line(&format!("{t} = atto_neg64({x});"));
                t
            }
            TExpr::FNeg(a) => {
                let x = self.atom(a)?;
                let t = self.temp(e.ty)?;
                self.line(&format!("{t} = -{x};"));
                t
            }
            // Rounds to nearest, like every double operation.
            TExpr::IntToFloat(a) => {
                let x = self.atom(a)?;
                let t = self.temp(e.ty)?;
                self.line(&format!("{t} = (double){x};"));
                t
            }
            TExpr::Not(a) => {
                let x = self.atom(a)?;
                let t = self.temp(e.ty)?;
                self.line(&format!("{t} = ({x} == 0);"));
                t
            }
            TExpr::Bin(op, a, b) => {
                let operand = a.ty;
                let l = self.atom(a)?;
                let r = self.atom(b)?;
                let rhs = match op {
                    // IEEE arithmetic never panics: 1 / 0 is infinity.
                    BinOp::Add if operand == Type::Float => format!("({l} + {r})"),
                    BinOp::Sub if operand == Type::Float => format!("({l} - {r})"),
                    BinOp::Mul if operand == Type::Float => format!("({l} * {r})"),
                    BinOp::Div if operand == Type::Float => format!("({l} / {r})"),
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::DivTrunc if operand != Type::Int => {
                        return Err(unsupported(format!("'{}' on {operand:?}", op.symbol())))
                    }
                    BinOp::Div => return Err(unsupported("'/' on anything but doubles")),
                    BinOp::Add => format!("atto_add64({l}, {r})"),
                    BinOp::Sub => format!("atto_sub64({l}, {r})"),
                    BinOp::Mul => format!("atto_mul64({l}, {r})"),
                    BinOp::DivTrunc => format!("atto_div64({l}, {r})"),
                    BinOp::Eq => format!("({l} == {r})"),
                    BinOp::Ne => format!("({l} != {r})"),
                    BinOp::Lt => format!("({l} < {r})"),
                    BinOp::Le => format!("({l} <= {r})"),
                    BinOp::Gt => format!("({l} > {r})"),
                    BinOp::Ge => format!("({l} >= {r})"),
                    // Eager, left-to-right condition combinators on 0/1 bools.
                    BinOp::And => format!("({l} & {r})"),
                    BinOp::Or => format!("({l} | {r})"),
                };
                let t = self.temp(e.ty)?;
                self.line(&format!("{t} = {rhs};"));
                t
            }
            TExpr::Xor(a, b) => {
                let l = self.atom(a)?;
                let r = self.atom(b)?;
                let t = self.temp(e.ty)?;
                self.line(&format!("{t} = ({l} ^ {r});"));
                t
            }
            TExpr::Ternary(c, a, b) => {
                let cv = self.atom(c)?;
                let t = self.temp(e.ty)?;
                self.open(&format!("if ({cv})"));
                let av = self.atom(a)?;
                self.line(&format!("{t} = {av};"));
                self.close("");
                self.open("else");
                let bv = self.atom(b)?;
                self.line(&format!("{t} = {bv};"));
                self.close("");
                t
            }
            TExpr::Call(i, args) => {
                let mut vals = Vec::with_capacity(args.len() + 2);
                let recursive = self.graph.recursive(self.i, *i);
                let throws = self.graph.throws(*i);
                if self.graph.counts(*i) {
                    vals.push(if recursive { "depth + 1" } else { "depth" }.to_string());
                }
                if self.graph.state(*i) {
                    vals.push("self".into());
                }
                if throws {
                    vals.push("err".into());
                    self.catches |= !self.traps.is_empty();
                }
                for a in args {
                    vals.push(self.atom(a)?);
                }
                self.calls.push(CallTo { to: *i, trapped: !self.traps.is_empty() });
                if recursive {
                    self.line("if (depth >= ATTO_MAX_CALL_DEPTH) atto_panic(ATTO_PANIC_STACK);");
                }
                let call = format!("{}({})", fn_name(self.p, *i)?, vals.join(", "));
                let result = if e.ty == Type::Void {
                    self.line(&format!("{call};"));
                    String::new()
                } else {
                    let t = self.temp(e.ty)?;
                    self.line(&format!("{t} = {call};"));
                    t
                };
                if throws {
                    self.thrown()?;
                }
                result
            }
            TExpr::Print { value, newline } => {
                let f = print_function(value.ty)?;
                let v = self.atom(value)?;
                self.line(&format!("{f}({v});"));
                if *newline {
                    self.line("atto_print_newline();");
                }
                String::new()
            }
            TExpr::PrintStr { offset, len, newline } => {
                self.in_data(*offset, *len)?;
                self.line(&format!("atto_print_str(atto_data + {offset}, {len});"));
                if *newline {
                    self.line("atto_print_newline();");
                }
                String::new()
            }
            // `tmp` is a scratch local for the Wasm emitter only.
            TExpr::PrintStrVal { value, newline, .. } => {
                let v = self.atom(value)?;
                // Name the operand: it is used twice.
                let t = self.temp(Type::Str)?;
                self.line(&format!("{t} = {v};"));
                self.line(&format!("atto_print_str({t}.ptr, {t}.len);"));
                if *newline {
                    self.line("atto_print_newline();");
                }
                String::new()
            }
            TExpr::Alloc(bytes) if matches!(e.ty, Type::Class(_)) && bytes % FIELD_BYTES == 0 => {
                let t = self.temp(e.ty)?;
                self.uses.allocates = true;
                self.line(&format!("{t} = atto_object({});", bytes / FIELD_BYTES));
                t
            }
            // Read now: a later operand may assign the field.
            TExpr::FieldGet { obj, offset } => {
                let o = self.atom(obj)?;
                let t = self.temp(e.ty)?;
                self.line(&format!("{t} = {};", field(&o, *offset, e.ty)?));
                t
            }
            TExpr::EnumVal(ordinal) => format!("{ordinal}"),
            // `tmp` is a scratch local for the Wasm emitter only. Like the
            // guest Wasm, take the memory before evaluating the payload.
            TExpr::AdtNew { tag, payload, .. } if tagged(e.ty) => {
                self.uses.allocates = true;
                let t = self.temp(e.ty)?;
                self.line(&format!("{t} = atto_object(2);"));
                self.line(&format!("{} = {tag};", field(&t, TAG, Type::Bool)?));
                if let Some(payload) = payload {
                    let x = self.atom(payload)?;
                    self.line(&format!("{} = {x};", field(&t, PAYLOAD, payload.ty)?));
                }
                t
            }
            // Some(value), or None when evaluating it threw. A panic is not
            // caught. The `_tmp`s are scratch locals for the Wasm emitter only.
            TExpr::Trap { value, .. } if tagged(e.ty) => {
                self.uses.allocates = true;
                let id = self.labels;
                self.labels += 1;
                self.traps.push((id, false));
                let x = self.atom(value)?;
                let caught = self.traps.pop().is_some_and(|trap| trap.1);
                let t = self.temp(e.ty)?;
                let tag = field(&t, TAG, Type::Bool)?;
                let payload = format!("{} = {x};", field(&t, PAYLOAD, value.ty)?);
                if caught {
                    self.line(&format!("atto_trap_{id}: ;"));
                }
                self.line(&format!("{t} = atto_object(2);"));
                if caught {
                    self.line(&format!("{tag} = !err->thrown;"));
                    self.line(&format!("if (!err->thrown) {payload}"));
                    self.line("err->thrown = 0;");
                } else {
                    self.line(&format!("{tag} = 1;"));
                    self.line(&payload);
                }
                t
            }
            TExpr::AdtIs { obj, tag } => {
                let o = self.atom(obj)?;
                let t = self.temp(e.ty)?;
                self.line(&format!("{t} = ({} == {tag});", field(&o, TAG, Type::Bool)?));
                t
            }
            TExpr::AdtPayload(obj) => {
                let o = self.atom(obj)?;
                let t = self.temp(e.ty)?;
                self.line(&format!("{t} = {};", field(&o, PAYLOAD, e.ty)?));
                t
            }
            // `value?`: on None or Err, return it from this function as it is.
            TExpr::AdtPropagate { source, success_tag, .. } => {
                self.uses.note(source.ty);
                let o = self.atom(source)?;
                self.line(&format!("if ({} != {success_tag}) return {o};", field(&o, TAG, Type::Bool)?));
                let t = self.temp(e.ty)?;
                self.line(&format!("{t} = {};", field(&o, PAYLOAD, e.ty)?));
                t
            }
            // `tmp` is a scratch local for the Wasm emitter only.
            TExpr::PrintObj { obj, pieces, newline, .. } => {
                let o = self.atom(obj)?;
                for piece in pieces {
                    match piece {
                        PrintPiece::Str(offset, len) => {
                            self.in_data(*offset, *len)?;
                            self.line(&format!("atto_print_str(atto_data + {offset}, {len});"));
                        }
                        PrintPiece::Field(offset, t) => {
                            self.uses.note(*t);
                            let f = field(&o, *offset, *t)?;
                            self.line(&match t {
                                Type::Str => format!("atto_print_str({f}.ptr, {f}.len);"),
                                _ => format!("{}({f});", print_function(*t)?),
                            });
                        }
                    }
                }
                if *newline {
                    self.line("atto_print_newline();");
                }
                String::new()
            }
            // Read now: a later operand may assign the field.
            TExpr::GlobalGet(g) => {
                self.state = true;
                let f = state_field(self.p, *g)?;
                let t = self.temp(e.ty)?;
                let cast = if e.ty == Type::Bool { "(int32_t)" } else { "" };
                self.line(&format!("{t} = {cast}{f};"));
                t
            }
            TExpr::Spawn(a, values) => {
                // Evaluated in source order, handed over in the order of `init`.
                let mut given = Vec::new();
                for (index, v) in values {
                    given.push((*index, self.atom(v)?));
                }
                given.sort_by_key(|(index, _)| *index);
                self.spawns.push(*a);
                let t = self.temp(e.ty)?;
                let init = if given.is_empty() {
                    "NULL".into()
                } else {
                    format!("(const int64_t[]){{{}}}", given.iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>().join(", "))
                };
                let init = if start_values(self.p) > 0 { format!(", {}, {init}", given.len()) } else { String::new() };
                self.line(&format!("{t} = atto_spawn({a}{init});"));
                t
            }
            TExpr::Send { target, value, answer } => {
                let to = self.atom(target)?;
                let v = self.atom(value)?;
                if *answer {
                    self.asks = true;
                    let t = self.temp(Type::SendResult)?;
                    self.line(&format!("{t} = atto_send_result({to}, {v});"));
                    return Ok(t);
                }
                self.sends = true;
                self.line(&format!("atto_send({to}, {v});"));
                String::new()
            }
            other => return Err(unsupported(format!("expression {}", variant_name(other)))),
        })
    }

    fn stmts(&mut self, body: &[TStmt]) -> R<()> {
        for s in body {
            self.stmt(s)?;
        }
        Ok(())
    }

    fn stmt(&mut self, s: &TStmt) -> R<()> {
        match s {
            TStmt::Set(i, v) | TStmt::InitializeField(i, v, _) => {
                let x = self.atom(v)?;
                self.line(&format!("v{i} = {x};"));
            }
            TStmt::FieldSet { obj, offset, ty, value } => {
                self.uses.note(*ty);
                let o = self.atom(obj)?;
                let x = self.atom(value)?;
                self.line(&format!("{} = {x};", field(&o, *offset, *ty)?));
            }
            TStmt::GlobalSet(g, v) => {
                self.state = true;
                let f = state_field(self.p, *g)?;
                let x = self.atom(v)?;
                self.line(&format!("{f} = {x};"));
            }
            TStmt::Expr(e) => {
                // Operands are side-effect free; effects were emitted already.
                self.atom(e)?;
            }
            TStmt::Throw(message) => {
                self.throws = true;
                let m = self.atom(message)?;
                self.line(&format!("err->message = {m};"));
                self.line("err->thrown = 1;");
                let leave = self.return_nothing()?;
                self.line(&leave);
            }
            TStmt::Return(Some(e)) => {
                let x = self.atom(e)?;
                self.line(&format!("return {x};"));
            }
            TStmt::Return(None) => self.line("return;"),
            TStmt::If(arms, other) => {
                // Conditions may need statements, so `else if` becomes a
                // nested `else { ... if }`; this keeps evaluation lazy per arm.
                let mut opened = 0;
                for (k, (c, b)) in arms.iter().enumerate() {
                    if k > 0 {
                        self.open("else");
                        opened += 1;
                    }
                    let cv = self.atom(c)?;
                    self.open(&format!("if ({cv})"));
                    self.stmts(b)?;
                    self.close("");
                }
                if let Some(b) = other {
                    self.open("else");
                    self.stmts(b)?;
                    self.close("");
                }
                for _ in 0..opened {
                    self.close("");
                }
            }
            TStmt::Loop { cond, body, update } => {
                let id = self.labels;
                self.labels += 1;
                self.loops.push((id, false));
                self.open("for (;;)");
                if let Some(c) = cond {
                    let cv = self.atom(c)?;
                    self.line(&format!("if (!{cv}) break;"));
                }
                self.stmts(body)?;
                // Emit the label only when used, so -Werror=unused-label holds.
                if self.loops.last().is_some_and(|l| l.1) {
                    self.line(&format!("atto_continue_{id}: ;"));
                }
                self.stmts(update)?;
                self.close("");
                self.loops.pop();
            }
            TStmt::Break => {
                if self.loops.is_empty() {
                    return Err(unsupported("break outside a loop"));
                }
                self.line("break;");
            }
            TStmt::Continue => {
                let top = self.loops.last_mut().ok_or_else(|| unsupported("continue outside a loop"))?;
                top.1 = true;
                let id = top.0;
                self.line(&format!("goto atto_continue_{id};"));
            }
            TStmt::Block(b) => {
                self.open("");
                self.stmts(b)?;
                self.close("");
            }
            TStmt::Unreachable => self.line("atto_unreachable();"),
            other => return Err(unsupported(format!("statement {}", variant_name(other)))),
        }
        Ok(())
    }
}

fn signature(p: &TProgram, graph: &Graph, i: usize) -> R<String> {
    let f = &p.funcs[i];
    let mut params = Vec::new();
    if graph.counts(i as u32) {
        params.push("uint32_t depth".to_string());
    }
    if graph.state(i as u32) {
        params.push("int64_t *self".to_string());
    }
    if graph.throws(i as u32) {
        params.push("atto_error *err".to_string());
    }
    for (j, t) in f.params.iter().enumerate() {
        params.push(format!("{} v{j}", cty(*t)?));
    }
    Ok(format!(
        "static {} {}({})",
        cty(f.ret)?,
        fn_name(p, i as u32)?,
        if params.is_empty() { "void".into() } else { params.join(", ") }
    ))
}

fn function(p: &TProgram, graph: &Graph, i: usize, f: &TFunc) -> R<Emitted> {
    let mut out = String::new();
    let mut cx = FnCx::new(p, graph, i);
    cx.stmts(&f.body)?;
    if f.ret == Type::Void {
        cx.line("return;");
    } else {
        // The checker proves every path returns; reaching here is a bug.
        cx.line("atto_unreachable();");
    }
    writeln!(out, "{} {{", signature(p, graph, i)?).unwrap();
    if cx.catches && !graph.throws(i as u32) {
        out.push_str("    atto_error error = {{NULL, 0}, 0};\n    atto_error *err = &error;\n");
    }
    for (j, t) in f.locals.iter().enumerate() {
        let c = cty(*t)?;
        writeln!(out, "    {c} v{} = {};", j + f.params.len(), zero(c)).unwrap();
    }
    cx.declare_temps(&mut out);
    out.push_str(&cx.body);
    out.push_str("}\n\n");
    for t in f.params.iter().chain(&f.locals).chain([&f.ret]) {
        cx.uses.note(*t);
    }
    Ok(Emitted { text: out, uses: cx.uses, calls: cx.calls, throws: cx.throws, state: cx.state, spawns: cx.spawns, sends: cx.sends, asks: cx.asks, blocks: cx.blocks })
}

fn emit_library(p: &TProgram, graph: &Graph, functions: &[Emitted], library: &Library, mut out: String) -> R<String> {
    out.truncate(out.len() - 1);
    writeln!(out, "#include <stdbool.h>\n#include \"{}\"\n", library.header).unwrap();
    let bodies = || p.funcs.iter().enumerate().filter(|(i, _)| *i != p.main as usize);
    for (i, _) in bodies() {
        writeln!(out, "{};", signature(p, graph, i)?).unwrap();
    }
    out.push('\n');
    for (i, _) in bodies() {
        out.push_str(&functions[i].text);
    }
    for name in &library.exports {
        let (i, f) = bodies()
            .find(|(_, f)| f.name == *name)
            .ok_or_else(|| unsupported(format!("the library export {name}")))?;
        // Inside the unit a bool is an int32_t holding 0 or 1. C `bool` makes
        // every caller's value 0 or 1 before it gets here.
        let external = |t: Type| match t {
            Type::Int => Ok("int64_t"),
            Type::Bool => Ok("bool"),
            other => Err(unsupported(format!("{other:?} in the signature of the library export {name}"))),
        };
        let params = f.params.iter().enumerate()
            .map(|(j, t)| Ok(format!("{} v{j}", external(*t)?)))
            .collect::<R<Vec<_>>>()?;
        let depth = graph.counts(i as u32).then(|| "0".to_string());
        let args: Vec<String> = depth.into_iter().chain((0..params.len()).map(|j| format!("v{j}"))).collect();
        writeln!(
            out,
            "{} atto_{}_{}({}) {{\n    return {}({}){};\n}}\n",
            external(f.ret)?,
            library.unit.replace('/', "_"),
            c_ident(name),
            if params.is_empty() { "void".into() } else { params.join(", ") },
            fn_name(p, i as u32)?,
            args.join(", "),
            if f.ret == Type::Bool { " != 0" } else { "" }
        )
        .unwrap();
    }
    Ok(out)
}

/// The most starting values that one actor type declares.
fn start_values(p: &TProgram) -> u32 {
    p.actors.iter().filter_map(|a| a.start).map(|s| s.values).max().unwrap_or(0)
}

/// The part of a program that starts actors and hands them their messages.
struct Actors {
    text: String,
    /// Turns make strings or objects, which needs `atto_rt_obj.h`.
    turn_area: bool,
    /// Something is ever sent.
    mail: bool,
    /// Some actor has `on_start`.
    start: bool,
}

/// `None` when nothing reachable starts an actor.
fn emit_actors(p: &TProgram, graph: &Graph, functions: &[Emitted], started: &[bool], reached: &[bool]) -> R<Option<Actors>> {
    let any = |of: fn(&Emitted) -> bool| functions.iter().zip(reached).any(|(f, r)| *r && of(f));
    let (sends, asks) = (any(|f| f.sends), any(|f| f.asks));
    let mail = sends || asks;
    let types: Vec<usize> = (0..p.actors.len()).filter(|a| started[*a]).collect();
    if graph.state(p.main) {
        return Err(unsupported("actor state outside an actor"));
    }
    if types.is_empty() {
        return Ok(None);
    }
    let fields = types.iter().map(|a| p.actors[*a].inits.len()).max().unwrap_or(0);
    let mut out = String::new();
    if fields > 0 {
        writeln!(out, "static int64_t atto_state[ATTO_MAX_ACTORS][{fields}];\n").unwrap();
    }
    let start = |a: usize| format!("atto_start{a}_{}", c_ident(&p.actors[a].name));
    for &a in types.iter().filter(|a| !p.actors[**a].inits.is_empty()) {
        let mut cx = FnCx::new(p, graph, p.main as usize);
        for (global, init) in &p.actors[a].inits {
            cx.stmt(&TStmt::GlobalSet(*global, init.clone()))?;
        }
        if !cx.calls.is_empty() || cx.uses.allocates || cx.sends || cx.asks || !cx.spawns.is_empty() {
            return Err(unsupported("an actor field whose first value is not a constant"));
        }
        writeln!(out, "static void {}(int64_t *self) {{", start(a)).unwrap();
        cx.declare_temps(&mut out);
        out.push_str(&cx.body);
        out.push_str("}\n\n");
    }
    let values = start_values(p);
    if values > 0 {
        writeln!(out, "/* Starting values, kept until on_start takes them. */\nstatic int64_t atto_init[ATTO_MAX_ACTORS][{values}];\n").unwrap();
        out.push_str("static uint32_t atto_spawn(uint32_t type, int given, const int64_t *init) {\n");
        out.push_str("    const uint32_t ref = atto_actor_new(type);\n");
        out.push_str("    for (int i = 0; i < given; ++i) atto_init[ref][i] = init[i];\n");
    } else {
        out.push_str("static uint32_t atto_spawn(uint32_t type) {\n    const uint32_t ref = atto_actor_new(type);\n");
    }
    if fields > 0 {
        out.push_str("    int64_t *self = atto_state[ref];\n    switch (type) {\n");
        for &a in &types {
            writeln!(out, "    case {a}:").unwrap();
            if !p.actors[a].inits.is_empty() {
                writeln!(out, "        {}(self);", start(a)).unwrap();
            }
            out.push_str("        break;\n");
        }
        out.push_str("    default:\n        atto_unreachable();\n    }\n");
    }
    out.push_str("    return ref;\n}\n\n");

    // Everything a turn can run.
    let mut turn = vec![false; functions.len()];
    let mut pending: Vec<u32> = types.iter().filter_map(|a| p.actors[*a].receive).collect();
    let mut uses = Uses::default();
    while let Some(i) = pending.pop() {
        if !std::mem::replace(&mut turn[i as usize], true) {
            let f = &functions[i as usize];
            uses.add(f.uses);
            pending.extend(f.calls.iter().map(|c| c.to));
        }
    }
    let starts: Vec<usize> = types.iter().copied().filter(|a| p.actors[*a].start.is_some()).collect();
    let start = !starts.is_empty();
    // A program that never sends needs neither turns nor `send`.
    if !mail && !start {
        return Ok(Some(Actors { text: out, turn_area: false, mail, start }));
    }

    // A turn works on a copy of the state, which is kept only if it succeeds.
    if fields > 0 {
        writeln!(out, "static int64_t atto_work[{fields}];").unwrap();
    }
    if start {
        emit_starts(p, graph, &starts, fields, &mut out)?;
    }
    if !mail {
        return Ok(Some(Actors { text: out, turn_area: false, mail, start }));
    }
    if uses.allocates {
        out.push_str("static atto_slot atto_turn_area[ATTO_HEAP_BYTES / 8];\n\n");
    }
    out.push_str("static atto_mail atto_now;\nstatic int64_t atto_sequence;\nstatic int32_t atto_in_turn;\n\n");
    out.push_str("static void atto_receive(void) {\n    switch (atto_actors[atto_now.to].type) {\n");
    for &a in &types {
        let Some(receive) = p.actors[a].receive else { continue };
        if graph.throws(receive) {
            return Err(unsupported("an Error thrown out of an actor"));
        }
        let mut args = Vec::new();
        if graph.counts(receive) {
            args.push("0");
        }
        if graph.state(receive) {
            args.push("atto_work");
        }
        args.extend(["atto_now.value", "atto_sequence"]);
        writeln!(out, "    case {a}:\n        {}({});\n        break;", fn_name(p, receive)?, args.join(", ")).unwrap();
    }
    out.push_str("    default:\n        atto_unreachable();\n    }\n}\n\n");
    out.push_str("/* Hand the oldest message to its actor. */\nstatic void atto_turn(void) {\n");
    if start {
        out.push_str("    atto_start_actors();\n");
    }
    out.push_str("    atto_now = atto_mail_take();\n    atto_actor *actor = &atto_actors[atto_now.to];\n");
    out.push_str("    if (actor->ended) {\n        ++actor->abandoned;\n        return;\n    }\n");
    out.push_str("    atto_sequence = actor->received++;\n");
    if fields > 0 {
        writeln!(out, "    int64_t *state = atto_state[atto_now.to];").unwrap();
        writeln!(out, "    for (int i = 0; i < {fields}; ++i) atto_work[i] = state[i];").unwrap();
    }
    if uses.allocates {
        out.push_str("    atto_area area = {atto_turn_area, 0};\n    atto_area_swap(&area);\n");
        writeln!(out, "    atto_heap_init({});", p.data.len()).unwrap();
    }
    out.push_str("    const uint32_t waiting = atto_queue_len, started = atto_actor_count;\n");
    out.push_str("    atto_in_turn = 1;\n    const int32_t panic = atto_attempt(atto_receive);\n    atto_in_turn = 0;\n");
    if uses.allocates {
        out.push_str("    /* State and mail hold only numbers, so nothing refers to the area now. */\n    atto_area_swap(&area);\n");
    }
    // Only this turn has added to the queue and the table since it began, and no
    // actor it started has run, so cutting both back undoes all of it.
    out.push_str("    if (panic) {\n        atto_mail_cut(waiting);\n        atto_actor_count = started;\n");
    out.push_str("        atto_actor_failed(atto_now.to, panic);\n        return;\n    }\n");
    if fields > 0 {
        writeln!(out, "    for (int i = 0; i < {fields}; ++i) state[i] = atto_work[i];").unwrap();
    }
    out.push_str("}\n\n");
    // In both, handling a message during a turn would start a turn within it.
    if sends {
        out.push_str("static void atto_send(uint32_t to, int64_t value) {\n");
        out.push_str("    if (atto_in_turn) {\n        if (atto_queue_len == ATTO_QUEUE_PLACES) atto_panic(ATTO_PANIC_MAIL);\n    } else {\n");
        out.push_str("        while (atto_queue_len >= ATTO_MAIL_CAPACITY) atto_turn();\n    }\n    atto_mail_put(to, value);\n}\n\n");
    }
    if asks {
        out.push_str("static int64_t atto_send_result(uint32_t to, int64_t value) {\n");
        out.push_str("    while (!atto_in_turn && !atto_actors[to].ended && atto_queue_len >= ATTO_MAIL_CAPACITY) atto_turn();\n");
        out.push_str("    if (atto_actors[to].ended) return ATTO_SEND_TERMINATED;\n");
        out.push_str("    if (atto_queue_len == ATTO_QUEUE_PLACES) return ATTO_SEND_FULL;\n    return atto_mail_put(to, value);\n}\n\n");
    }
    Ok(Some(Actors { text: out, turn_area: uses.allocates, mail, start }))
}

/// `atto_start_actors`, which runs `on_start` of the actors started since the
/// last call. Each is a step of its own, before the actor's first message.
///
/// The frontend lets `on_start` only compute values and set fields. So running it
/// again after a failure would fail the same way, and running it again after a
/// later restart would change nothing: the kept state has what it set.
fn emit_starts(p: &TProgram, graph: &Graph, starts: &[usize], fields: usize, out: &mut String) -> R<()> {
    out.push_str("/* The first actor whose on_start has not run. */\nstatic uint32_t atto_next_start;\n\n");
    out.push_str("static void atto_on_start(void) {\n    switch (atto_actors[atto_next_start].type) {\n");
    for &a in starts {
        let Some(s) = p.actors[a].start else { continue };
        if graph.throws(s.func) || graph.counts(s.func) {
            return Err(unsupported("an on_start that does more than set fields"));
        }
        let state = graph.state(s.func).then(|| "atto_work".to_string());
        let args: Vec<String> = state.into_iter().chain((0..s.values).map(|i| format!("atto_init[atto_next_start][{i}]"))).collect();
        writeln!(out, "    case {a}:\n        {}({});\n        break;", fn_name(p, s.func)?, args.join(", ")).unwrap();
    }
    out.push_str("    default:\n        break;\n    }\n}\n\n");
    out.push_str("static void atto_start_actors(void) {\n    for (; atto_next_start < atto_actor_count; ++atto_next_start) {\n");
    if fields > 0 {
        out.push_str("        int64_t *state = atto_state[atto_next_start];\n");
        writeln!(out, "        for (int i = 0; i < {fields}; ++i) atto_work[i] = state[i];").unwrap();
    }
    out.push_str("        const int32_t panic = atto_attempt(atto_on_start);\n");
    out.push_str("        if (panic) {\n            atto_actor_start_failed(atto_next_start, panic);\n            continue;\n        }\n");
    if fields > 0 {
        writeln!(out, "        for (int i = 0; i < {fields}; ++i) state[i] = atto_work[i];").unwrap();
    }
    out.push_str("    }\n}\n\n");
    Ok(())
}

/// Emit one C11 translation unit for a checked program.
pub fn emit(p: &TProgram) -> R<String> {
    emit_unit(p, None)
}

fn emit_unit(p: &TProgram, library: Option<&Library>) -> R<String> {
    if library.is_some() && !p.actors.is_empty() {
        return Err(unsupported("actors in a library unit"));
    }
    if !p.generators.is_empty() {
        return Err(unsupported("generators"));
    }
    if let Some(bad) = p.imports.iter().find(|i| {
        !matches!(i, Import::PrintI64 | Import::PrintF64 | Import::PrintBool | Import::PrintStr | Import::PrintNewline
            | Import::ActorSpawn | Import::ActorSend | Import::ActorSendResult | Import::ActorInitPut | Import::ActorInitGet)
    }) {
        return Err(unsupported(format!("the host import {}", bad.name())));
    }
    if library.is_some() && !p.imports.is_empty() {
        return Err(unsupported("output from a library unit"));
    }
    let main = p.funcs.get(p.main as usize).ok_or_else(|| unsupported("a program without main"))?;
    if !main.params.is_empty() || !matches!(main.ret, Type::Int | Type::Void) {
        return Err(unsupported("a main with parameters or a non-int result"));
    }

    // How a call is emitted depends on the whole call graph, so go over every
    // function once to find the calls and once more to emit them.
    let all = |graph: &Graph| -> R<Vec<Emitted>> {
        p.funcs.iter().enumerate().map(|(i, f)| function(p, graph, i, f)).collect()
    };
    let graph = Graph::new(&all(&Graph::default())?);
    let functions = all(&graph)?;
    // Every function is checked above, but a program contains only those it can
    // reach: the frontend adds copy functions that are often unused, and C
    // compilers warn about unused static functions.
    let mut reached = vec![library.is_some(); functions.len()];
    let mut pending = vec![p.main];
    // An actor type counts once something reachable starts it, and its receive
    // once something reachable sends.
    let mut started = vec![false; p.actors.len()];
    let mut mail = false;
    loop {
        while let Some(i) = pending.pop() {
            if !std::mem::replace(&mut reached[i as usize], true) {
                let f = &functions[i as usize];
                pending.extend(f.calls.iter().map(|c| c.to));
                mail |= f.sends || f.asks;
                for &a in &f.spawns {
                    *started.get_mut(a as usize).ok_or_else(|| unsupported("an unknown actor type"))? = true;
                }
            }
        }
        let starts = p.actors.iter().zip(&started).filter(|(_, s)| **s).filter_map(|(a, _)| a.start.map(|s| s.func));
        pending.extend(starts.filter(|f| !reached[*f as usize]));
        if mail {
            let receives = p.actors.iter().zip(&started).filter(|(_, s)| **s).filter_map(|(a, _)| a.receive);
            pending.extend(receives.filter(|r| !reached[*r as usize]));
        }
        if pending.is_empty() {
            break;
        }
    }
    let mut uses = Uses::default();
    for (_, Emitted { uses: u, .. }) in functions.iter().enumerate().filter(|(i, _)| reached[*i]) {
        uses.add(*u);
    }
    let actors = emit_actors(p, &graph, &functions, &started, &reached)?;

    let mut out = String::new();
    writeln!(
        out,
        "/* Generated by attoc-c {EMITTER_VERSION} (frontend atto-compiler-browser {FRONTEND_VERSION}). Do not edit. */"
    )
    .unwrap();
    out.push_str("#include \"atto_rt.h\"\n");
    if uses.doubles {
        out.push_str("#include \"atto_rt_f64.h\"\n");
    }
    if uses.strings {
        out.push_str("#include \"atto_rt_str.h\"\n");
    }
    if uses.objects || actors.as_ref().is_some_and(|a| a.turn_area) {
        out.push_str("#include \"atto_rt_obj.h\"\n");
    }
    if actors.is_some() {
        out.push_str("#include \"atto_rt_actor.h\"\n");
    }
    out.push('\n');
    if let Some(l) = library {
        // Joined strings and objects are never freed, so repeated calls would
        // fill the area.
        if uses.strings || uses.objects {
            return Err(unsupported("string or class values in a library unit"));
        }
        return emit_library(p, &graph, &functions, l, out);
    }
    // At least one byte so the array is valid C even without literals.
    let data: Vec<String> = if p.data.is_empty() {
        vec!["0".into()]
    } else {
        p.data.iter().map(|b| b.to_string()).collect()
    };
    writeln!(out, "static const unsigned char atto_data[{}] = {{", data.len()).unwrap();
    for chunk in data.chunks(16) {
        writeln!(out, "    {},", chunk.join(", ")).unwrap();
    }
    out.push_str("};\n\n");

    for i in (0..p.funcs.len()).filter(|i| reached[*i]) {
        writeln!(out, "{};", signature(p, &graph, i)?).unwrap();
    }
    out.push('\n');
    if let Some(a) = &actors {
        out.push_str(&a.text);
    }
    for (_, f) in functions.iter().enumerate().filter(|(i, _)| reached[*i]) {
        out.push_str(&f.text);
    }
    let entry = fn_name(p, p.main)?;
    out.push_str("int64_t atto_guest_main(void) {\n");
    if uses.strings || uses.objects {
        writeln!(out, "    atto_heap_init({});", p.data.len()).unwrap();
    }
    let throws = graph.throws(p.main);
    let mut args = Vec::new();
    if graph.counts(p.main) {
        args.push("0");
    }
    if throws {
        args.push("&error");
        out.push_str("    atto_error error = {{NULL, 0}, 0};\n");
    }
    let (set, result) = if main.ret == Type::Void { ("", "0") } else { ("int64_t result = ", "result") };
    writeln!(out, "    {set}{entry}({});", args.join(", ")).unwrap();
    if throws {
        out.push_str("    if (error.thrown) atto_uncaught(error.message);\n");
    }
    // Actors handle the mail that is left. Not reached when main failed.
    let (mail, start) = actors.map_or((false, false), |a| (a.mail, a.start));
    if mail {
        out.push_str("    while (atto_queue_len) atto_turn();\n");
    }
    if start {
        out.push_str("    atto_start_actors();\n");
    }
    if mail {
        out.push_str("    atto_actors_finish();\n");
    }
    writeln!(out, "    return {result};\n}}").unwrap();
    Ok(out)
}
