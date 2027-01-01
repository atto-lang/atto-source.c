//! `--emit=c-library`: a C program links against a compiled unit.
//! `tests/library/scale.atto.h` is the output of atto-source.rs
//! `attoc --emit-header=c --unit core/scale tests/library/scale.atto`.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const UNIT: &str = include_str!("library/scale.atto");
const HEADER: &str = include_str!("library/scale.atto.h");

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir(name: &str, unit: &str, header: &str) -> Dir {
    let path = std::env::temp_dir().join(format!("attoc-c-library-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("unit.atto"), unit).unwrap();
    std::fs::write(path.join("scale.atto.h"), header).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_attoc-c"))
        .current_dir(&path)
        .args(["--emit=c-library", "--unit", "core/scale", "--header", "scale.atto.h", "unit.atto", "-o", "unit.c"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    Dir(path)
}

fn cc(dir: &Path, args: &[&str]) -> Output {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    Command::new(std::env::var("CC").unwrap_or_else(|_| "cc".into()))
        .current_dir(dir)
        .args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-Wmissing-prototypes"])
        .arg("-I").arg(root.join("runtime"))
        .args(args)
        .output()
        .expect("a C compiler is required")
}

#[test]
fn a_c_program_links_against_a_unit() {
    let dir = dir("link", UNIT, HEADER);
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let client = root.join("tests/library/client.c");
    let runtime = root.join("runtime/atto_rt.c");
    let built = cc(&dir.0, &[
        "-I.", "-DATTO_RT_NO_MAIN", client.to_str().unwrap(), "unit.c", runtime.to_str().unwrap(), "-o", "client",
    ]);
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let run = Command::new(dir.0.join("client")).output().unwrap();
    assert_eq!((run.status.code(), &run.stdout[..]), (Some(0), &b"ok\n"[..]));
    let trap = Command::new(dir.0.join("client")).arg("overflow").output().unwrap();
    assert_eq!((trap.status.code(), &trap.stderr[..]), (Some(101), &b"PANIC:1\n"[..]));
    assert!(trap.stdout.is_empty());
}

#[test]
fn the_c_compiler_rejects_a_header_that_disagrees() {
    let header = |from: &str, to: &str| {
        assert!(HEADER.contains(from));
        HEADER.replace(from, to)
    };
    for (name, header) in [
        ("type", header("int64_t value, bool negate", "int64_t value, int64_t negate")),
        ("arity", header("scale_scale(int64_t value, bool negate)", "scale_scale(int64_t value)")),
        ("missing", header("bool atto_core_scale_both(bool a, bool b);\n", "")),
    ] {
        let dir = dir(name, UNIT, &header);
        assert!(!cc(&dir.0, &["-c", "unit.c", "-o", "unit.o"]).status.success(), "{name}");
    }
}

#[test]
fn library_output_is_deterministic_and_has_no_entry_point() {
    let c = atto_c::compile_library(UNIT, "core/scale", "scale.atto.h").unwrap();
    assert_eq!(c, atto_c::compile_library(UNIT, "core/scale", "scale.atto.h").unwrap());
    assert!(!c.contains("main"), "{c}");
    assert!(!c.contains("atto_core_scale_square"), "private functions stay internal:\n{c}");
}

#[test]
fn a_unit_can_use_doubles_inside() {
    let unit = UNIT.replace("return square(root) == value;", "return root * root / 2 == value / 2;");
    assert_ne!(unit, UNIT);
    let dir = dir("double", &unit, HEADER);
    let built = cc(&dir.0, &["-c", "unit.c", "-o", "unit.o"]);
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
}

#[test]
fn units_outside_the_profile_are_refused() {
    let ok = "pub fnc ok(int a): int { return a; }\n";
    for extra in [
        "pub fnc main(): int { return 0; }",
        "pub fnc ok(int a, int b): int { return a + b; }",
        "pub fnc show(int a): int { stdio.println(a); return a; }",
        "fnc same(string a): bool { return a == \"x\"; }",
        "pub fnc half(int a): float { return 0.5; }",
        "pub define class P as pub int x; end",
        "export pub fnc ok;",
    ] {
        assert!(atto_c::compile_library(&format!("{ok}{extra}"), "core/x", "x.atto.h").is_err(), "{extra}");
    }
    assert!(atto_c::compile_library("fnc hidden(): int { return 1; }", "core/x", "x.atto.h").is_err());
    for (unit, header) in [("core/X", "x.atto.h"), ("../x", "x.atto.h"), ("", "x.atto.h"), ("core/x", "x.h"), ("core/x", "a\"b.atto.h")] {
        assert!(atto_c::compile_library(ok, unit, header).is_err(), "{unit} {header}");
    }
}

#[test]
fn a_module_in_a_library_unit_stays_local() {
    // The members of an `as ... end` body sit at brace depth zero.
    for (open, close) in [("as", "end"), ("{", "}")] {
        let module = |head: &str| {
            format!(
                "{head} math.steps {open} pub fnc twice(int a): int {{ return a * 2; }} {close}\n\
                 pub fnc ok(int a): int {{ return math.steps.twice(a); }}\n"
            )
        };
        let c = atto_c::compile_library(&module("define module"), "core/x", "x.atto.h").unwrap();
        assert!(c.contains("atto_core_x_ok("), "{c}");
        let external: Vec<&str> = c.lines().filter(|l| l.contains("twice") && !l.starts_with("static") && l.contains("atto_core_x")).collect();
        assert_eq!(external, Vec::<&str>::new());
        // A C name for the members of a public module is not specified.
        let err = atto_c::compile_library(&module("define pub module"), "core/x", "x.atto.h").unwrap_err();
        assert_eq!(err.code, "E_C_UNSUPPORTED");
    }
}
