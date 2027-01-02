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

fn scratch(name: &str) -> Dir {
    let path = std::env::temp_dir().join(format!("attoc-c-library-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    Dir(path)
}

fn dir(name: &str, unit: &str, header: &str) -> Dir {
    let dir = scratch(name);
    let path = &dir.0;
    std::fs::write(path.join("unit.atto"), unit).unwrap();
    std::fs::write(path.join("scale.atto.h"), header).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_attoc-c"))
        .current_dir(&path)
        .args(["--emit=c-library", "--unit", "core/scale", "--header", "scale.atto.h", "unit.atto", "-o", "unit.c"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    dir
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


const SHARED_UNITS: &[&str] = &[
    "alloc/bounds", "alloc/dense_index", "alloc/layout_policy", "alloc/policy/arena_lifecycle",
    "core/borrow_ranges", "core/byte_bounds", "core/byte_budget", "core/size_math", "core/unicode",
    "std/fs_api_policy", "std/fs_io_policy", "std/fs_text_policy", "std/http_response_policy",
];
const SHARED_HEADERS: &[&str] = &["borrow_ranges", "byte_bounds", "byte_budget", "size_math", "unicode"];

#[test]
fn shared_fixtures_and_headers_match_the_pinned_blobs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = include_str!("library/shared-fixtures.tsv");
    assert_eq!(manifest.lines().next(), Some("upstream\tpath\tgit_blob"));
    let mut files = std::collections::BTreeSet::new();
    for line in manifest.lines().skip(1) {
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(fields.len(), 3, "{line}");
        let [_, path, expected] = [fields[0], fields[1], fields[2]];
        let result = Command::new("git").current_dir(root)
            .args(["hash-object", "--no-filters", path]).output().unwrap();
        assert!(result.status.success(), "{path}");
        assert_eq!(String::from_utf8(result.stdout).unwrap().trim(), expected, "{path}");
        assert!(files.insert(path), "duplicate {path}");
    }
    assert_eq!(files.len(), SHARED_UNITS.len() + SHARED_HEADERS.len());
    for unit in SHARED_UNITS {
        assert!(files.contains(format!("tests/library/shared_guests/{unit}.atto").as_str()));
    }
    for name in SHARED_HEADERS {
        assert!(files.contains(format!("library/core/{name}.atto.h").as_str()));
    }
}

#[test]
fn shared_atto_units_execute_through_native_c() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = scratch("shared-guest");
    let runtime = root.join("runtime/atto_rt.c");
    for unit in SHARED_UNITS {
        let source = std::fs::read_to_string(root.join(format!("library/{unit}.atto"))).unwrap();
        let guest = std::fs::read_to_string(root.join(format!("tests/library/shared_guests/{unit}.atto"))).unwrap();
        std::fs::write(dir.0.join("guest.atto"), format!("{source}\n{guest}")).unwrap();
        let emitted = Command::new(env!("CARGO_BIN_EXE_attoc-c"))
            .current_dir(&dir.0).args(["guest.atto", "-o", "guest.c"]).output().unwrap();
        assert!(emitted.status.success(), "{unit}: {}", String::from_utf8_lossy(&emitted.stderr));
        let built = cc(&dir.0, &["-O2", "guest.c", runtime.to_str().unwrap(), "-o", "guest"]);
        assert!(built.status.success(), "{unit}: {}", String::from_utf8_lossy(&built.stderr));
        let run = Command::new(dir.0.join("guest")).output().unwrap();
        assert_eq!((run.status.code(), &run.stderr[..]), (Some(0), &b"RESULT:42\n"[..]), "{unit}");
        assert!(run.stdout.is_empty(), "{unit}");
        println!("C_SHARED_GUEST_PASS {unit}");
    }
}

#[test]
fn shared_core_units_link_with_the_c_header_abi() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = scratch("shared-link");
    let runtime = root.join("runtime/atto_rt.c");
    let client = root.join("tests/library/shared_client.c");
    let mut inputs = vec!["-I.", "-DATTO_RT_NO_MAIN", client.to_str().unwrap(), runtime.to_str().unwrap()];
    let sources: Vec<String> = SHARED_HEADERS.iter().map(|name| format!("{name}.c")).collect();
    for (name, c) in SHARED_HEADERS.iter().zip(&sources) {
        let base = root.join(format!("library/core/{name}.atto"));
        let header = format!("{name}.atto.h");
        std::fs::copy(root.join("library/core").join(&header), dir.0.join(&header)).unwrap();
        let emitted = Command::new(env!("CARGO_BIN_EXE_attoc-c")).current_dir(&dir.0)
            .args(["--emit=c-library", "--unit", &format!("core/{name}"), "--header", &header])
            .arg(&base).args(["-o", c]).output().unwrap();
        assert!(emitted.status.success(), "{name}: {}", String::from_utf8_lossy(&emitted.stderr));
        inputs.push(c);
    }
    inputs.extend(["-o", "client"]);
    let built = cc(&dir.0, &inputs);
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let run = Command::new(dir.0.join("client")).output().unwrap();
    assert_eq!(run.status.code(), Some(0), "{}", String::from_utf8_lossy(&run.stderr));
    assert!(run.stdout.is_empty() && run.stderr.is_empty());
}
