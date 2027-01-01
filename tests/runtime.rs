//! Parts of the C runtime, tested from C.
use std::path::Path;
use std::process::Command;

#[test]
fn the_restart_limit_holds_at_its_exact_boundary() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let exe = std::env::temp_dir().join(format!("attoc-c-restart-limit-{}", std::process::id()));
    let built = Command::new(std::env::var("CC").unwrap_or_else(|_| "cc".into()))
        .args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-I"])
        .arg(root.join("runtime"))
        .arg(root.join("tests/runtime/restart_limit.c"))
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("a C compiler is required");
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let run = Command::new(&exe).output().unwrap();
    let _ = std::fs::remove_file(&exe);
    assert_eq!(String::from_utf8_lossy(&run.stdout), "ok\n", "{}", String::from_utf8_lossy(&run.stderr));
    assert!(run.status.success());
}
