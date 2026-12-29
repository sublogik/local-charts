//! Named arguments mean the same in whatever order they are written.

use std::collections::HashMap;

use crate::compiler::program::SymbolInfo;
use crate::compiler::{self, NoLibraries};
use crate::fixtures::bars;
use crate::runtime::session::Session;
use crate::runtime::value::RuntimeValue;
use crate::syntax::token::Limits;

fn values(body: &str, names: &[&str]) -> Vec<Option<RuntimeValue>> {
    let source = format!("//@version=6\nindicator(\"T\")\n{body}\nplot(close)");
    let program = compiler::compile(&source, Limits::default(), &NoLibraries);
    assert!(program.is_valid(), "{source}\n{:?}", program.diagnostics);
    let mut session = Session::new(
        program,
        HashMap::new(),
        Limits::default(),
        None,
        SymbolInfo::default(),
        None,
        None,
    );
    session.evaluate(&bars(2, 60_000)).unwrap();
    let held = &session.working.variables;
    names.iter().map(|name| held.get(*name).cloned()).collect()
}

#[test]
fn named_arguments_in_another_order_give_what_they_give_in_place() {
    for (named, in_place) in [
        (
            "color.new(transp = 50, color = color.red)",
            "color.new(color.red, 50)",
        ),
        (
            "color.rgb(blue = 255, green = 10, red = 0)",
            "color.rgb(0, 10, 255)",
        ),
        (
            "color.rgb(1, transp = 40, blue = 3, green = 2)",
            "color.rgb(1, 2, 3, 40)",
        ),
        (
            "nz(replacement = 7.0, source = close[5])",
            "nz(close[5], 7.0)",
        ),
        ("nz(replacement = 0.0, source = close)", "nz(close, 0.0)"),
        (
            "math.round(precision = 2, number = 3.14159)",
            "math.round(3.14159, 2)",
        ),
        ("math.pow(exponent = 2, base = 3)", "math.pow(3, 2)"),
        (
            "str.tostring(format = \"#.##\", value = 1.2345)",
            "str.tostring(1.2345, \"#.##\")",
        ),
        (
            "str.contains(str = \"b\", source = \"abc\")",
            "str.contains(\"abc\", \"b\")",
        ),
        (
            "str.replace(replacement = \"X\", target = \"a\", source = \"abc\")",
            "str.replace(\"abc\", \"a\", \"X\")",
        ),
        (
            "str.substring(end_pos = 3, begin_pos = 1, source = \"hello\")",
            "str.substring(\"hello\", 1, 3)",
        ),
        // Inside another call, and inside a function.
        (
            "math.pow(exponent = math.round(precision = 0, number = 2.4), base = 3)",
            "math.pow(3, math.round(2.4, 0))",
        ),
    ] {
        let body = format!("f() => {named}\na = {named}\nb = {in_place}\nc = f()");
        let values = values(&body, &["a", "b", "c"]);
        assert!(values[1].is_some(), "{in_place}");
        assert_eq!(values[0], values[1], "{named}");
        assert_eq!(values[2], values[1], "{named} in a function");
    }
}

#[test]
fn a_scripts_own_function_keeps_its_own_parameters() {
    let body = "nz(float replacement, float source) => replacement * 10 + source\n\
                a = nz(replacement = 1.0, source = 2.0)";
    assert_eq!(values(body, &["a"]), [Some(RuntimeValue::Float(12.0))]);
}

#[test]
fn the_default_of_a_colour_input_reads_its_names_too() {
    let source = "//@version=6\nindicator(\"T\")\n\
                  a = input.color(color.rgb(blue = 255, green = 0, red = 1))\n\
                  b = input.color(color.rgb(1, 0, 255))\nplot(close)";
    let program = compiler::compile(source, Limits::default(), &NoLibraries);
    assert!(program.is_valid(), "{:?}", program.diagnostics);
    let inputs = &program.input_schema.inputs;
    assert_eq!(inputs[0].default_value, inputs[1].default_value);
}
