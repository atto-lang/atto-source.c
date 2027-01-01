//! atto-source.c: checked typed IR -> portable C11.
//!
//! M0 scope: closed scalar programs (`int`, `bool`, functions, `if`, loops,
//! `stdio.print`/`println` of ints, bools and string literals). Every other
//! construct is rejected with `E_C_UNSUPPORTED`; nothing is approximated.
//!
//! Emitted-C contract (see `docs/C_CONTRACT.md`):
//! * strict C11, no GNU extensions, so tcc and CompCert accept it;
//! * every subexpression with an effect gets its own named temporary, so C's
//!   unsequenced evaluation order never matters;
//! * signed arithmetic only through the checked helpers in `atto_rt.h`;
//! * output is a pure function of the source (no hash maps, clocks, randomness).

mod select_arms_v1;

use atto_compiler::ast::{BinOp, Type};
use atto_compiler::check::{self, Builtin, Import, TExpr, TFunc, TProgram, TStmt, TE};
use atto_compiler::lexer::Tok;
use atto_compiler::{lexer, parser, Diagnostic, Pos};
use std::fmt::Write;

type R<T> = Result<T, Diagnostic>;

/// Version of the shared frontend this emitter was built against.
pub const FRONTEND_VERSION: &str = atto_compiler::COMPILER_VERSION;
pub const EMITTER_VERSION: &str = env!("CARGO_PKG_VERSION");

fn unsupported(what: impl std::fmt::Display) -> Diagnostic {
    Diagnostic::new(
        // The typed IR carries no source spans yet.
        Pos { line: 1, col: 1 },
        "E_C_UNSUPPORTED",
        format!("atto-source.c M0 does not lower {what}"),
    )
}

/// Parse and check one `.atto` source with the shared frontend.
pub fn check_source(source: &str) -> R<TProgram> {
    if source.len() > atto_compiler::SOURCE_CAP {
        return Err(Diagnostic::new(
            Pos { line: 1, col: 1 },
            "E_SOURCE_LIMIT",
            format!("source exceeds {} UTF-8 bytes", atto_compiler::SOURCE_CAP),
        ));
    }
    let toks = lexer::lex(source)?;
    let mut p = parser::Parser::new(toks);
    let program = p.parse_program()?;
    check::check(&program)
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
/// are refused instead of being left out.
fn public_functions(source: &str) -> R<Vec<String>> {
    let toks = lexer::lex(source)?;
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
        Type::Int => Ok("int64_t"),
        Type::Bool => Ok("int32_t"),
        Type::Void => Ok("void"),
        other => Err(unsupported(format!("values of type {other:?}"))),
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

fn fn_name(p: &TProgram, i: u32) -> R<String> {
    let f = p.funcs.get(i as usize).ok_or_else(|| unsupported("a call to an unknown function"))?;
    Ok(format!("atto_fn{i}_{}", c_ident(&f.name)))
}

struct FnCx<'p> {
    p: &'p TProgram,
    body: String,
    temps: Vec<&'static str>,
    labels: usize,
    /// Open loops: (label id, whether a `continue` targets it).
    loops: Vec<(usize, bool)>,
    depth: usize,
}

impl<'p> FnCx<'p> {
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

    /// Lower `e` and return a side-effect-free C operand (literal, local or
    /// temporary). Effects are emitted as statements, left to right.
    /// Void expressions return an empty string.
    fn atom(&mut self, e: &TE) -> R<String> {
        Ok(match &e.e {
            TExpr::I64(n) if *n == i64::MIN => "INT64_MIN".into(),
            TExpr::I64(n) => format!("INT64_C({n})"),
            TExpr::Bool(b) => (if *b { "1" } else { "0" }).into(),
            TExpr::Local(i) => format!("v{i}"),
            TExpr::Neg(a) => {
                let x = self.atom(a)?;
                let t = self.temp(e.ty)?;
                self.line(&format!("{t} = atto_neg64({x});"));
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
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div if operand != Type::Int => {
                        return Err(unsupported(format!("arithmetic on {operand:?}")))
                    }
                    BinOp::Add => format!("atto_add64({l}, {r})"),
                    BinOp::Sub => format!("atto_sub64({l}, {r})"),
                    BinOp::Mul => format!("atto_mul64({l}, {r})"),
                    BinOp::Div => format!("atto_div64({l}, {r})"),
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
            TExpr::Builtin(Builtin::Xor, a, b) => {
                let l = self.atom(a)?;
                let r = self.atom(b)?;
                let t = self.temp(e.ty)?;
                self.line(&format!("{t} = ({l} ^ {r});"));
                t
            }
            // And and Or skip the second argument once the first decides.
            TExpr::Builtin(op @ (Builtin::And | Builtin::Or), a, b) => {
                let l = self.atom(a)?;
                let t = self.temp(e.ty)?;
                self.line(&format!("{t} = {l};"));
                let not = if *op == Builtin::Or { "!" } else { "" };
                self.open(&format!("if ({not}{t})"));
                let r = self.atom(b)?;
                self.line(&format!("{t} = {r};"));
                self.close("");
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
                let mut vals = Vec::with_capacity(args.len());
                for a in args {
                    vals.push(self.atom(a)?);
                }
                let call = format!("{}({})", fn_name(self.p, *i)?, vals.join(", "));
                if e.ty == Type::Void {
                    self.line(&format!("{call};"));
                    String::new()
                } else {
                    let t = self.temp(e.ty)?;
                    self.line(&format!("{t} = {call};"));
                    t
                }
            }
            TExpr::Print { value, newline } => {
                let f = match value.ty {
                    Type::Int => "atto_print_i64",
                    Type::Bool => "atto_print_bool",
                    other => return Err(unsupported(format!("printing {other:?}"))),
                };
                let v = self.atom(value)?;
                self.line(&format!("{f}({v});"));
                if *newline {
                    self.line("atto_print_newline();");
                }
                String::new()
            }
            TExpr::PrintStr { offset, len, newline } => {
                let end = offset.checked_add(*len).filter(|e| *e as usize <= self.p.data.len());
                if end.is_none() {
                    return Err(unsupported("a string literal outside the module data"));
                }
                self.line(&format!("atto_print_str(atto_data + {offset}, {len});"));
                if *newline {
                    self.line("atto_print_newline();");
                }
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
            TStmt::Set(i, v) => {
                let x = self.atom(v)?;
                self.line(&format!("v{i} = {x};"));
            }
            TStmt::Expr(e) => {
                // Operands are side-effect free; effects were emitted already.
                self.atom(e)?;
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

fn signature(p: &TProgram, i: usize) -> R<String> {
    let f = &p.funcs[i];
    let params = f
        .params
        .iter()
        .enumerate()
        .map(|(j, t)| Ok(format!("{} v{j}", cty(*t)?)))
        .collect::<R<Vec<_>>>()?;
    Ok(format!(
        "static {} {}({})",
        cty(f.ret)?,
        fn_name(p, i as u32)?,
        if params.is_empty() { "void".into() } else { params.join(", ") }
    ))
}

fn function(p: &TProgram, i: usize, f: &TFunc, out: &mut String) -> R<()> {
    let mut cx = FnCx { p, body: String::new(), temps: Vec::new(), labels: 0, loops: Vec::new(), depth: 1 };
    cx.stmts(&f.body)?;
    if f.ret == Type::Void {
        cx.line("return;");
    } else {
        // The checker proves every path returns; reaching here is a bug.
        cx.line("atto_unreachable();");
    }
    writeln!(out, "{} {{", signature(p, i)?).unwrap();
    for (j, t) in f.locals.iter().enumerate() {
        writeln!(out, "    {} v{} = 0;", cty(*t)?, j + f.params.len()).unwrap();
    }
    for (j, c) in cx.temps.iter().enumerate() {
        writeln!(out, "    {c} t{j} = 0;").unwrap();
    }
    out.push_str(&cx.body);
    out.push_str("}\n\n");
    Ok(())
}

fn emit_library(p: &TProgram, library: &Library, mut out: String) -> R<String> {
    out.truncate(out.len() - 1);
    writeln!(out, "#include <stdbool.h>\n#include \"{}\"\n", library.header).unwrap();
    let bodies = || p.funcs.iter().enumerate().filter(|(i, _)| *i != p.main as usize);
    for (i, _) in bodies() {
        writeln!(out, "{};", signature(p, i)?).unwrap();
    }
    out.push('\n');
    for (i, f) in bodies() {
        function(p, i, f, &mut out)?;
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
        let args: Vec<String> = (0..params.len()).map(|j| format!("v{j}")).collect();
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

/// Emit one C11 translation unit for a checked program.
pub fn emit(p: &TProgram) -> R<String> {
    emit_unit(p, None)
}

fn emit_unit(p: &TProgram, library: Option<&Library>) -> R<String> {
    if p.heap {
        return Err(unsupported("classes or heap objects"));
    }
    if !p.actors.is_empty() || !p.globals.is_empty() {
        return Err(unsupported("actors"));
    }
    if !p.generators.is_empty() {
        return Err(unsupported("generators"));
    }
    if p.guest_eh {
        return Err(unsupported("throw or trap expressions"));
    }
    if let Some(bad) = p.imports.iter().find(|i| {
        !matches!(i, Import::PrintI64 | Import::PrintBool | Import::PrintStr | Import::PrintNewline)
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

    let mut out = String::new();
    writeln!(
        out,
        "/* Generated by attoc-c {EMITTER_VERSION} (frontend atto-compiler-browser {FRONTEND_VERSION}). Do not edit. */"
    )
    .unwrap();
    out.push_str("#include \"atto_rt.h\"\n\n");
    if let Some(l) = library {
        return emit_library(p, l, out);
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

    for i in 0..p.funcs.len() {
        writeln!(out, "{};", signature(p, i)?).unwrap();
    }
    out.push('\n');
    for (i, f) in p.funcs.iter().enumerate() {
        function(p, i, f, &mut out)?;
    }
    let entry = fn_name(p, p.main)?;
    if main.ret == Type::Void {
        writeln!(out, "int64_t atto_guest_main(void) {{\n    {entry}();\n    return 0;\n}}").unwrap();
    } else {
        writeln!(out, "int64_t atto_guest_main(void) {{\n    return {entry}();\n}}").unwrap();
    }
    Ok(out)
}
