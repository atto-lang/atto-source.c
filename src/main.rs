//! attoc-c: compile one `.atto` file to a C11 translation unit.
//!
//! usage: attoc-c [--select-arms-v1] [--emit=c | --emit=reference-wasm] <input.atto> [-o <output>]
//!
//!        attoc-c --emit=c-library --unit <layer/name> --header <name.atto.h> <input.atto> [-o <output>]
//!
//! `--emit=c-library` compiles a unit without `main`. Its public functions get
//! the C symbols declared in the generated header.
//! `--emit=reference-wasm` writes the shared frontend's guest Wasm for the same
//! source; the parity harness runs it as the reference result.
//! `--pthreads=N` (1 to 256, default 4) is accepted in every form.
use std::io::Write;
use std::process::ExitCode;

#[cfg(feature = "native-session-v1")]
mod native_session;

mod machine_v1;
mod pthreads;

fn library(args: &[String]) -> ExitCode {
    let (unit, header, input, output) = match args {
        [u, unit, h, header, input] if u == "--unit" && h == "--header" => (unit, header, input, None),
        [u, unit, h, header, input, o, output] if u == "--unit" && h == "--header" && o == "-o" => {
            (unit, header, input, Some(output))
        }
        _ => {
            eprintln!("usage: attoc-c --emit=c-library --unit <layer/name> --header <name.atto.h> <input.atto> [-o <output>]");
            return ExitCode::from(2);
        }
    };
    let Ok(source) = std::fs::read_to_string(input) else {
        eprintln!("{input}: cannot read valid UTF-8 source");
        return ExitCode::from(2);
    };
    let c = match atto_c::compile_library(&source, unit, header) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{input}:{e}");
            return ExitCode::from(1);
        }
    };
    let written = match output {
        Some(path) => std::fs::write(path, c),
        None => std::io::stdout().write_all(c.as_bytes()),
    };
    if written.is_err() {
        eprintln!("cannot write output");
        return ExitCode::from(2);
    }
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1).collect();
    if let Err(error) = pthreads::take(&mut args) {
        eprintln!("{error}");
        return ExitCode::from(2);
    }
    let mut args: Vec<String> = args
        .into_iter()
        .map(|arg| arg.into_string().expect("arguments are UTF-8"))
        .collect();
    if args.first().is_some_and(|a| a == "--machine-v1") {
        return machine_v1::run(&args);
    }

    if matches!(args.first().map(String::as_str), Some("--native-session-v1" | "--native-dep-v1")) {
        #[cfg(feature = "native-session-v1")]
        let unit = if args[0] == "--native-dep-v1" {
            native_session::emit_buffer(&args[1..])
        } else {
            native_session::emit(&args[1..])
        };
        #[cfg(feature = "native-session-v1")]
        if let Some(unit) = unit {
            return match std::io::stdout().lock().write_all(unit.as_bytes()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => ExitCode::from(2),
            };
        }
        eprintln!("E_NATIVE_DENIED_OR_INVALID");
        return ExitCode::FAILURE;
    }
    if args.first().map(String::as_str) == Some("--emit=c-library") {
        return library(&args[1..]);
    }
    let select_arms = args.first().is_some_and(|a| a == "--select-arms-v1");
    if select_arms {
        args.remove(0);
    }
    let mut wasm = false;
    if let Some(first) = args.first() {
        match first.as_str() {
            "--emit=c" => {
                args.remove(0);
            }
            "--emit=reference-wasm" => {
                wasm = true;
                args.remove(0);
            }
            "--version" => {
                println!(
                    "attoc-c {} (frontend atto-compiler-browser {})",
                    atto_c::EMITTER_VERSION,
                    atto_c::FRONTEND_VERSION
                );
                return ExitCode::SUCCESS;
            }
            _ => {}
        }
    }
    let (input, output) = match args.as_slice() {
        [input] => (input.as_str(), None),
        [input, flag, output] if flag == "-o" => (input.as_str(), Some(output.as_str())),
        _ => {
            eprintln!("usage: attoc-c [--select-arms-v1] [--emit=c | --emit=reference-wasm] <input.atto> [-o <output>]");
            eprintln!("       attoc-c --emit=c-library --unit <layer/name> --header <name.atto.h> <input.atto> [-o <output>]");
            return ExitCode::from(2);
        }
    };
    let source = match std::fs::read_to_string(input) {
        Ok(s) => s,
        Err(_) => {
            eprintln!("{input}: cannot read valid UTF-8 source");
            return ExitCode::from(2);
        }
    };
    let source = if select_arms {
        match atto_c::lower_select_arms_v1(&source) {
            Ok(lowered) => lowered,
            Err(e) => {
                eprintln!("{input}:{e}");
                return ExitCode::from(1);
            }
        }
    } else {
        source
    };
    let bytes = if wasm {
        atto_c::compile_reference_wasm(&source)
    } else {
        atto_c::compile_to_c(&source).map(String::into_bytes)
    };
    let bytes = match bytes {
        Ok(b) => b,
        Err(e) => {
            eprintln!("{input}:{e}");
            return ExitCode::from(1);
        }
    };
    let written = match output {
        Some(path) => std::fs::write(path, &bytes),
        None => std::io::stdout().write_all(&bytes),
    };
    if written.is_err() {
        eprintln!("cannot write output");
        return ExitCode::from(2);
    }
    ExitCode::SUCCESS
}
