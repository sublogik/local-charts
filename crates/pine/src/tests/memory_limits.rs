//! A script that asks for more memory than there is ends the app, so an array, a matrix and a string
//! stop where TradingView stops them.

use std::collections::HashMap;

use crate::compiler::program::SymbolInfo;
use crate::compiler::{self, NoLibraries};
use crate::fixtures::bars;
use crate::runtime::session::{RunError, Session};
use crate::syntax::token::Limits;

/// The code of the error that ends `body`, if one does.
fn outcome(body: &str) -> Option<String> {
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
    match session.evaluate(&bars(2, 60_000)) {
        Ok(_) => None,
        Err(RunError::Script(error)) => Some(error.code),
        Err(error) => panic!("{error:?}"),
    }
}

#[test]
fn a_collection_or_string_past_its_limit_is_an_error() {
    let elements = "PINE4047";
    let text = "PINE4043";
    for (body, code) in [
        ("a = array.new_float(1000000000)", elements),
        (
            "a = array.new<float>(100000, 0.0)\narray.push(a, 1.0)",
            elements,
        ),
        (
            "a = array.new<int>(100000, 0)\narray.unshift(a, 1)",
            elements,
        ),
        (
            "a = array.new<int>(100000, 0)\narray.insert(a, 5, 1)",
            elements,
        ),
        (
            "a = array.from(1.0)\nfor i = 0 to 30\n    array.concat(a, a)",
            elements,
        ),
        (
            "m = matrix.new<float>(8589934592, 2147483648, 0.0)\nx = matrix.get(m, 0, 0)",
            elements,
        ),
        ("m = matrix.new<float>(100000, 100000, 0.0)", elements),
        ("m = matrix.new<float>(1000000000000, 0)", elements),
        ("m = matrix.new<float>(0, 100001)", elements),
        (
            "m = matrix.new<float>(100000, 0)\nmatrix.add_row(m)",
            elements,
        ),
        (
            "m = matrix.new<float>(1000000000, 0)\na = matrix.mult(m, array.new<float>())",
            elements,
        ),
        (
            "m = matrix.new<float>(0, 0)\nmatrix.reshape(m, 8589934592, 2147483648)",
            "PINE4037",
        ),
        (
            "m = matrix.new<float>(400, 250, 1.0)\nmatrix.add_row(m, 0)",
            elements,
        ),
        (
            "m = matrix.new<float>(400, 250, 1.0)\nmatrix.add_col(m, 0)",
            elements,
        ),
        (
            "m = matrix.new<float>(400, 250, 1.0)\nmatrix.concat(m, m)",
            elements,
        ),
        (
            "m = matrix.new<float>(50, 50, 1.0)\nk = matrix.kron(m, m)",
            elements,
        ),
        (
            "k = matrix.mult(matrix.new<float>(50000, 1, 1.0), matrix.new<float>(1, 50000, 1.0))",
            elements,
        ),
        ("s = str.repeat(\"x\", 1000000000)", text),
        ("s = str.repeat(\"\", 1000000000, \"-\")", text),
        ("s = \"x\"\nfor i = 0 to 29\n    s := s + s", text),
        ("s = \"x\"\nfor i = 0 to 29\n    s += s", text),
        (
            "s = str.repeat(\"x\", 40000)\nt = str.replace_all(s, \"x\", s)",
            text,
        ),
        (
            "a = array.new<string>(20, str.repeat(\"x\", 40000))\nt = array.join(a)",
            text,
        ),
    ] {
        assert_eq!(outcome(body).as_deref(), Some(code), "{body}");
    }
}

#[test]
fn what_is_at_the_limit_is_allowed() {
    for body in [
        "a = array.new_float(100000)\narray.pop(a)\narray.push(a, 1.0)",
        "m = matrix.new<float>(400, 250, 1.0)\nn = matrix.mult(m, 2)",
        "m = matrix.transpose(matrix.new<float>(100000, 0))",
        "s = str.repeat(\"é\", 40959) + \"é\"",
        "s = str.repeat(\"\", 1000000000)",
        "s = str.repeat(\"a\", 3, \"-\")",
        "a = array.new<string>(3, \"b\")\ns = array.join(a, \", \")",
    ] {
        assert_eq!(outcome(body), None, "{body}");
    }
}
