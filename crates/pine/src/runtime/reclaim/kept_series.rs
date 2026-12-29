//! Which series a run has to keep a value per bar of.
//!
//! A chart keeps a history per variable of every script for as long as it is open, and most are
//! never looked back into. What can be is read off the program as the session runs it (its locals
//! renamed, its calls bound, its libraries with it), so the answer holds for every bar, every tick
//! and every value of the inputs. Of the series `Session::commit_histories` records, these are read:
//!
//! - `name[n]`, whatever `n` is, anywhere in the script or a library it imports: in a function or
//!   method, a branch, a loop, a default value or an argument (`HistoryReads`, which also says how
//!   far back);
//! - the script's variables a `request.*` expression reads. A bar its call was skipped on is
//!   replayed later with the variables as they stood on that bar (`Session::variables_as_of`), so
//!   every name the expression, its slice (`security_slice`) or a function either may call mentions
//!   is kept, and so is what a source input is set to (`KeptSeries::read_sources`);
//! - the bars themselves, by a `ta.*` variable that catches up on the bars it was not read on
//!   (`ta.vwap`, `ta.obv`: `extra::Fold`);
//! - the last `close` and `time` and every `time`, by the engine: the true range, `session.*`, and
//!   drawings placed by time. Both are always kept.
//!
//! `ta.*` calls keep their arguments in states of their own (`ta::State`), `expression[n]` and a
//! function's `local[n]` keep series of their own, and what a script draws, trades and logs is
//! stored as output: none of it is read from here. A debugging session shows any variable on any
//! earlier bar and keeps everything.
//!
//! A name is matched wherever it is written, not by what it is bound to there, so a doubtful series
//! is kept. Should a read slip through all the same, it is not answered with `na`: the run fails
//! with [`missed`] and starts again with every series kept (`Session::load_history`,
//! `Session::execute_after`).

use std::collections::HashMap;

use super::history_reads::HistoryReads;
use crate::builtins::ta::extra;
use crate::check::builtin_overloads;
use crate::compiler::program::{CompiledProgram, InputValue};
use crate::compiler::symbol_catalog;
use crate::runtime::fast_hash::{FastMap, FastSet};
use crate::runtime::security_slice::Slices;
use crate::syntax::ast::{Expression, Statement};
use crate::syntax::rename;
use crate::syntax::traversal::{blocks_within, children, expressions, nested_blocks};
use crate::{Diagnostic, DiagnosticCategory, SourceRange};

pub(super) struct KeptSeries {
    /// The names a request's expression may read off the script's variables.
    requested: FastSet<String>,
    /// The builtin variables' names the script or a library declares anew. The history under such
    /// a name is the builtin's, also for a request that reads the variable's.
    redeclared: FastSet<String>,
    /// Whether a `ta.*` variable the program names is folded from the bars.
    folds_bars: bool,
    /// Whether the program asks for another series at all.
    requests: bool,
    /// The series the source inputs are set to: names a request may read that the program need not
    /// hold. Kept apart, as the inputs of a session can change.
    sources: FastSet<String>,
}

impl KeptSeries {
    /// Of `program` and its libraries; `slices` are the statements its requests run.
    pub(super) fn of(program: &CompiledProgram, slices: &Slices) -> Self {
        let mut sources = Vec::new();
        sources_of(program, &mut sources);

        let mut everything = Mentions::default();
        let mut functions: FastMap<&str, Vec<&Statement>> = FastMap::default();
        let mut redeclared = FastSet::default();
        for statements in &sources {
            everything.statements(statements);
            named_functions(statements, &mut functions);
            redeclared_builtins(statements, &mut redeclared);
        }
        let folds_bars = everything.names.iter().any(|name| folds(name));

        let mut requested = Mentions::default();
        for argument in &everything.request_arguments {
            requested.expression(argument);
        }
        if !everything.request_arguments.is_empty() {
            for slice in slices.values() {
                requested.statements(slice);
            }
            // A library's constants and a type's defaults are worked out where they are first read.
            for statements in &sources[1..] {
                for statement in *statements {
                    if matches!(statement, Statement::Declaration { .. }) {
                        requested.statement(statement);
                    }
                }
            }
            for statement in sources.iter().copied().flatten() {
                if matches!(statement, Statement::TypeDeclaration { .. }) {
                    requested.statement(statement);
                }
            }
            requested.follow_calls(&functions);
        }
        Self {
            requested: requested.names,
            redeclared,
            folds_bars,
            requests: !everything.request_arguments.is_empty(),
            sources: FastSet::default(),
        }
    }

    /// Takes the source inputs among `inputs` for what the session now runs with.
    pub(super) fn read_sources(&mut self, inputs: &HashMap<String, InputValue>) {
        let mut chosen = Mentions::default();
        for input in inputs.values() {
            if let InputValue::Source(name) = input {
                chosen.name(name);
            }
        }
        self.sources = chosen.names;
    }

    /// Whether a request may read the script's variable `name` as of a bar it skipped.
    fn is_requested(&self, name: &str) -> bool {
        self.requested.contains(name) || (self.requests && self.sources.contains(name))
    }

    /// Whether anything reads back the variable `name` of the script.
    pub(super) fn variable(&self, reads: &HistoryReads, name: &str) -> bool {
        reads.depth(name).is_some() || self.is_requested(name)
    }

    /// Whether anything reads back `name`, a series the engine records on every bar.
    pub(super) fn market_series(&self, reads: &HistoryReads, name: &str) -> bool {
        match name {
            "close" | "time" => return true,
            "open" | "high" | "low" | "volume" if self.folds_bars() => return true,
            _ => {}
        }
        reads.depth(name).is_some() || (self.redeclared.contains(name) && self.is_requested(name))
    }

    #[cfg(test)]
    pub(super) fn names(&self) -> impl Iterator<Item = &String> {
        self.requested.iter().chain(&self.sources)
    }

    #[cfg(test)]
    pub(super) fn forget(&mut self, name: &str) {
        self.requested.remove(name);
        self.sources.remove(name);
        self.folds_bars &= !folds(name);
    }

    /// Whether the bars can be folded into a `ta.*` variable from their histories.
    pub(super) fn folds_bars(&self) -> bool {
        self.folds_bars || self.sources.iter().any(|name| folds(name))
    }
}

/// Whether `name` is a `ta.*` variable worked out from the bars before.
fn folds(name: &str) -> bool {
    extra::variable(rename::display_text(name).as_ref())
        .is_some_and(|variable| variable.reads_earlier_bars())
}

/// The error of a run that read a series it had not kept.
pub(crate) fn missed(range: SourceRange) -> Diagnostic {
    Diagnostic::error(
        "PINE8009",
        DiagnosticCategory::Resource,
        "The script read a series whose history was not kept.",
        range,
    )
}

/// The statements of `program`, then those of the libraries it imports, however deep.
fn sources_of<'a>(program: &'a CompiledProgram, sources: &mut Vec<&'a [Statement]>) {
    sources.push(&program.statements);
    for library in program.imports.iter().filter_map(|i| i.library.as_deref()) {
        sources_of(library, sources);
    }
}

/// Every function and method of `statements` by name, overloads and all.
fn named_functions<'a>(
    statements: &'a [Statement],
    found: &mut FastMap<&'a str, Vec<&'a Statement>>,
) {
    for statement in statements {
        if let Statement::Function { name, .. } = statement {
            found.entry(name).or_default().push(statement);
        }
    }
}

fn redeclared_builtins(statements: &[Statement], found: &mut FastSet<String>) {
    let mut note = |name: &str| {
        if symbol_catalog::is_variable(name) {
            found.insert(name.to_owned());
        }
    };
    for statement in statements {
        match statement {
            Statement::Declaration { name, .. } => note(name),
            Statement::TupleDeclaration { names, .. } => names.iter().for_each(|name| note(name)),
            Statement::ForRange { variable, .. } => note(variable),
            Statement::ForIn { index, value, .. } => {
                index.iter().for_each(|name| note(name));
                note(value);
            }
            Statement::Function { parameters, .. } => {
                parameters.iter().for_each(|p| note(&p.slot));
            }
            _ => {}
        }
    }
    for block in statements.iter().flat_map(blocks_within) {
        redeclared_builtins(block, found);
    }
}

/// The names some code mentions.
#[derive(Default)]
struct Mentions<'a> {
    /// Variables read or assigned: a dotted path as it is written, and its head.
    names: FastSet<String>,
    /// The functions and methods called, without the namespace, library or object before the dot.
    calls: FastSet<&'a str>,
    /// What the `request.*` calls are given.
    request_arguments: Vec<&'a Expression>,
}

impl<'a> Mentions<'a> {
    fn statements(&mut self, statements: &'a [Statement]) {
        for statement in statements {
            self.statement(statement);
        }
    }

    fn statement(&mut self, statement: &'a Statement) {
        match statement {
            Statement::Assignment { name, .. } => self.name(name),
            Statement::Function { parameters, .. } => {
                for default in parameters.iter().filter_map(|p| p.default_value.as_ref()) {
                    self.expression(default);
                }
            }
            _ => {}
        }
        for expression in expressions(statement) {
            self.expression(expression);
        }
        for block in nested_blocks(statement) {
            self.statements(block);
        }
    }

    fn expression(&mut self, expression: &'a Expression) {
        match expression {
            Expression::Identifier(name, _) => self.name(name),
            Expression::Call {
                name, arguments, ..
            } => {
                let written = builtin_overloads::split(name).0;
                // `levels.push(x)` reads `levels`.
                if let Some((receiver, _)) = written.rsplit_once('.') {
                    self.name(receiver);
                }
                self.call(written);
                if written.starts_with("request.") {
                    self.request_arguments
                        .extend(arguments.iter().map(|argument| &argument.value));
                }
            }
            Expression::MethodCall { name, .. } => self.call(name),
            Expression::Statement(statement, _) => self.statement(statement),
            _ => {}
        }
        for child in children(expression) {
            self.expression(child);
        }
    }

    fn name(&mut self, name: &str) {
        if let Some((head, _)) = name.split_once('.')
            && !self.names.contains(head)
        {
            self.names.insert(head.to_owned());
        }
        if !self.names.contains(name) {
            self.names.insert(name.to_owned());
        }
    }

    fn call(&mut self, name: &'a str) {
        let name = builtin_overloads::split(name).0;
        self.calls.insert(name.rsplit('.').next().unwrap_or(name));
    }

    /// Adds what the functions called mention, and those they call. Any function of a name called
    /// counts, whichever overload, method or library it is.
    fn follow_calls(&mut self, functions: &FastMap<&'a str, Vec<&'a Statement>>) {
        let mut followed: FastSet<&str> = FastSet::default();
        loop {
            let pending: Vec<&'a str> = self
                .calls
                .iter()
                .copied()
                .filter(|name| !followed.contains(name))
                .collect();
            if pending.is_empty() {
                return;
            }
            for name in pending {
                followed.insert(name);
                for function in functions.get(name).into_iter().flatten() {
                    self.statement(function);
                }
            }
        }
    }
}
