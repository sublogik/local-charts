//! Named arguments mean the same in whatever order they are written.

use std::collections::HashMap;

use crate::compiler::program::SymbolInfo;
use crate::compiler::{self, NoLibraries, signatures};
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
    session.evaluate(&bars(40, 60_000)).unwrap();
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
            "fixnan(ta.pivothigh(open, 2, rightbars = 1))",
            "fixnan(ta.pivothigh(open, 2, 1))",
        ),
        (
            "fixnan(ta.pivotlow(open, leftbars = 2, rightbars = 1))",
            "fixnan(ta.pivotlow(open, 2, 1))",
        ),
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

/// The parameters after the first may be left out, and one named for a later place is not taken for
/// the one that is missing.
#[test]
fn a_named_argument_does_not_stand_in_for_one_left_out() {
    let band =
        "a = ta.vwap(close, stdev_mult = 1.5)\nb = ta.vwap(stdev_mult = 1.5, source = close)";
    let values = values(band, &["a", "b"]);
    assert!(values[0].is_some());
    assert_eq!(values[0], values[1]);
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

/// Every function whose parameters have names: written by name back to front, a call gives what it
/// gives in place.
#[test]
fn every_builtin_takes_its_named_arguments_in_any_order() {
    let value = |function: &str, parameter: &str| -> Option<&'static str> {
        Some(match (function, parameter) {
            ("ta.pivot_point_levels", "type") => "\"Traditional\"",
            ("ta.vwap", "anchor") => "bar_index % 5 == 0",
            ("str.format_time", "format") => "\"yyyy-MM\"",
            ("str.tostring", "value") | ("nz" | "math.round" | "math.sum", _)
                if parameter == "value" || parameter == "number" || parameter == "source" =>
            {
                "close * 1.2345"
            }
            ("str.tostring", "format") => "\"#.##\"",
            ("color.from_gradient", "value") => "3.0",
            ("ticker.new", "prefix") => "\"BINANCE\"",
            ("ticker.new", "ticker") => "\"BTCUSDT\"",
            ("ticker.inherit", "from_tickerid") => "syminfo.tickerid",
            (
                "str.replace" | "str.replace_all" | "str.substring" | "str.contains" | "str.pos",
                "source",
            ) => "\"abcabc\"",
            ("ta.alma", "offset") => "0.85",
            ("ta.alma", "sigma") => "6.0",
            ("ta.alma", "floor") => "true",
            ("ta.kc" | "ta.kcw", "useTrueRange") => "false",
            ("ta.valuewhen", "condition") => "close > open",
            ("ta.percentile_nearest_rank" | "ta.percentile_linear_interpolation", "percentage") => {
                "40"
            }
            ("time" | "time_close", "timeframe") => "\"60\"",
            ("time" | "time_close", "session") => "\"0000-1200\"",
            ("str.startswith" | "str.endswith" | "str.match" | "str.repeat", "source") => "\"bab\"",
            ("str.match", "regex") => "\"a.\"",
            ("timestamp", "year") => "2024",
            ("array.new" | "matrix.new", "initial_value") => "9",
            (_, "month" | "rows" | "size" | "repeat") => "3",
            (_, "day" | "columns" | "short_length") => "4",
            (_, "hour" | "long_length") => "7",
            (_, "minute") => "8",
            (_, "second") => "9",
            (_, "string") => "\"a,b,c\"",
            (_, "separator") => "\",\"",
            (_, "str" | "target") => "\"b\"",
            (_, "replacement") if function.starts_with("str.") => "\"XY\"",
            (_, "replacement") => "7.0",
            (_, "source" | "series" | "source1") => "close",
            (_, "source2") => "open",
            (_, "length" | "leftbars" | "precision" | "exponent" | "end_pos") => "2",
            (_, "rightbars" | "offset" | "occurrence" | "begin_pos") => "1",
            (_, "mult" | "stdev_mult" | "factor") => "1.5",
            (_, "fastlen" | "adxSmoothing" | "atrPeriod") => "3",
            (_, "slowlen" | "diLength") => "6",
            (_, "siglen") => "4",
            (_, "start" | "inc") => "0.02",
            (_, "max") => "0.2",
            (_, "developing") => "true",
            (_, "base") => "3",
            (_, "color" | "bottom_color") => "color.red",
            (_, "top_color") => "color.blue",
            (_, "bottom_value") => "0.0",
            (_, "top_value") => "9.0",
            (_, "transp") => "40",
            (_, "red") => "1",
            (_, "green") => "2",
            (_, "blue") => "3",
            (_, "time") => "time",
            (_, "timezone") => "\"UTC\"",
            (_, "symbol" | "tickerid") => "\"NASDAQ:AAPL\"",
            (_, "session") => "session.extended",
            (_, "adjustment") => "adjustment.dividends",
            _ => return None,
        })
    };
    // Those the table of signatures does not have.
    let others: &[(&str, &[&str])] = &[
        ("ta.mfi", &["series", "length"]),
        ("ta.cmo", &["series", "length"]),
        ("ta.cog", &["source", "length"]),
        ("ta.dev", &["source", "length"]),
        ("ta.mode", &["source", "length"]),
        ("ta.range", &["source", "length"]),
        ("ta.vwma", &["source", "length"]),
        ("ta.highestbars", &["source", "length"]),
        ("ta.lowestbars", &["source", "length"]),
        ("ta.percentrank", &["source", "length"]),
        (
            "ta.percentile_nearest_rank",
            &["source", "length", "percentage"],
        ),
        (
            "ta.percentile_linear_interpolation",
            &["source", "length", "percentage"],
        ),
        ("ta.valuewhen", &["condition", "source", "occurrence"]),
        ("ta.alma", &["series", "length", "offset", "sigma", "floor"]),
        ("ta.tsi", &["source", "short_length", "long_length"]),
        ("ta.bbw", &["series", "length", "mult"]),
        ("ta.kcw", &["series", "length", "mult", "useTrueRange"]),
        ("ta.kc", &["series", "length", "mult", "useTrueRange"]),
        ("str.startswith", &["source", "str"]),
        ("str.endswith", &["source", "str"]),
        ("str.match", &["source", "regex"]),
        ("str.repeat", &["source", "repeat", "separator"]),
        ("time", &["timeframe", "session", "timezone"]),
        ("time_close", &["timeframe", "session", "timezone"]),
        ("hour", &["time", "timezone"]),
        ("dayofweek", &["time", "timezone"]),
        (
            "timestamp",
            &["year", "month", "day", "hour", "minute", "second"],
        ),
        ("array.new", &["size", "initial_value"]),
        ("matrix.new", &["rows", "columns", "initial_value"]),
    ];
    let tabled = signatures::tabled_names()
        .filter_map(|function| Some((function, signatures::parameters(function)?)));
    let mut checked = 0;
    for (function, parameters) in tabled.chain(
        others
            .iter()
            .map(|(function, parameters)| (*function, parameters.to_vec())),
    ) {
        let known: Vec<_> = parameters
            .iter()
            .map_while(|parameter| Some((*parameter, value(function, parameter)?)))
            .collect();
        if known.len() < 2 {
            continue;
        }
        checked += 1;
        let result = match function {
            "ta.bb" | "ta.macd" | "ta.dmi" | "ta.kc" => "[p, q, r]",
            "ta.supertrend" => "[p, q]",
            _ => "p",
        };
        let written = match function {
            "array.new" | "matrix.new" => format!("{function}<int>"),
            _ => function.to_owned(),
        };
        // The text says what a collection holds.
        let texts = ["p", "q", "r"].map(|name| match result.contains(name) {
            true if function == "array.new" => format!("str.tostring({name})"),
            true if function == "matrix.new" => {
                format!("str.format(\"{{0}} {{1}}\", {name}.rows(), {name}.columns())")
            }
            true if result.len() == 1 => format!("str.tostring({name}[0])"),
            true => format!("str.tostring({name})"),
            false => "\"\"".to_owned(),
        });
        let run = |arguments: Vec<String>| {
            let body = format!(
                "{result} = {written}({})\ns = {}\nvar n = \"\"\nn += s",
                arguments.join(", "),
                texts.join(" + \" \" + "),
            );
            values(&body, &["n"])
        };
        let in_place = run(known.iter().map(|(_, value)| (*value).to_owned()).collect());
        let named = known
            .iter()
            .map(|(name, value)| format!("{name} = {value}"));
        assert!(in_place[0].is_some(), "{function}");
        assert_eq!(
            run(named.clone().collect()),
            in_place,
            "{function}, by name"
        );
        assert_eq!(
            run(named.rev().collect()),
            in_place,
            "{function}, back to front"
        );
    }
    assert!(checked > 60, "{checked}");
}
