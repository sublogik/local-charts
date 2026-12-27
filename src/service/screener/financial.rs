//! Reuse the public-filings cache and its paced workers; only a scan with an
//! explicit reporting filter asks for data. Never touch a quote subscription.
use super::*;
use crate::model::screener::financial::{field, period, valuation as valuation_key};
use degenview_fundamentals::{
    Day, Part, PeriodKind, Priority, Snapshot, Symbol, ValuationInput, valuation,
};
use local_charts_market_core::market::venue::exchange_ticker;
use std::time::{Duration, Instant};

fn growth(recent: f64, previous: f64) -> Option<f64> {
    (previous > 0.).then(|| (recent - previous) * 100. / previous)
}

fn number(s: &Snapshot, id: Metric, index: u16) -> Option<f64> {
    let facts = &s.facts.data.as_ref()?.value;
    let (i, yoy) = match id {
        Metric::Report(i) => (i, false),
        Metric::Growth(i) => (i, true),
        _ => return None,
    };
    let field = field(i)?;
    let p = period(index);
    if !yoy && p.is_none() {
        return Some(facts.latest(field)?.value());
    }
    let series = facts.series(field, p.unwrap_or(PeriodKind::Year));
    let latest = series.last()?;
    if !yoy {
        return Some(latest.value());
    }
    let prior = series
        .iter()
        .rev()
        .find(|v| v.fiscal_year + 1 == latest.fiscal_year && v.fiscal_part == latest.fiscal_part)?;
    growth(latest.value(), prior.value())
}
fn collect(s: &Snapshot, p: Preset, filter: &Filters, m: &mut Metrics) {
    let valuation_requested = filter
        .active(p)
        .any(|(id, _)| matches!(id, Metric::Valuation(_)));
    let multiples = match (&s.facts.data, &s.filings.data) {
        (Some(facts), Some(company)) if valuation_requested => valuation(&ValuationInput {
            facts: &facts.value,
            filings: &company.value,
            actions: s.actions.data.as_ref().map(|v| v.value.as_ref()),
            price: Some((m.price, "USD")),
            today: Day::from_epoch_days(m.day as i32),
        }),
        _ => vec![],
    };
    for (id, r) in filter.active(p).filter(|(id, _)| id.financial()) {
        let v = if let Metric::Valuation(i) = id {
            valuation_key(i)
                .and_then(|key| multiples.iter().find(|v| v.0 == key).and_then(|v| v.1.ok()))
        } else {
            number(s, id, r.period)
        };
        let v = v.filter(|v| v.is_finite());
        if filter
            .rule(p, id)
            .is_some_and(|base| base.field(id) != r.field(id))
        {
            m.instances.insert(r.field(id), v);
        } else if let Some(value) = v {
            m.additional.insert(id, value);
        }
    }
}
impl Run {
    pub(super) fn financial_match(&self, ticker: &str, m: &mut Metrics) -> bool {
        let p = self.screen.preset;
        let f = &self.screen.filters;
        let service = crate::service::fundamentals::for_screen();
        let symbol = Symbol::new(&exchange_ticker(self.screen.universe.source(), ticker));
        if let (Some(svc), Some(symbol)) = (service, symbol) {
            let valuation = f
                .active(p)
                .any(|(id, _)| matches!(id, Metric::Valuation(_)));
            svc.request(&symbol, Part::Facts, Priority::Visible);
            if valuation {
                svc.request(&symbol, Part::Filings, Priority::Visible);
                svc.request(&symbol, Part::Actions, Priority::Visible);
            }
            let end = Instant::now() + Duration::from_secs(15);
            while self.active() {
                let s = svc.snapshot(&symbol);
                let busy =
                    s.facts.loading || (valuation && (s.filings.loading || s.actions.loading));
                if !busy || Instant::now() >= end {
                    if s.facts.error.is_none()
                        && !s.facts.loading
                        && (!valuation || (!s.filings.loading && s.filings.error.is_none()))
                    {
                        collect(&s, p, f, m);
                    }
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        if f.active(p).any(|(id, r)| {
            id.financial()
                && id
                    .reading(m, local_charts_market_core::screener::Cap::Unknown, r)
                    .is_none()
        }) {
            lock(&self.updates).missing_financials += 1;
            return false;
        }
        f.matches_financials(p, m)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_report_never_contributes_zero_or_a_valuation() {
        let p = Preset::Liquid;
        let mut f = p.defaults();
        for id in [Metric::Report(0), Metric::Growth(0), Metric::Valuation(2)] {
            f.set(p, id, Some(id.suggested(p)));
        }
        let bar = Kline {
            open_time: 0,
            close_time: DAY - 1,
            open: 1.,
            close: 2.,
            low: 1.,
            high: 2.,
            volume: 10.,
        };
        let mut m = Metrics::for_screen(&[bar], p, &f).unwrap();
        collect(&Snapshot::default(), p, &f, &mut m);
        assert!(!f.matches_financials(p, &m));
        assert_eq!(growth(150., 100.), Some(50.));
        assert_eq!(growth(0., 100.), Some(-100.));
        assert_eq!(growth(20., 0.), None);
        assert_eq!(growth(20., -1.), None);
    }
}
