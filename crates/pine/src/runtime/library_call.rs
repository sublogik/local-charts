//! Name resolution for imported libraries, ported from `PineRuntimeSession+Libraries.swift`.
//! A library's code runs in its own scope (the import path): its functions, types, enums and
//! constants shadow nothing of the script's and are visible to it only through the alias and only
//! when exported.
//!
//! The session wires the three entry points in — `scoped_function` into `call` (so `alias.fn()` and
//! `alias.Type.new()` resolve), `type_key` into type resolution, and `library_identifier` into
//! `resolve_identifier` (so `alias.constant` and `alias.Enum.member` resolve). The compiled linkage
//! (`LibraryLinkage`) is already built by `Session::new`.

use super::session::Session;
use super::types::{RuntimeContext, RuntimeFunction};
use super::value::RuntimeValue;
use crate::syntax::token::{Diagnostic, DiagnosticCategory, SourceRange};

const SEPARATOR: &str = "::";

impl Session {
    /// The user function `name` names from where the code is running: the running library's own,
    /// the script's own, or `alias.name` of an imported library.
    pub(crate) fn scoped_function(
        &self,
        name: &str,
        range: SourceRange,
        context: &RuntimeContext,
    ) -> Result<Option<RuntimeFunction>, Diagnostic> {
        Ok(self
            .scoped_function_key(name, range, context)?
            .and_then(|key| self.functions.get(&key).cloned()))
    }

    /// The registry key of the function `name` refers to from the running code, if it is one.
    pub(crate) fn scoped_function_key(
        &self,
        name: &str,
        range: SourceRange,
        context: &RuntimeContext,
    ) -> Result<Option<String>, Diagnostic> {
        if let Some(scope) = &context.scope {
            let own = format!("{scope}{SEPARATOR}{name}");
            if self.functions.contains_key(&own) {
                return Ok(Some(own));
            }
        } else if self.functions.contains_key(name) {
            return Ok(Some(name.to_owned()));
        }
        let Some((path, member)) = self
            .linkage
            .resolve(name, context.scope.as_deref().unwrap_or(""))
        else {
            return Ok(None);
        };
        let key = format!("{path}{SEPARATOR}{member}");
        if !self.functions.contains_key(&key) {
            return Ok(None);
        }
        self.require_export(&member, &path, name, range)?;
        Ok(Some(key))
    }

    /// The registry key of the type `name` refers to from the running code, if it is one.
    pub(crate) fn type_key(
        &self,
        name: &str,
        range: SourceRange,
        context: &RuntimeContext,
    ) -> Result<Option<String>, Diagnostic> {
        if let Some(scope) = &context.scope {
            let own = format!("{scope}{SEPARATOR}{name}");
            if self.types.contains_key(&own) {
                return Ok(Some(own));
            }
        } else if self.types.contains_key(name) {
            return Ok(Some(name.to_owned()));
        }
        let Some((path, member)) = self
            .linkage
            .resolve(name, context.scope.as_deref().unwrap_or(""))
        else {
            return Ok(None);
        };
        let key = format!("{path}{SEPARATOR}{member}");
        if !self.types.contains_key(&key) {
            return Ok(None);
        }
        self.require_export(&member, &path, name, range)?;
        Ok(Some(key))
    }

    /// A constant or enum member a library defines, read from inside it or through an import alias.
    /// None when `name` is neither, so the ordinary lookup carries on.
    pub(crate) fn library_identifier(
        &mut self,
        name: &str,
        range: SourceRange,
        context: &mut RuntimeContext,
    ) -> Result<Option<RuntimeValue>, Diagnostic> {
        if let Some(scope) = context.scope.clone()
            && self.isolated_from_script(name, context)
            && let Some(value) = self.library_member(name, &scope, range, context)?
        {
            return Ok(Some(value));
        }
        let Some((path, member)) = self
            .linkage
            .resolve(name, context.scope.as_deref().unwrap_or(""))
        else {
            return Ok(None);
        };
        let Some(value) = self.library_member(&member, &path, range, context)? else {
            return Ok(None);
        };
        let root = member.split('.').next().unwrap_or(&member);
        self.require_export(root, &path, name, range)?;
        Ok(Some(value))
    }

    /// Whether `name` must not read the script's variables: library code only sees its own locals.
    fn isolated_from_script(&self, name: &str, context: &RuntimeContext) -> bool {
        if context.scope.is_none() {
            return false;
        }
        let root = name.split('.').next().unwrap_or(name);
        !context
            .locals
            .as_ref()
            .is_some_and(|locals| locals.contains(root))
    }

    /// A library's constant or enum member, by name, within `path`'s scope.
    fn library_member(
        &mut self,
        name: &str,
        path: &str,
        range: SourceRange,
        context: &mut RuntimeContext,
    ) -> Result<Option<RuntimeValue>, Diagnostic> {
        if let Some(value) = self.library_constant(name, path, range, context)? {
            return Ok(Some(value));
        }
        let Some((enum_name, member)) = name.split_once('.') else {
            return Ok(None);
        };
        let key = format!("{path}{SEPARATOR}{enum_name}");
        let Some(members) = self.enums.get(&key) else {
            return Ok(None);
        };
        if !members.iter().any(|item| item.name == member) {
            return Err(Diagnostic::error(
                "PINE4025",
                DiagnosticCategory::Runtime,
                format!("Enum '{enum_name}' has no member '{member}'."),
                range,
            ));
        }
        Ok(Some(RuntimeValue::String(format!("{key}.{member}"))))
    }

    /// Evaluates a library top-level declaration. Only purely literal ordinary declarations are
    /// cached at session scope; series expressions evaluate per call in library scope so they see
    /// the active bar and request context, and `var`/`varip` declarations live in `working.variables`
    /// (plus `intrabar` for `varip`) so they rewind and GC with the run.
    fn library_constant(
        &mut self,
        name: &str,
        path: &str,
        range: SourceRange,
        context: &mut RuntimeContext,
    ) -> Result<Option<RuntimeValue>, Diagnostic> {
        use crate::runtime::session::INTERNAL_PREFIX;
        use crate::syntax::ast::DeclarationMode;

        let Some((mode, expression)) = self
            .linkage
            .constants
            .get(path)
            .and_then(|constants| constants.get(name))
            .cloned()
        else {
            return Ok(None);
        };
        let key = format!("{path}{SEPARATOR}{name}");
        let is_stateful = matches!(mode, DeclarationMode::Variable | DeclarationMode::Intrabar);
        let state_key = is_stateful.then(|| format!("{INTERNAL_PREFIX}lib:{key}"));
        if let Some(state_key) = &state_key
            && let Some(stored) = self.working.variables.get(state_key)
        {
            let value = stored.clone();
            if mode == DeclarationMode::Intrabar {
                self.intrabar.insert(state_key.clone(), value.clone());
            }
            return Ok(Some(value));
        }
        let cacheable = !is_stateful && is_static_literal(&expression);
        if cacheable && let Some(cached) = self.library_constants.get(&key) {
            return Ok(Some(cached.clone()));
        }
        if !self.constants_in_progress.insert(key.clone()) {
            return Err(Diagnostic::error(
                "PINE4032",
                DiagnosticCategory::Runtime,
                format!("Library constant '{name}' is defined in terms of itself."),
                range,
            ));
        }
        let mut inner = context.clone();
        inner.scope = Some(path.to_owned());
        inner.locals = Some(Default::default());
        inner.history_locals = None;
        let value = self.eval(&expression, &mut inner);
        self.constants_in_progress.remove(&key);
        let value = value?;
        if let Some(state_key) = state_key {
            self.working
                .variables
                .insert(state_key.clone(), value.clone());
            if mode == DeclarationMode::Intrabar {
                self.intrabar.insert(state_key, value.clone());
            }
            return Ok(Some(value));
        }
        if cacheable && !value.holds_reference() {
            self.library_constants.insert(key, value.clone());
        }
        Ok(Some(value))
    }

    /// Whether `written` is an exported name of `path`, or a runtime error.
    fn require_export(
        &self,
        member: &str,
        path: &str,
        written: &str,
        range: SourceRange,
    ) -> Result<(), Diagnostic> {
        if self
            .linkage
            .exports
            .get(path)
            .is_some_and(|exports| exports.contains(member))
        {
            Ok(())
        } else {
            Err(Diagnostic::error(
                "PINE4031",
                DiagnosticCategory::Runtime,
                format!("'{written}' is not exported by the library."),
                range,
            ))
        }
    }
}

fn is_static_literal(expression: &crate::syntax::ast::Expression) -> bool {
    use crate::syntax::ast::Expression;
    match expression {
        Expression::Literal(..) => true,
        Expression::Unary { operand, .. } => is_static_literal(operand),
        Expression::Binary { lhs, rhs, .. } => is_static_literal(lhs) && is_static_literal(rhs),
        Expression::Tuple(items, _) => items.iter().all(is_static_literal),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::program::SymbolInfo;
    use crate::compiler::{self, NoLibraries};
    use crate::syntax::token::Limits;
    use std::collections::HashMap;

    struct MapResolver(HashMap<String, String>);

    impl compiler::LibraryResolver for MapResolver {
        fn source_for_library(&self, path: &str) -> Option<String> {
            self.0.get(path).cloned()
        }
    }

    #[test]
    fn an_import_resolves_and_compiles_the_library() {
        let mut libraries = HashMap::new();
        libraries.insert(
            "user/Math/1".to_owned(),
            "//@version=6\nlibrary(\"Math\")\nexport double(float x) => x * 2\n".to_owned(),
        );
        let resolver = MapResolver(libraries);
        let program = compiler::compile(
            "//@version=6\nindicator(\"T\")\nimport user/Math/1 as m\ny = m.double(21)",
            Limits::default(),
            &resolver,
        );
        assert!(
            program
                .diagnostics
                .iter()
                .all(|d| d.severity != crate::DiagnosticSeverity::Error)
        );
        assert_eq!(program.imports.len(), 1);
        assert_eq!(program.imports[0].alias, "m");
        assert!(program.imports[0].library.is_some());
        // The compiled library registers its exported function under the scoped key.
        let session = Session::new(
            program,
            HashMap::new(),
            Limits::default(),
            None,
            SymbolInfo::default(),
            None,
            None,
        );
        assert!(session.functions.contains_key("user/Math/1::double"));
    }

    #[test]
    fn a_missing_library_is_pine3040() {
        let program = compiler::compile(
            "//@version=6\nindicator(\"T\")\nimport user/Nope/1",
            Limits::default(),
            &NoLibraries,
        );
        assert!(program.diagnostics.iter().any(|d| d.code == "PINE3040"));
    }

    #[test]
    fn library_declarations_track_bars_requests_resets_and_var() {
        use crate::runtime::support::{SecurityDataProvider, SecurityKey};
        use local_charts_market_core::Kline;

        struct DailyProvider(Vec<Kline>);
        impl SecurityDataProvider for DailyProvider {
            fn candles(&self, key: &SecurityKey) -> Option<Vec<Kline>> {
                (key.interval == 86_400.0).then(|| self.0.clone())
            }
        }

        let bar = |open_time: i64, close_time: i64, close: f64| Kline {
            open_time,
            close_time,
            open: close,
            high: close,
            low: close,
            close,
            volume: 1.0,
        };
        let mut libraries = HashMap::new();
        libraries.insert(
            "user/my_lib/1".to_owned(),
            "//@version=6\nlibrary(\"my_lib\")\n\
             cur_close = close\n\
             cur_tf = timeframe.period\n\
             var int counter = 0\n\
             export get_close() => cur_close\n\
             export get_tf() => cur_tf\n\
             export get_counter() => counter\n"
                .to_owned(),
        );
        let program = compiler::compile(
            "//@version=6\nindicator(\"T\")\nimport user/my_lib/1 as m\n\
             plot(m.get_close())\n\
             plot(m.get_counter())\n\
             plot(m.get_tf() == \"60\" ? 1.0 : 0.0)\n\
             plot(request.security(syminfo.tickerid, \"D\", m.get_tf() == \"1D\" ? 1.0 : 0.0, lookahead = barmerge.lookahead_on))\n",
            Limits::default(),
            &MapResolver(libraries),
        );
        assert!(program.is_valid(), "{:?}", program.diagnostics);

        let hour = 3_600_000;
        let chart = [
            bar(0, hour - 1, 10.0),
            bar(hour, 2 * hour - 1, 20.0),
            bar(2 * hour, 3 * hour - 1, 30.0),
        ];
        let daily = vec![bar(0, 86_400_000 - 1, 100.0)];
        let mut session = Session::new(
            program,
            HashMap::new(),
            Limits::default(),
            None,
            SymbolInfo::default(),
            Some(Box::new(DailyProvider(daily))),
            None,
        );
        session
            .load_history(&chart, None, None)
            .expect("library var and series declarations run");
        let out = session.output();
        assert_eq!(out.plots[0].values, [Some(10.0), Some(20.0), Some(30.0)]);
        assert_eq!(out.plots[1].values, [Some(0.0), Some(0.0), Some(0.0)]);
        assert_eq!(out.plots[2].values, [Some(1.0), Some(1.0), Some(1.0)]);
        assert_eq!(out.plots[3].values, [Some(1.0), Some(1.0), Some(1.0)]);

        session.reset(None);
        let next = [bar(0, hour - 1, 99.0), bar(hour, 2 * hour - 1, 88.0)];
        session
            .load_history(&next, None, None)
            .expect("reset clears library cache");
        assert_eq!(session.output().plots[0].values, [Some(99.0), Some(88.0)]);
    }
}
