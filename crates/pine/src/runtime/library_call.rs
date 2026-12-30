//! Name resolution for imported libraries, ported from `PineRuntimeSession+Libraries.swift`.
//! A library's code runs in its own scope (the import path): its functions, types, enums and
//! constants shadow nothing of the script's and are visible to it only through the alias and only
//! when exported.
//!
//! The session wires the three entry points in — `scoped_function` into `call` (so `alias.fn()` and
//! `alias.Type.new()` resolve), `type_key` into type resolution, and `library_identifier` into
//! `resolve_identifier` (so `alias.constant` and `alias.Enum.member` resolve). The compiled linkage
//! (`LibraryLinkage`) is already built by `Session::new`.

use super::session::{INTERNAL_PREFIX, Session};
use super::types::{RuntimeContext, RuntimeFunction};
use super::value::{RefKind, RuntimeValue};
use crate::syntax::rename;
use crate::syntax::token::{Diagnostic, DiagnosticCategory, SourceRange};

const SEPARATOR: &str = "::";

pub(crate) fn library_state_key(path: &str, name: &str) -> String {
    format!("{INTERNAL_PREFIX}lib:{path}{SEPARATOR}{name}")
}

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

    /// Whether `name` must not read the script's variables: library code only sees its own locals
    /// (plus locals renamed with `#L<n>_` inside library top-level block expressions and internal
    /// synthetic slots prefixed with `INTERNAL_PREFIX`).
    pub(crate) fn isolated_from_script(&self, name: &str, context: &RuntimeContext) -> bool {
        if context.scope.is_none() || name.starts_with(INTERNAL_PREFIX) {
            return false;
        }
        let root = name.split('.').next().unwrap_or(name);
        if context
            .locals
            .as_ref()
            .is_some_and(|locals| locals.contains(root))
        {
            return false;
        }
        !root.contains("#L")
    }

    /// Resolves `name` to a library top-level declaration `(path, member, requires_export)` if it
    /// refers to one from `context` (either inside the library itself or via an import alias).
    pub(crate) fn library_constant_target(
        &self,
        name: &str,
        context: &RuntimeContext,
    ) -> Option<(String, String, bool)> {
        let written = rename::display_text(name);
        let written = written.as_ref();
        if let Some(scope) = context.scope.as_deref()
            && self.isolated_from_script(name, context)
            && self
                .linkage
                .constants
                .get(scope)
                .is_some_and(|constants| constants.contains_key(written))
        {
            return Some((scope.to_owned(), written.to_owned(), false));
        }
        let (path, member) = self
            .linkage
            .resolve(written, context.scope.as_deref().unwrap_or(""))?;
        if self
            .linkage
            .constants
            .get(&path)
            .is_some_and(|constants| constants.contains_key(&member))
        {
            return Some((path, member, true));
        }
        None
    }

    /// A library's constant, field path on a library constant object, or enum member, by name,
    /// within `path`'s scope.
    pub(crate) fn library_member(
        &mut self,
        name: &str,
        path: &str,
        range: SourceRange,
        context: &mut RuntimeContext,
    ) -> Result<Option<RuntimeValue>, Diagnostic> {
        if let Some(value) = self.library_constant(name, path, range, context)? {
            return Ok(Some(value));
        }
        let Some((head, rest)) = name.split_once('.') else {
            return Ok(None);
        };
        let key = format!("{path}{SEPARATOR}{head}");
        if let Some(members) = self.enums.get(&key) {
            if !members.iter().any(|item| item.name == rest) {
                return Err(Diagnostic::error(
                    "PINE4025",
                    DiagnosticCategory::Runtime,
                    format!("Enum '{head}' has no member '{rest}'."),
                    range,
                ));
            }
            return Ok(Some(RuntimeValue::String(format!("{key}.{rest}"))));
        }
        if let Some(mut value) = self.library_constant(head, path, range, context)?
            && matches!(
                value,
                RuntimeValue::Ref(RefKind::Object, _) | RuntimeValue::Na
            )
        {
            for field in rest.split('.') {
                value = self.read_field(field, value, range)?;
            }
            return Ok(Some(value));
        }
        Ok(None)
    }

    /// Evaluates a library top-level declaration. Purely literal ordinary declarations are cached
    /// at session scope (and also recorded into `expression_values` when read with `[]`); ordinary
    /// series declarations evaluate once per bar per runtime context in `working.expression_values`;
    /// `var`/`varip` declarations live in `working.variables` (plus `intrabar` for `varip`) so they
    /// rewind and GC with the run.
    pub(crate) fn library_constant(
        &mut self,
        name: &str,
        path: &str,
        range: SourceRange,
        context: &mut RuntimeContext,
    ) -> Result<Option<RuntimeValue>, Diagnostic> {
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
        let state_key = library_state_key(path, name);
        let is_stateful = matches!(mode, DeclarationMode::Variable | DeclarationMode::Intrabar);
        if is_stateful {
            if let Some(stored) = self.working.variables.get(&state_key) {
                let value = stored.clone();
                if mode == DeclarationMode::Intrabar {
                    self.intrabar.insert(state_key, value.clone());
                }
                return Ok(Some(value));
            }
        } else if let Some(cached) = self.working.expression_values.get(&state_key) {
            return Ok(Some(cached.clone()));
        }
        let cacheable = !is_stateful && is_static_literal(&expression);
        if cacheable && let Some(cached) = self.library_constants.get(&key) {
            let value = cached.clone();
            if self.reclaim.keeps_history_of(&state_key) {
                self.working
                    .expression_values
                    .insert(state_key, value.clone());
            }
            return Ok(Some(value));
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
        inner.site_prefix = self
            .linkage
            .site_prefixes
            .get(path)
            .copied()
            .unwrap_or(crate::runtime::support::LIBRARY_SITE_PREFIX_BASE);
        let value = self.eval(&expression, &mut inner);
        self.constants_in_progress.remove(&key);
        let value = value?;
        if is_stateful {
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
            if self.reclaim.keeps_history_of(&state_key) {
                self.working
                    .expression_values
                    .insert(state_key, value.clone());
            }
        } else {
            self.working
                .expression_values
                .insert(state_key, value.clone());
        }
        Ok(Some(value))
    }

    /// Whether `written` is an exported name of `path`, or a runtime error.
    pub(crate) fn require_export(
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

    fn lane_f_library_plots(library: &str, body: &str) -> Vec<Vec<Option<f64>>> {
        use local_charts_market_core::Kline;
        let libraries = HashMap::from([(
            "user/my_lib/1".to_owned(),
            format!("//@version=6\nlibrary(\"my_lib\")\n{library}\n"),
        )]);
        let program = compiler::compile(
            &format!("//@version=6\nindicator(\"T\")\nimport user/my_lib/1 as m\n{body}\n"),
            Limits::default(),
            &MapResolver(libraries),
        );
        assert!(program.is_valid(), "{:?}", program.diagnostics);
        let mut session = Session::new(
            program,
            HashMap::new(),
            Limits::default(),
            None,
            SymbolInfo::default(),
            None,
            None,
        );
        let bars: Vec<Kline> = [10.0, 20.0, 30.0]
            .into_iter()
            .enumerate()
            .map(|(i, close)| Kline {
                open_time: i as i64 * 3_600_000,
                close_time: (i as i64 + 1) * 3_600_000 - 1,
                open: close,
                high: close,
                low: close,
                close,
                volume: 1.0,
            })
            .collect();
        session
            .load_history(&bars, None, None)
            .expect("script runs");
        session
            .output()
            .plots
            .iter()
            .map(|plot| plot.values.to_vec())
            .collect()
    }

    #[test]
    fn lane_f_probe_library_globals_do_not_read_the_importers_variables() {
        let plots = lane_f_library_plots(
            "cur_close = close\nvar int counter = 0\nexport get_close() => cur_close\nexport get_counter() => counter",
            "cur_close = -9.0\ncounter = 42\nplot(m.get_close())\nplot(m.get_counter())",
        );
        assert_eq!(
            plots,
            vec![vec![Some(10.0), Some(20.0), Some(30.0)], vec![Some(0.0); 3]]
        );
    }

    #[test]
    fn lane_f_probe_library_series_retains_its_own_history() {
        let plots = lane_f_library_plots(
            "cur_close = close\nexport get_close() => cur_close\nexport prior() => cur_close[1]",
            "plot(m.get_close())\nplot(m.prior())",
        );
        assert_eq!(plots[0], [Some(10.0), Some(20.0), Some(30.0)]);
        assert_eq!(plots[1], [None, Some(10.0), Some(20.0)]);
    }

    #[test]
    fn lane_f_probe_two_reads_of_one_library_declaration_agree() {
        let plots = lane_f_library_plots(
            "running = ta.cum(close)\nexport difference() => running - running",
            "plot(m.difference())",
        );
        assert_eq!(plots[0], [Some(0.0); 3]);
    }

    #[test]
    fn library_history_works_without_current_read_and_for_var_literal_and_na_offset() {
        // prior() without ever calling get_close(): cur_close[1] still records bar 0..N.
        let plots = lane_f_library_plots(
            "cur_close = close\nexport prior() => cur_close[1]",
            "plot(m.prior())",
        );
        assert_eq!(plots[0], [None, Some(10.0), Some(20.0)]);

        // var library global history + static literal history + na offset recording + top-level block local.
        let plots = lane_f_library_plots(
            "var int c = 7\n\
             k = 42.0\n\
             cur = close\n\
             block_val = if close > 0\n\
             \x20   tmp = close * 2\n\
             \x20   tmp\n\
             else\n\
             \x20   0.0\n\
             export prior_var() => c[1]\n\
             export prior_lit() => k[1]\n\
             export prior_dyn(int off) => cur[off]\n\
             export get_block() => block_val",
            "off = bar_index == 0 ? na : 1\n\
             plot(m.prior_var())\n\
             plot(m.prior_lit())\n\
             plot(m.prior_dyn(off))\n\
             plot(m.get_block())",
        );
        assert_eq!(plots[0], [None, Some(7.0), Some(7.0)]);
        assert_eq!(plots[1], [None, Some(42.0), Some(42.0)]);
        assert_eq!(plots[2], [None, Some(10.0), Some(20.0)]);
        assert_eq!(plots[3], [Some(20.0), Some(40.0), Some(60.0)]);
    }

    #[test]
    fn library_series_is_isolated_across_request_security_and_survives_eager_reclaim() {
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
        let libraries = HashMap::from([(
            "user/my_lib/1".to_owned(),
            "//@version=6\nlibrary(\"my_lib\")\n\
             running = ta.cum(close)\n\
             box_arr = array.from(close)\n\
             export run_val() => running\n\
             export prev_arr_first() =>\n\
             \x20   a = box_arr[1]\n\
             \x20   na(a) ? na : array.get(a, 0)\n"
                .to_owned(),
        )]);
        let program = compiler::compile(
            "//@version=6\nindicator(\"T\")\nimport user/my_lib/1 as m\n\
             running = -999.0\n\
             plot(m.run_val())\n\
             plot(request.security(\"OTHER\", \"D\", m.run_val(), lookahead = barmerge.lookahead_on))\n\
             plot(m.prev_arr_first())\n",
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
        session.reclaim.collect_every_time();
        session.load_history(&chart, None, None).expect("runs");
        let out = session.output();
        assert_eq!(
            out.plots[0].values.to_vec(),
            [Some(10.0), Some(30.0), Some(60.0)]
        );
        assert_eq!(
            out.plots[1].values.to_vec(),
            [Some(100.0), Some(100.0), Some(100.0)]
        );
        assert_eq!(out.plots[2].values.to_vec(), [None, Some(10.0), Some(20.0)]);
    }

    #[test]
    fn library_stateful_declaration_uses_one_deterministic_site_prefix_across_callers_and_top_level()
     {
        // Counter-example A: alternating callers f() / g() must share the same library ta.cum state.
        let plots = lane_f_library_plots(
            "running = ta.cum(close)\n\
             export f() => running\n\
             export g() => running",
            "plot(bar_index == 0 ? m.f() : m.g())",
        );
        assert_eq!(plots[0], [Some(10.0), Some(30.0), Some(60.0)]);

        // Counter-example B: a direct top-level read of an exported stateful library constant must
        // not collide with a main-script ta.* call or compound expression at site_prefix == 0.
        let plots = lane_f_library_plots(
            "export running = ta.cum(close * 10)\n\
             export expr_prev = (close * 10 + 0)[1]",
            "main_run = ta.cum(close)\n\
             main_expr = (close + 0)[1]\n\
             plot(main_run)\n\
             plot(m.running)\n\
             plot(main_expr)\n\
             plot(m.expr_prev)",
        );
        assert_eq!(plots[0], [Some(10.0), Some(30.0), Some(60.0)]);
        assert_eq!(plots[1], [Some(100.0), Some(300.0), Some(600.0)]);
        assert_eq!(plots[2], [None, Some(10.0), Some(20.0)]);
        assert_eq!(plots[3], [None, Some(100.0), Some(200.0)]);
    }

    #[test]
    fn library_history_does_not_leak_importer_globals() {
        use crate::runtime::types::{BarFlags, RuntimeContext};
        use crate::syntax::ast::{Expression, Literal};
        use crate::syntax::token::SourceRange;
        use local_charts_market_core::Kline;

        let libraries = HashMap::from([(
            "user/my_lib/1".to_owned(),
            "//@version=6\nlibrary(\"my_lib\")\nexport id(float x) => x\n".to_owned(),
        )]);
        let program = compiler::compile(
            "//@version=6\nindicator(\"T\")\nimport user/my_lib/1 as m\nsecret = close * 5\nplot(secret[1])\nplot(m.id(close))\n",
            Limits::default(),
            &MapResolver(libraries),
        );
        assert!(program.is_valid(), "{:?}", program.diagnostics);
        let mut session = Session::new(
            program,
            HashMap::new(),
            Limits::default(),
            None,
            SymbolInfo::default(),
            None,
            None,
        );
        let bar = |t: i64, close: f64| Kline {
            open_time: t,
            close_time: t + 3_599_999,
            open: close,
            high: close,
            low: close,
            close,
            volume: 1.0,
        };
        let bars = [bar(0, 10.0), bar(3_600_000, 20.0)];
        session.load_history(&bars, None, None).expect("runs");

        // Evaluating `secret[1]` inside library scope must fail with PINE4008 rather than reading
        // the importer's `secret` history (`50.0`).
        let mut ctx = RuntimeContext::new(bars[1].clone(), BarFlags::default());
        ctx.scope = Some("user/my_lib/1".to_owned());
        ctx.locals = Some(Default::default());
        let expr = Expression::History {
            base: Box::new(Expression::Identifier(
                "secret".to_owned(),
                SourceRange::ZERO,
            )),
            offset: Box::new(Expression::Literal(Literal::Int(1), SourceRange::ZERO)),
            range: SourceRange::ZERO,
            site: 999,
        };
        let err = session
            .eval(&expr, &mut ctx)
            .expect_err("library scope must not read importer history");
        assert_eq!(err.code, "PINE4008");

        // Builtin series history (`close[1]`, `close[2]`) still resolves inside library scope
        // (after load_history commits bars 0 and 1, histories["close"] holds [10.0, 20.0]).
        let builtin_expr = Expression::History {
            base: Box::new(Expression::Identifier(
                "close".to_owned(),
                SourceRange::ZERO,
            )),
            offset: Box::new(Expression::Literal(Literal::Int(1), SourceRange::ZERO)),
            range: SourceRange::ZERO,
            site: 1000,
        };
        assert_eq!(
            session.eval(&builtin_expr, &mut ctx).expect("close[1]"),
            RuntimeValue::Float(20.0)
        );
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
        assert_eq!(
            out.plots[0].values.to_vec(),
            [Some(10.0), Some(20.0), Some(30.0)]
        );
        assert_eq!(
            out.plots[1].values.to_vec(),
            [Some(0.0), Some(0.0), Some(0.0)]
        );
        assert_eq!(
            out.plots[2].values.to_vec(),
            [Some(1.0), Some(1.0), Some(1.0)]
        );
        assert_eq!(
            out.plots[3].values.to_vec(),
            [Some(1.0), Some(1.0), Some(1.0)]
        );

        session.reset(None);
        let next = [bar(0, hour - 1, 99.0), bar(hour, 2 * hour - 1, 88.0)];
        session
            .load_history(&next, None, None)
            .expect("reset clears library cache");
        assert_eq!(
            session.output().plots[0].values.to_vec(),
            [Some(99.0), Some(88.0)]
        );
    }
}
