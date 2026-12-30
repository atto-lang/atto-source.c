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

mod actor_init;
use atto_compiler::ast::{BinOp, Type};
use atto_compiler::check::{self, Builtin, Import, TExpr, TFunc, TProgram, TStmt, TE};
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
    if source.len()>atto_compiler::SOURCE_CAP { return Err(Diagnostic::new(
        Pos{line:1,col:1},"E_SOURCE_LIMIT","source exceeds the frontend size limit")); }
    let mut tokens=lexer::lex(source)?;
    let plan=actor_init::lower(&mut tokens)?;
    let program=parser::Parser::new(tokens).parse_program()?;
    emit_program(&check::check(&program)?, plan.as_ref())
}

/// Reference guest Wasm from the same frontend, used by the parity harness.
pub fn compile_reference_wasm(source: &str) -> R<Vec<u8>> {
    atto_compiler::compile(source)
}

fn cty(t: Type) -> R<&'static str> {
    match t {
        Type::Int => Ok("int64_t"),
        Type::Bool | Type::ActorRef(_) => Ok("int32_t"),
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
            TExpr::Builtin(op, a, b) => {
                let l = self.atom(a)?;
                let r = self.atom(b)?;
                let sym = match op {
                    Builtin::And => "&",
                    Builtin::Or => "|",
                    Builtin::Xor => "^",
                };
                let t = self.temp(e.ty)?;
                self.line(&format!("{t} = ({l} {sym} {r});"));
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
            TExpr::GlobalGet(0) if !self.p.actors.is_empty() => "actors->state[actors->current]".into(),
            TExpr::Send {target,value} if !self.p.actors.is_empty() => {
                if value.ty!=Type::Int{return Err(unsupported("non-integer mail"));}
                let target=self.atom(target)?;
                let value=self.atom(value)?;
                self.line(&format!("atto_enqueue(actors,{target},{value});"));
                String::new()
            }
            TExpr::Call(i, args) => {
                let mut vals = Vec::with_capacity(args.len());
                for a in args {
                    vals.push(self.atom(a)?);
                }
                if !self.p.actors.is_empty(){vals.insert(0,"actors".to_string());}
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
            TStmt::GlobalSet(0,v) if !self.p.actors.is_empty() => {
                let value=self.atom(v)?;
                self.line(&format!("actors->state[actors->current]={value};"));
            }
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
    let mut params = f
        .params
        .iter()
        .enumerate()
        .map(|(j, t)| Ok(format!("{} v{j}", cty(*t)?)))
        .collect::<R<Vec<_>>>()?;
    if !p.actors.is_empty(){params.insert(0,"AttoActors *actors".into());}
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

/// Emit one C11 translation unit for a checked program.
pub fn emit(p: &TProgram) -> R<String> {emit_program(p,None)}

fn emit_program(p:&TProgram,plan:Option<&actor_init::Plan>)->R<String>{
    if plan.is_some() && (p.actors.len()!=1 || p.actors[0].inits.len()!=1 ||
        p.actors[0].receive.is_none() || p.globals.len()!=1){
        return Err(unsupported("non-scalar actor layout"));
    }
    if p.heap {
        return Err(unsupported("classes or heap objects"));
    }
    if plan.is_none() && (!p.actors.is_empty() || !p.globals.is_empty()) {
        return Err(unsupported("actors"));
    }
    if !p.generators.is_empty() {
        return Err(unsupported("generators"));
    }
    if p.guest_eh {
        return Err(unsupported("throw or trap expressions"));
    }
    if let Some(bad) = p.imports.iter().find(|i| {
        if plan.is_some() && matches!(i,Import::ActorSpawn|Import::ActorSend){return false;}
        !matches!(i, Import::PrintI64 | Import::PrintBool | Import::PrintStr | Import::PrintNewline)
    }) {
        return Err(unsupported(format!("the host import {}", bad.name())));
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
    if let Some(plan)=&plan {
        writeln!(out,"#define ATTO_INIT_SLOTS {}",plan.slots).unwrap();
        out.push_str(include_str!("actor_runtime.c.inc"));}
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
        if let Some((plan,order))=plan.and_then(|plan|plan.site(&f.name).map(|order|(plan,order))){
            let init=p.funcs.iter().position(|f|f.name==plan.start()).ok_or_else(||unsupported("missing startup"))?;
            let init=fn_name(p,init as u32)?;
            let mut args=vec!["actors".to_string()];
            for k in 0..plan.slots {
                let j=order.iter().position(|&idx|idx==k).ok_or_else(||unsupported("missing argument"))?;
                args.push(format!("v{j}"));
            }
            writeln!(out,"{} {{",signature(p,i)?).unwrap();
            out.push_str("    if (actors->count == 16 || actors->current) atto_unreachable();\n");
            out.push_str("#ifdef ATTO_ACTOR_RESTART_LIMIT\n");
            for (k,arg) in args.iter().skip(1).enumerate() {
                writeln!(out,"    actors->snapshot[actors->count+1][{k}] = {arg};").unwrap();
            }
            out.push_str("#endif\n");
            writeln!(out,"    int64_t state = {init}({});",args.join(", ")).unwrap();
            out.push_str("    actors->state[++actors->count] = state;\n    return actors->count;\n}\n");
        }else{function(p, i, f, &mut out)?;}
    }
    let entry = fn_name(p, p.main)?;
    if let Some(plan)=&plan {
        let receive=fn_name(p,p.actors[0].receive.unwrap())?;
        let start=p.funcs.iter().position(|f|f.name==plan.start()).ok_or_else(||unsupported("missing startup"))?;
        let init=fn_name(p,start as u32)?;
        let args=(0..plan.slots).map(|i|format!(", actors->snapshot[id][{i}]")).collect::<String>();
        writeln!(out,r#"static void dispatch(AttoActors *actors, int64_t value) {{
    const int id = actors->current;
#ifdef ATTO_ACTOR_RESTART_LIMIT
    jmp_buf fault;
    if (setjmp(fault)) {{
        atto_receiver_fault = NULL;
        actors->restarts[id]++;
        actors->seq[id] = actors->state[id] = 0;
        actors->state[id] = {init}(actors{args});
        if (actors->restarts[id] == ATTO_ACTOR_RESTART_LIMIT)
            for (int i = 0; i < ATTO_INIT_SLOTS; ++i) actors->snapshot[id][i] = 0;
        return;
    }}
    if (actors->restarts[id] < ATTO_ACTOR_RESTART_LIMIT)
        atto_receiver_fault = &fault;
#endif
    {receive}(actors, value, actors->seq[id]++);
#ifdef ATTO_ACTOR_RESTART_LIMIT
    atto_receiver_fault = NULL;
#endif
}}"#).unwrap();
        out.push_str("int64_t atto_guest_main(void) {\n    AttoActors actors = {0};\n");
        if main.ret==Type::Void{writeln!(out,"    {entry}(&actors); int64_t result=0;").unwrap();}
        else{writeln!(out,"    int64_t result={entry}(&actors);").unwrap();}
        out.push_str("    for (int32_t i=0; i<actors.tail; ++i) {\n        actors.current = actors.dest[i];\n");
        writeln!(out,"        dispatch(&actors, actors.mail[i]);").unwrap();
        out.push_str("    }\n#ifdef ATTO_ACTOR_RESTART_LIMIT\n    for (int id=1; id<=actors.count; ++id) {\n        volatile int64_t *row = actors.snapshot[id];\n        for (int i=0; i<ATTO_INIT_SLOTS; ++i) row[i]=0;\n    }\n#endif\n    return result;\n}\n");
    }else if main.ret == Type::Void {
        writeln!(out, "int64_t atto_guest_main(void) {{\n    {entry}();\n    return 0;\n}}").unwrap();
    } else {
        writeln!(out, "int64_t atto_guest_main(void) {{\n    return {entry}();\n}}").unwrap();
    }
    Ok(out)
}
