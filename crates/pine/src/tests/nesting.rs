//! How deep a script may nest. Reading, checking, running and dropping a script all follow its nesting
//! on the stack, and a stack that ends takes the whole app with it: at every start, when the script is
//! saved in the library.

use std::collections::HashMap;

use crate::compiler::program::{CompiledProgram, SymbolInfo};
use crate::compiler::{self, NoLibraries};
use crate::fixtures::bars;
use crate::runtime::session::Session;
use crate::syntax::token::Limits;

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
