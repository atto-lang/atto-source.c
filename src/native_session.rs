use std::{
    fs,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

extern "C" {
    fn atto_c_source_flags() -> i32;
    fn atto_c_plan(src: *const u8, size: usize, out: *mut u8, limit: usize) -> usize;
}

pub fn emit(args: &[String]) -> Option<String> {
    let [profile, package, symbol, hash, file] = args else {
        return None;
    };
    if profile != "regular"
        || package != "archive_store"
        || symbol != "session_blocking"
        || hash.len() != 64
        || !hash.bytes().all(|c| matches!(c,b'0'..=b'9'|b'a'..=b'f'))
    {
        return None;
    }
    let source = read_source(file)?;
    let mut out = [0u8; 195];
    // SAFETY: both buffers remain live and disjoint for this synchronous call.
    // The bridge checks capacity, catches exceptions and never retains a pointer.
    let len = unsafe { atto_c_plan(source.as_ptr(), source.len(), out.as_mut_ptr(), out.len()) };
    let plan = std::str::from_utf8(out.get(..len)?).ok()?;
    if plan.is_empty()
        || !plan
            .bytes()
            .all(|c| matches!(c, b'0'..=b'9' | b'a' | b'p' | b'v' | b's' | b'c' | b'r'))
    {
        return None;
    }
    Some(format!("extern int atto_native_launch_session(int, char **, const char *, const char *, const char *, const char *);\nint main(int argc, char **argv) {{\n    return atto_native_launch_session(argc, argv, \"archive_store\", \"session_blocking\", \"{hash}\", \"{plan}\");\n}}\n"))
}

fn read_source(file: &str) -> Option<Vec<u8>> {
    let path = Path::new(file);
    if !path.is_absolute() || !file.ends_with(".atto") {
        return None;
    }
    let stamp = |m: &fs::Metadata| {
        (
            m.dev(),
            m.ino(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        )
    };
    let before = fs::symlink_metadata(path).ok()?;
    if !before.is_file() || !(1..=262144).contains(&before.len()) {
        return None;
    }
    // SAFETY: this returns compile-time POSIX flags without touching memory.
    let flags = unsafe { atto_c_source_flags() };
    let mut fd = fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)
        .ok()?;
    if stamp(&before) != stamp(&fd.metadata().ok()?) {
        return None;
    }
    let mut source = Vec::new();
    (&mut fd).take(262145).read_to_end(&mut source).ok()?;
    if source.len() as u64 != before.len() || stamp(&before) != stamp(&fd.metadata().ok()?) {
        return None;
    }
    Some(source)
}

// This profile has exactly one call. The host must request the return
// signature explicitly. Never substitute it for the integer-returning ABI.
pub fn emit_buffer(args: &[String]) -> Option<String> {
    use atto_compiler::lexer::{lex, Tok::*};
    let [profile, package, symbol, hash, file, signature] = args else {
        return None;
    };
    let identifier = |s: &str| {
        (1..=63).contains(&s.len()) && s.bytes().enumerate().all(|(i, b)| {
            b == b'_' || b.is_ascii_lowercase() || (i > 0 && b.is_ascii_digit())
        })
    };
    let name = |s: &str| {
        identifier(s) && !matches!(s, "unsafe" | "mut" | "susp" | "suspends" | "main" |
            "int" | "pub" | "fnc" | "import" | "from" | "return" | "const" | "let" | "val")
    };
    if profile != "regular" || signature != "bytes->bytes"
        || !identifier(package) || !name(symbol) || symbol == "try_publish"
        || hash.len() != 64 || !hash.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
    {
        return None;
    }
    let bytes = read_source(file)?;
    let input = std::str::from_utf8(&bytes).ok()?;
    if !input.is_ascii() || input.contains(['\'', '\\', '\0']) || input.contains("oreslang:checked-i64") {
        return None;
    }
    let tokens: Vec<_> = lex(input).ok()?.into_iter().map(|t| t.tok).collect();
    let [Ident(import), Ident(alias), Ident(from), Str(module), Semi, Ident(public),
        Ident(fnc), Ident(main), LParen, Ident(arg_type), Ident(arg), RParen, Colon,
        Ident(result), LBrace, Ident(ret), Ident(receiver), Dot, Ident(method), LParen,
        Ident(operand), RParen, Semi, RBrace, Eof] = tokens.as_slice() else {
        return None;
    };
    if import != "import" || from != "from" || module != &format!("native:{package}")
        || public != "pub" || fnc != "fnc" || main != "main" || ret != "return"
        || arg_type != "Bytes" || result != "Bytes"
        || !name(alias) || !name(arg) || arg == alias || operand != arg
        || receiver != alias || method != symbol
    {
        return None;
    }
    Some(format!(r#"extern int atto_native_launch_buffer(int, char **, const char *, const char *, const char *);
int main(int argc, char **argv) {{
    return atto_native_launch_buffer(argc, argv, "{package}", "{symbol}", "{hash}");
}}
"#))
}
