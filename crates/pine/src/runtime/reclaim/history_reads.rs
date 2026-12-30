//! How far back a program can read each series, which is how far back `reclaim` has to keep what a
//! history entry names. Read off the syntax, so it holds for every bar of every run: an offset that
//! is not written as a number reaches all the way back.

use crate::compiler::program::CompiledProgram;
use crate::runtime::fast_hash::FastMap;
use crate::runtime::session::INTERNAL_PREFIX;
use crate::syntax::ast::{Expression, Statement};
use crate::syntax::traversal::{children, expressions, nested_blocks};

/// The depth of a series that can be read any number of bars back.
const ALL: usize = usize::MAX;

#[derive(Default)]
pub(super) struct HistoryReads {
    /// For each name read as `name[n]`, the largest `n`.
    names: FastMap<String, usize>,
    /// For each dotted name `prefix.member[n]`, the largest `n` by `member` suffix (for library
    /// constants read via an import alias `m.const[n]`).
    dotted_members: FastMap<String, usize>,
    /// For each `expression[n]` whose base is not a plain name, by where it is written: the
    /// largest `n`.
    written: FastMap<usize, usize>,
    /// The same by history key, which holds a call site too and so is only known once the
    /// expression has run (`name_expression`).
    computed: FastMap<String, usize>,
}

impl HistoryReads {
    /// Of `program` and the libraries it imports.
    pub(super) fn of(program: &CompiledProgram) -> Self {
        let mut reads = Self::default();
        reads.program(program);
        reads
    }

    /// Tells that the history `key` is of the `expression[n]` written at `offset`.
    pub(super) fn name_expression(&mut self, key: &str, offset: usize) {
        if !self.computed.contains_key(key) {
            let depth = self.written.get(&offset).copied().unwrap_or(ALL);
            self.computed.insert(key.to_owned(), depth);
        }
    }

    /// How many bars back the history kept under `key` can be read; None when it never is.
    pub(super) fn depth(&self, key: &str) -> Option<usize> {
        if let Some(rest) = key.strip_prefix(INTERNAL_PREFIX) {
            if let Some(lib) = rest.strip_prefix("lib:") {
                let name = lib.rsplit_once("::").map_or(lib, |(_, name)| name);
                return match (self.names.get(name), self.dotted_members.get(name)) {
                    (Some(&a), Some(&b)) => Some(a.max(b)),
                    (Some(&a), None) | (None, Some(&a)) => Some(a),
                    (None, None) => None,
                };
            }
            return self.computed.get(key).copied();
        }
        // A function's local keeps a series per call site: `fn:<site>:<name>`.
        let name = key
            .strip_prefix("fn:")
            .and_then(|rest| rest.split_once(':'))
            .map_or(key, |(_, local)| local);
        self.names.get(name).copied()
    }

    #[cfg(test)]
    pub(super) fn names(&self) -> impl Iterator<Item = &String> {
        self.names.keys()
    }

    #[cfg(test)]
    pub(super) fn forget(&mut self, name: &str) {
        self.names.remove(name);
    }

    fn program(&mut self, program: &CompiledProgram) {
        self.statements(&program.statements);
        for import in &program.imports {
            if let Some(library) = &import.library {
                self.program(library);
            }
        }
    }

    fn statements(&mut self, statements: &[Statement]) {
        for statement in statements {
            if let Statement::Function { parameters, .. } = statement {
                for default in parameters.iter().filter_map(|p| p.default_value.as_ref()) {
                    self.expression(default);
                }
            }
            for expression in expressions(statement) {
                self.expression(expression);
            }
            for block in nested_blocks(statement) {
                self.statements(block);
            }
        }
    }

    fn expression(&mut self, expression: &Expression) {
        match expression {
            Expression::History {
                base, offset, site, ..
            } => {
                let depth = match offset.as_ref() {
                    Expression::Literal(value, _) => value
                        .history_bars()
                        .and_then(|bars| usize::try_from(bars).ok())
                        .unwrap_or(ALL),
                    _ => ALL,
                };
                match base.as_ref() {
                    Expression::Identifier(name, _) => self.read(name, depth),
                    // Two sources (a script and a library) can write one at the same offset.
                    _ => {
                        let known = self.written.entry(*site).or_default();
                        *known = (*known).max(depth);
                    }
                }
            }
            Expression::Statement(statement, _) => {
                self.statements(std::slice::from_ref(statement.as_ref()));
            }
            _ => {}
        }
        for child in children(expression) {
            self.expression(child);
        }
    }

    fn read(&mut self, name: &str, depth: usize) {
        match self.names.get_mut(name) {
            Some(known) => *known = (*known).max(depth),
            None => {
                self.names.insert(name.to_owned(), depth);
            }
        }
        if let Some((_, member)) = name.rsplit_once('.') {
            match self.dotted_members.get_mut(member) {
                Some(known) => *known = (*known).max(depth),
                None => {
                    self.dotted_members.insert(member.to_owned(), depth);
                }
            }
        }
    }
}
