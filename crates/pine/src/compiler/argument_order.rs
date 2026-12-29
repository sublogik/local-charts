//! Named arguments may be written in any order. The functions here read theirs by position, so their
//! calls are put in the order of the parameters once, before anything looks at them.

use crate::syntax::ast::{Argument, Expression, Statement};
use crate::syntax::traversal;

fn parameters(function: &str) -> Option<&'static [&'static str]> {
    Some(match function {
        "nz" => &["source", "replacement"],
        "math.pow" => &["base", "exponent"],
        "math.round" => &["number", "precision"],
        "color.new" => &["color", "transp"],
        "color.rgb" => &["red", "green", "blue", "transp"],
        "str.tostring" => &["value", "format"],
        "str.contains" | "str.startswith" | "str.endswith" | "str.pos" => &["source", "str"],
        "str.replace" => &["source", "target", "replacement", "occurrence"],
        "str.replace_all" => &["source", "target", "replacement"],
        "str.substring" => &["source", "begin_pos", "end_pos"],
        "str.match" => &["source", "regex"],
        "str.split" => &["string", "separator"],
        "str.repeat" => &["source", "repeat", "separator"],
        _ => return None,
    })
}

/// Orders the arguments of every call to a builtin in `statements`. A script's own function of the
/// same name has another one by now (`check::builtin_overloads`).
pub fn settle(statements: &mut [Statement]) {
    traversal::for_each_expression_mut(statements, &mut settle_call);
    // A parameter's default is no statement's own expression.
    traversal::for_each_statement_mut(statements, &mut |statement| {
        if let Statement::Function { parameters, .. } = statement {
            for default in parameters
                .iter_mut()
                .filter_map(|parameter| parameter.default_value.as_mut())
            {
                traversal::walk_expression_mut(default, &mut settle_call);
            }
        }
    });
}

pub fn settle_call(expression: &mut Expression) {
    if let Expression::Call {
        name, arguments, ..
    } = expression
        && arguments.iter().any(|argument| argument.name.is_some())
        && let Some(parameters) = parameters(name)
        && let Some(places) = places(arguments, parameters)
    {
        let mut placed: Vec<_> = places.into_iter().zip(arguments.drain(..)).collect();
        placed.sort_by_key(|(place, _)| *place);
        arguments.extend(placed.into_iter().map(|(_, argument)| argument));
    }
}

/// The parameter each argument is for. `None` where the call is not as it should be, which is said
/// elsewhere, or leaves out a parameter before one it gives.
fn places(arguments: &[Argument], parameters: &[&str]) -> Option<Vec<usize>> {
    let mut named = false;
    let mut taken = vec![false; parameters.len()];
    let mut places = Vec::with_capacity(arguments.len());
    for (index, argument) in arguments.iter().enumerate() {
        let place = match &argument.name {
            Some(name) => {
                named = true;
                parameters.iter().position(|parameter| parameter == name)?
            }
            None if named => return None,
            None => index,
        };
        if std::mem::replace(taken.get_mut(place)?, true) {
            return None;
        }
        places.push(place);
    }
    taken[..arguments.len()]
        .iter()
        .all(|taken| *taken)
        .then_some(places)
}
