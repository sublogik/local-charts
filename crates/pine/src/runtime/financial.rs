//! Point-in-time company data for one chart. A host can attach an immutable,
//! in-memory snapshot. Evaluating Pine never fetches a symbol or opens a file.

use super::session::Session;
use super::types::RuntimeContext;
use super::value::RuntimeValue;
use crate::syntax::ast::Argument;
use crate::syntax::token::Diagnostic;
use local_charts_bars::{session_choice, synthetic::ticker};
use std::sync::Arc;

/// Fiscal periods, not calendar periods or a conversion from the chart interval.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Period {
    Quarter,
    HalfYear,
    Year,
    Trailing,
}

impl Period {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "FQ" => Some(Self::Quarter),
            "FH" => Some(Self::HalfYear),
            "FY" => Some(Self::Year),
            "TTM" => Some(Self::Trailing),
            _ => None,
        }
    }
}

/// The instant a report became public and the fiscal period it describes.
/// A revision has a new release time for an existing period.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Publication {
    pub public_ms: i64,
    pub start_ms: i64,
    pub end_ms: i64,
    pub value: f64,
}

/// One metric and period, ordered by availability. A correction to an older
/// quarter can never replace a newer quarter already on the tape.
#[derive(Debug, Default)]
pub struct Series(Vec<Publication>);

impl Series {
    pub fn new(mut items: Vec<Publication>) -> Self {
        items.retain(|r| r.value.is_finite() && r.start_ms <= r.end_ms && r.end_ms <= r.public_ms);
        items.sort_by_key(|r| (r.public_ms, r.end_ms));
        let mut newest = i64::MIN;
        items.retain(|r| {
            if r.end_ms < newest {
                return false;
            }
            newest = r.end_ms;
            true
        });
        Self(items)
    }

    pub fn as_of(&self, ms: i64) -> Option<Publication> {
        let n = self.0.partition_point(|point| point.public_ms <= ms);
        n.checked_sub(1).map(|index| self.0[index])
    }
}

/// Backed only by the host's snapshot. Implementations may lazily index a
/// metric's local data once. They must never perform I/O for these lookups.
pub trait Company: std::fmt::Debug + Send + Sync {
    fn series(&self, id: &str, period: Period, currency: &str) -> Option<&Series>;
    fn industry(&self, _as_of_ms: i64) -> Option<&str> {
        None
    }
    /// The inputs are ordinary shares on a common basis throughout this span.
    fn comparable(&self, _from_ms: i64, _through_ms: i64) -> bool {
        false
    }
}

#[derive(Clone, Debug, Default)]
pub struct Financials(Option<Arc<dyn Company>>);

impl Financials {
    pub fn new(company: impl Company + 'static) -> Self {
        Self(Some(Arc::new(company)))
    }
}

#[derive(Clone, Copy)]
struct Reading<'a> {
    company: &'a dyn Company,
    currency: &'a str,
    as_of: i64,
    previous: Option<i64>,
}

impl Reading<'_> {
    fn latest(self, id: &str, period: Period) -> Option<Publication> {
        self.company
            .series(id, period, self.currency)?
            .as_of(self.as_of)
    }

    fn figure(self, id: &str, period: Period, gaps: bool, price: Option<f64>) -> Option<f64> {
        let value = match id {
            "PRICE_EARNINGS_RATIO" | "PRICE_TO_EARNINGS" | "PE_RATIO"
                if period == Period::Trailing =>
            {
                let earnings = self.latest("EARNINGS_PER_SHARE_DILUTED", period)?;
                self.multiple(price?, earnings, None)?
            }
            "PRICE_SALES_RATIO" | "PRICE_TO_SALES" | "PS_RATIO" if period == Period::Trailing => {
                let revenue = self.latest("TOTAL_REVENUE", period)?;
                let shares = self.latest("TOTAL_SHARES_OUTSTANDING", Period::Quarter)?;
                if shares.end_ms != revenue.end_ms || shares.value <= 0.0 {
                    return None;
                }
                self.multiple(price?, revenue, Some(shares))?
            }
            "PRICE_BOOK_RATIO" | "PRICE_TO_BOOK" | "PB_RATIO" if period == Period::Quarter => {
                let book = self.latest("BOOK_VALUE_PER_SHARE", period)?;
                self.multiple(price?, book, None)?
            }
            _ => self.latest(id, period)?,
        };
        if gaps
            && self
                .previous
                .is_some_and(|previous| value.public_ms <= previous)
        {
            return None;
        }
        value.value.is_finite().then_some(value.value)
    }

    fn multiple(
        self,
        price: f64,
        denominator: Publication,
        shares: Option<Publication>,
    ) -> Option<Publication> {
        if !(denominator.value > 0. && price > 0.)
            || !self.company.comparable(denominator.start_ms, self.as_of)
        {
            return None;
        }
        Some(Publication {
            value: price * shares.map_or(1., |s| s.value) / denominator.value,
            public_ms: shares.map_or(denominator.public_ms, |s| {
                s.public_ms.max(denominator.public_ms)
            }),
            ..denominator
        })
    }
}

fn standard(symbol: &str) -> &str {
    session_choice::split(ticker::split(symbol).0).0
}

impl Session {
    /// History uses the bar open, including synthetic and replayed bars. A live
    /// candle can see filings available by its delayed market clock. A nested
    /// request has its own symbol and clock, so never reuse the chart identity.
    fn company<'a>(&'a self, context: &RuntimeContext, currency: &'a str) -> Option<Reading<'a>> {
        if self.chart_bar_seconds.is_some() || self.symbol.kind != "stock" {
            return None;
        }
        let company = self.security_data.as_ref()?.financials()?.0.as_deref()?;
        let as_of = if context.flags.is_realtime && self.symbol.chart.is_standard() {
            let current = self
                .now_ms
                .map(|ms| self.symbol.data_time_ms(ms))
                .unwrap_or(context.time);
            current.min(self.bar_end(&context.bar).saturating_sub(1))
        } else {
            context.time
        };
        Some(Reading {
            company,
            currency,
            as_of,
            previous: self.last_committed_open_time.map(|ms| self.bar_opens(ms)),
        })
    }

    pub(crate) fn company_variable(
        &self,
        name: &str,
        context: &RuntimeContext,
    ) -> Option<RuntimeValue> {
        let view = self.company(context, &self.symbol.currency)?;
        match name {
            "syminfo.shares_outstanding_total" => {
                let shares = view.latest("TOTAL_SHARES_OUTSTANDING", Period::Quarter)?;
                (shares.value > 0.).then_some(RuntimeValue::Float(shares.value))
            }
            "syminfo.industry" => Some(RuntimeValue::String(
                view.company.industry(view.as_of)?.to_owned(),
            )),
            _ => None,
        }
    }

    pub(crate) fn request_financial(
        &mut self,
        arguments: &[Argument],
        context: &mut RuntimeContext,
    ) -> Result<RuntimeValue, Diagnostic> {
        // Evaluate arguments exactly once, in source order, including named and
        // optional arguments. Unmapped fields, symbols or currencies yield na.
        let mut args = [const { RuntimeValue::Na }; 6];
        let mut position = 0;
        let mut valid = true;
        const NAMES: [&str; 6] = [
            "symbol",
            "financial_id",
            "period",
            "gaps",
            "ignore_invalid_symbol",
            "currency",
        ];
        for arg in arguments {
            let index = match arg.name.as_deref() {
                Some(name) => NAMES.iter().position(|n| *n == name),
                None => {
                    position += 1;
                    Some(position - 1)
                }
            };
            let value = self.eval(&arg.value, context)?;
            if let Some(dest) = index.and_then(|index| args.get_mut(index)) {
                *dest = value;
            } else {
                valid = false;
            }
        }
        let read = || {
            if !valid {
                return None;
            }
            let symbol = args[0].text_value()?;
            if !symbol.is_empty()
                && !symbol.eq_ignore_ascii_case(&self.symbol.ticker)
                && !standard(symbol).eq_ignore_ascii_case(standard(&self.symbol.ticker_id))
            {
                return None;
            }
            let id = args[1].text_value()?;
            let period = Period::parse(args[2].text_value()?)?;
            let gaps = args[3].text_value() == Some("barmerge.gaps_on");
            let currency: &str = match args[5].text_value() {
                None | Some("" | "NONE" | "currency.NONE") => &self.symbol.currency,
                Some(value) => value.strip_prefix("currency.").unwrap_or(value),
            };
            let raw_price = (self.symbol.chart.is_standard() && currency == self.symbol.currency)
                .then_some(context.bar.close);
            self.company(context, currency)?
                .figure(id, period, gaps, raw_price)
        };
        Ok(read().map_or(RuntimeValue::Na, RuntimeValue::Float))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::{NoLibraries, program::SymbolInfo};
    use crate::runtime::execution::ExecutionController;
    use crate::runtime::support::{SecurityDataProvider, SecurityKey};
    use crate::syntax::token::Limits;
    use local_charts_market_core::{Kline, Timeframe};

    const T: i64 = 1_704_067_200_000;
    const M: i64 = 60_000;

    fn item(ms: i64, end: i64, value: f64) -> Publication {
        Publication {
            public_ms: T + ms,
            start_ms: T - 20 * M,
            end_ms: T + end,
            value,
        }
    }

    #[test]
    fn a_late_restatement_never_rewinds_the_latest_fiscal_period() {
        let series = Series::new(vec![
            item(5 * M, -M, 80.),
            item(M, -2 * M, 20.),
            item(2 * M, -2 * M, 24.),
            item(6 * M, -2 * M, 35.),
            item(5 * M, -2 * M, 32.),
            item(8 * M, -M, f64::NAN),
            item(8 * M, 10 * M, 99.),
        ]);
        assert_eq!(series.as_of(T + M - 1), None);
        assert_eq!(series.as_of(T + M).unwrap().value, 20.);
        assert_eq!(series.as_of(T + 2 * M).unwrap().value, 24.);
        assert_eq!(series.as_of(T + 5 * M).unwrap().value, 80.);
        assert_eq!(series.as_of(T + 10 * M).unwrap().value, 80.);
    }

    struct Feed(Financials);

    impl SecurityDataProvider for Feed {
        fn candles(&self, _: &SecurityKey) -> Option<Vec<Kline>> {
            panic!("financial requests must not fetch candles")
        }

        fn financials(&self) -> Option<&Financials> {
            Some(&self.0)
        }
    }

    #[derive(Debug)]
    struct Sample {
        income: Series,
        shares: Series,
        compatible: bool,
    }

    impl Company for Sample {
        fn series(&self, id: &str, period: Period, currency: &str) -> Option<&Series> {
            match (id, period) {
                ("TOTAL_REVENUE", Period::Trailing) if currency == "USD" => Some(&self.income),
                ("EARNINGS_PER_SHARE_DILUTED", Period::Trailing) if currency == "USD" => {
                    Some(&self.income)
                }
                ("BOOK_VALUE_PER_SHARE", Period::Quarter) if currency == "USD" => {
                    Some(&self.income)
                }
                ("TOTAL_SHARES_OUTSTANDING", Period::Quarter) => Some(&self.shares),
                _ => None,
            }
        }

        fn industry(&self, as_of: i64) -> Option<&str> {
            (as_of >= T + 3 * M).then_some("Machinery")
        }

        fn comparable(&self, _: i64, _: i64) -> bool {
            self.compatible
        }
    }

    fn sample() -> Sample {
        Sample {
            income: Series::new(vec![item(M + 1, -2 * M, 20.), item(4 * M, -2 * M, 25.)]),
            shares: Series::new(vec![item(M, -2 * M, 10.)]),
            compatible: true,
        }
    }

    fn chart(body: &str, kind: &str, data: Financials) -> ExecutionController {
        chart_with_delay(body, kind, data, 0)
    }

    fn chart_with_delay(
        body: &str,
        kind: &str,
        data: Financials,
        data_delay_ms: i64,
    ) -> ExecutionController {
        let source = format!("//@version=6\nindicator(\"Company\")\n{body}");
        let symbol = SymbolInfo {
            ticker: "TKR".into(),
            ticker_id: "SYNTH:TKR".into(),
            kind: kind.into(),
            data_delay_ms,
            ..Default::default()
        };
        ExecutionController::new(
            &source,
            Default::default(),
            symbol,
            None,
            Limits::default(),
            &NoLibraries,
            Some(Box::new(Feed(data))),
            None,
        )
        .expect("compiles")
        .with_timeframe(Timeframe::MINUTE_1)
    }

    fn candles() -> Vec<Kline> {
        (0..6)
            .map(|i| Kline {
                open_time: T + i * M,
                close_time: T + (i + 1) * M - 1,
                open: 100.,
                high: 100.,
                low: 100.,
                close: 100.,
                volume: 1.,
            })
            .collect()
    }

    #[test]
    fn a_live_candle_waits_for_publication_on_its_own_market_clock() {
        let mut chart = chart_with_delay(
            r#"plot(request.financial(syminfo.tickerid,"TOTAL_REVENUE","TTM"))"#,
            "stock",
            Financials::new(sample()),
            M,
        );
        let mut bars = candles();
        let early = chart.update(&bars[..2], None, T + 2 * M);
        assert!(early.error.is_none(), "{:?}", early.error);
        assert_eq!(early.output.plots[0].values.iter().next_back(), Some(None));
        bars[1].volume += 1.;
        let timely = chart.update(&bars[..2], None, T + 2 * M + 1);
        assert_eq!(
            timely.output.plots[0].values.iter().next_back(),
            Some(Some(20.))
        );
    }

    #[test]
    fn published_values_reach_a_script_only_when_available_and_gaps_are_sparse() {
        let body = r#"r = request.financial(syminfo.tickerid, "TOTAL_REVENUE", "TTM")
plot(r)
plot(request.financial(period = "TTM", symbol = syminfo.ticker, financial_id = "TOTAL_REVENUE", currency = "USD", gaps = barmerge.gaps_on))
plot(syminfo.shares_outstanding_total)
plot(syminfo.industry == "Machinery" ? 1 : 0)
plot(r[1])"#;
        let program = crate::compiler::compile(
            &format!("//@version=6\nindicator(\"Company\")\n{body}"),
            Limits::default(),
            &NoLibraries,
        );
        assert_eq!(
            program
                .diagnostics
                .iter()
                .filter(|d| d.code == "PINE7001")
                .count(),
            1
        );
        assert!(
            program
                .diagnostics
                .iter()
                .all(|d| d.code != "PINE7005" && d.code != "PINE7003")
        );
        let mut chart = chart(body, "stock", Financials::new(sample()));
        let bars = candles();
        let update = chart.update(&bars, None, T + 9 * M);
        assert!(update.error.is_none(), "{:?}", update.error);
        let values = |i: usize| update.output.plots[i].values.to_vec();
        assert_eq!(
            values(0),
            [None, None, Some(20.), Some(20.), Some(25.), Some(25.)]
        );
        assert_eq!(values(1), [None, None, Some(20.), None, Some(25.), None]);
        assert_eq!(
            values(2),
            [None, Some(10.), Some(10.), Some(10.), Some(10.), Some(10.)]
        );
        assert_eq!(
            values(3),
            [Some(0.), Some(0.), Some(0.), Some(1.), Some(1.), Some(1.)]
        );
        assert_eq!(
            values(4),
            [None, None, None, Some(20.), Some(20.), Some(25.)]
        );
        let earlier = chart.update(&bars[..3], None, T + 3 * M);
        assert_eq!(
            earlier.output.plots[0].values.iter().next_back(),
            Some(Some(20.))
        );
    }

    #[test]
    fn foreign_symbols_unverified_shares_units_and_periods_never_use_the_chart_data() {
        let body = r#"plot(request.financial("ANOTHER:TKR", "TOTAL_REVENUE", "TTM", ignore_invalid_symbol=true))
plot(request.financial(syminfo.tickerid, "FLOAT_SHARES_OUTSTANDING", "FQ"))
plot(request.financial(syminfo.tickerid, "TOTAL_REVENUE", "TTM", currency="EUR"))
plot(request.financial(syminfo.tickerid, "TOTAL_REVENUE", "1M"))
plot(syminfo.shares_outstanding_float)"#;
        let mut stock = chart(body, "stock", Financials::new(sample()));
        let same = r#"plot(request.financial(syminfo.tickerid,"TOTAL_REVENUE","TTM"))
plot(syminfo.shares_outstanding_total)"#;
        let mut other = chart(same, "crypto", Financials::new(sample()));
        let mut empty = chart(same, "stock", Financials::default());
        for instance in [&mut stock, &mut other, &mut empty] {
            let update = instance.update(&candles(), None, T + 9 * M);
            assert!(update.error.is_none(), "{:?}", update.error);
            assert!(!update.output.plots.is_empty());
            assert!(
                update
                    .output
                    .plots
                    .iter()
                    .all(|p| p.values.iter().all(|v| v.is_none()))
            );
        }
    }

    #[test]
    fn ratios_need_consistent_share_basis_positive_denominators_and_aligned_periods() {
        let sample = sample();
        let view = Reading {
            company: &sample,
            currency: "USD",
            as_of: T + 4 * M,
            previous: None,
        };
        assert_eq!(
            view.figure("PE_RATIO", Period::Trailing, false, Some(100.)),
            Some(4.)
        );
        assert_eq!(
            view.figure("PS_RATIO", Period::Trailing, false, Some(100.)),
            Some(40.)
        );
        assert_eq!(
            view.figure("PB_RATIO", Period::Quarter, false, Some(100.)),
            Some(4.)
        );
        assert_eq!(
            view.figure("PE_RATIO", Period::Trailing, false, Some(-1.)),
            None
        );
        let other = Sample {
            income: Series::new(vec![item(M, -M, 0.)]),
            shares: Series::default(),
            compatible: false,
        };
        let wrong = Reading {
            company: &other,
            ..view
        };
        assert_eq!(
            wrong.figure("PE_RATIO", Period::Trailing, false, Some(100.)),
            None
        );
        let old = Sample {
            income: Series::new(vec![item(M, -M, 1.)]),
            shares: Series::new(vec![item(M, -2 * M, 1.)]),
            compatible: true,
        };
        assert_eq!(
            Reading {
                company: &old,
                ..view
            }
            .figure("PS_RATIO", Period::Trailing, false, Some(100.)),
            None
        );
    }
}
