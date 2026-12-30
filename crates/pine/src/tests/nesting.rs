//! How deep a script may nest. Reading, checking, running and dropping a script all follow its nesting
//! on the stack, and a stack that ends takes the whole app with it: at every start, when the script is
//! saved in the library.

use std::collections::HashMap;

use crate::compiler::program::{CompiledProgram, SymbolInfo};
use crate::compiler::{self, NoLibraries};
use crate::fixtures::bars;
use crate::runtime::session::{RunError, Session};
use crate::syntax::token::Limits;
use crate::{Diagnostic, SourceRange};

/// Scripts that nest `depth` deep, each in its own way.
fn nested(depth: usize) -> Vec<(&'static str, String)> {
    let mut blocks = String::new();
    for level in 0..depth {
        blocks += &format!("{}if close > 0\n", "    ".repeat(level));
    }
    blocks += &format!("{}x := 1\n", "    ".repeat(depth));
    let wrap = |open: &str, close: &str| {
        format!("x := {}close{}\n", open.repeat(depth), close.repeat(depth))
    };
    vec![
        ("parentheses", wrap("(", ")")),
        ("minus", wrap("-", "")),
        ("not", format!("y = {}true\n", "not ".repeat(depth))),
        ("calls", wrap("math.abs(", ")")),
        ("history", wrap("", "[1]")),
        (
            "indexes",
            format!(
                "x := {}close{}\n",
                "close[".repeat(depth),
                "]".repeat(depth)
            ),
        ),
        (
            "call chain",
            format!("x := math.abs(close){}\n", ".abs()".repeat(depth)),
        ),
        (
            "blocks for values",
            format!(
                "x := {}\n",
                (0..depth)
                    .map(|level| format!("if true\n{}", "    ".repeat(level + 1)))
                    .collect::<String>()
                    + "1"
            ),
        ),
        ("sum", format!("x := {}close\n", "close + ".repeat(depth))),
        (
            "ternary",
            format!("x := {}close\n", "close > 0 ? 1 : ".repeat(depth)),
        ),
        ("ternary inside", wrap("close > 0 ? ", " : 1")),
        (
            "else if",
            format!(
                "if close < 0\n    x := 1\n{}",
                "else if close < 0\n    x := 2\n".repeat(depth)
            ),
        ),
        ("blocks", blocks),
    ]
    .into_iter()
    .map(|(name, body)| {
        (
            name,
            format!("//@version=6\nindicator(\"T\")\nx = 0.0\n{body}plot(x)\n"),
        )
    })
    .collect()
}

fn compile_and_run(source: &str) -> CompiledProgram {
    let program = compiler::compile(source, Limits::default(), &NoLibraries);
    if program.is_valid() {
        let mut session = Session::new(
            program.clone(),
            HashMap::new(),
            Limits::default(),
            None,
            SymbolInfo::default(),
            None,
            None,
        );
        let _ = session.evaluate(&bars(3, 60_000));
    }
    program
}

/// Functions that each call the one before from inside `depth` nested levels.
fn chained(functions: usize, depth: usize) -> Vec<(&'static str, String)> {
    let blocks = |inner: &str| {
        let ifs: String = (1..=depth)
            .map(|level| format!("\n{}if x > 0", "    ".repeat(level)))
            .collect();
        format!("{ifs}\n{}{inner}", "    ".repeat(depth + 1))
    };
    [
        ("calls", "nz(", ")"),
        ("method calls", "", ".id()"),
        ("parentheses", "(", ")"),
        ("minus", "-", ""),
        ("sum", "1 + ", ""),
        ("ternary", "x < 0 ? 1 : ", ""),
        ("text", "str.length(str.tostring(", "))"),
        ("collections", "array.max(array.from(1.0, ", "))"),
        ("requests", "request.security(syminfo.tickerid, \"\", ", ")"),
        ("blocks", "", ""),
    ]
    .into_iter()
    .map(|(name, open, close)| {
        let wrap = |inner: String| match name {
            "blocks" => blocks(&inner),
            // Requests have a limit of their own on how deep they nest.
            "requests" => format!(
                "{open}{}{inner}{}{close}",
                "nz(".repeat(depth),
                ")".repeat(depth)
            ),
            _ => format!("{}{inner}{}", open.repeat(depth), close.repeat(depth)),
        };
        let mut source =
            "//@version=6\nindicator(\"T\")\nmethod id(float x) => x\nf0(float x) => x\n"
                .to_owned();
        for function in 1..functions {
            let body = wrap(format!("f{}(x)", function - 1));
            source += &format!("f{function}(float x) => {body}\n");
        }
        source += &format!("plot(f{}(close))\n", functions - 1);
        (name, source)
    })
    .collect()
}

/// How a script ends on a stack of `megabytes`: with the error that stopped it, if one did.
fn end_on(megabytes: usize, source: String) -> Option<Diagnostic> {
    std::thread::Builder::new()
        .stack_size(megabytes << 20)
        .spawn(move || {
            let program = compiler::compile(&source, Limits::default(), &NoLibraries);
            if let Some(error) = program.diagnostics.first() {
                return Some(error.clone());
            }
            let mut session = Session::new(
                program,
                HashMap::new(),
                Limits::default(),
                None,
                SymbolInfo::default(),
                None,
                None,
            );
            match session.load_history(&bars(3, 60_000), None, None) {
                Err(RunError::Script(error)) => Some(error),
                _ => None,
            }
        })
        .unwrap()
        .join()
        .unwrap()
}

#[test]
fn functions_that_nest_deeply_and_call_each_other_stop_with_an_error() {
    // What an unoptimized build takes for the same is several times as much.
    let stacks = if cfg!(debug_assertions) {
        [8, 16]
    } else {
        [1, 2]
    };
    let mut refused = 0;
    for megabytes in stacks {
        for functions in [5, 10, 30, 50, 62] {
            for depth in [0, 1, 3, 5, 10, 20, 40, 70, 90] {
                for (name, source) in chained(functions, depth) {
                    let error = end_on(megabytes, source);
                    let case = format!(
                        "{name}: {functions} functions, {depth} deep, {megabytes} MB: {error:?}"
                    );
                    let is_request = name == "requests";
                    // Two calls a level.
                    let levels = depth
                        * if matches!(name, "text" | "collections") {
                            2
                        } else {
                            1
                        };
                    match &error {
                        None => {}
                        Some(error) if error.code == "PINE8005" => {
                            assert!(!error.range.start.eq(&SourceRange::ZERO.start), "{case}");
                            refused += 1;
                        }
                        Some(error) => {
                            assert!(is_request || error.code.starts_with("PINE800"), "{case}");
                        }
                    }
                    // These ran on 2 MB before the running chain was measured. The app's threads
                    // have more.
                    let ran = [(62, 3), (30, 5), (10, 20), (5, 40)];
                    if megabytes > stacks[0]
                        && !is_request
                        && ran.iter().any(|(f, d)| functions <= *f && levels <= *d)
                    {
                        assert!(error.is_none(), "{case}");
                    }
                }
            }
        }
    }
    assert!(refused > 0);
}

/// Compiles and runs on a stack as large as an unoptimized build needs for what the limit allows,
/// or as large as the main thread's in a release build.
fn on_a_small_stack(source: String) -> CompiledProgram {
    let megabytes = if cfg!(debug_assertions) { 8 } else { 1 };
    std::thread::Builder::new()
        .stack_size(megabytes << 20)
        .spawn(move || compile_and_run(&source))
        .unwrap()
        .join()
        .unwrap()
}

#[test]
fn a_script_nested_past_the_limit_is_an_error_and_not_a_crash() {
    for depth in [100, 120, 150, 180, 200, 250, 300, 400, 600, 1_300, 12_000] {
        for (name, source) in nested(depth) {
            // Indented further, the lines alone are past the limit on a script's length.
            if name.starts_with("blocks") && depth > 400 {
                continue;
            }
            let program = on_a_small_stack(source);
            let codes: Vec<_> = program
                .diagnostics
                .iter()
                .map(|d| d.code.as_str())
                .collect();
            if depth > 600 || depth == 400 && name.starts_with("blocks") {
                assert_eq!(codes.last(), Some(&"PINE8003"), "{name}, {depth} deep");
            }
        }
    }
    // Long chains within one another: each is short enough, all of them are not.
    let mut chain = "close".to_owned();
    for _ in 0..40 {
        chain = format!("({chain}{})", " + close".repeat(250));
    }
    let program = on_a_small_stack(format!("//@version=6\nindicator(\"T\")\nplot({chain})\n"));
    assert_eq!(program.diagnostics[0].code, "PINE8003");
}

/// As deep as the main thread's 1 MB let a release build compile before there was a limit, on the
/// stack the app gives its threads now.
#[test]
fn what_once_fit_the_main_thread_still_runs() {
    let megabytes = if cfg!(debug_assertions) { 16 } else { 4 };
    let once = [
        ("parentheses", 317),
        ("minus", 339),
        ("not", 339),
        ("calls", 264),
        ("history", 1_188),
        ("indexes", 339),
        ("blocks for values", 240),
        ("sum", 1_188),
        ("ternary", 261),
        ("ternary inside", 261),
        ("else if", 695),
        ("blocks", 240),
    ];
    for (name, depth) in once {
        let (_, source) = nested(depth)
            .into_iter()
            .find(|(kind, _)| *kind == name)
            .unwrap();
        let error = end_on(megabytes, source);
        assert!(error.is_none(), "{name}, {depth} deep: {error:?}");
    }
}

#[test]
fn what_a_person_would_write_is_not_nested_too_deeply() {
    let most = [
        ("sum", 550),
        ("history", 550),
        ("else if", 380),
        ("parentheses", 280),
        ("ternary", 190),
        ("ternary inside", 190),
        ("calls", 130),
        ("blocks", 110),
    ];
    for (name, depth) in most {
        let scripts = nested(depth);
        let (_, source) = scripts.into_iter().find(|(kind, _)| *kind == name).unwrap();
        let program = on_a_small_stack(source);
        assert!(program.is_valid(), "{name}: {:?}", program.diagnostics);
    }
}
