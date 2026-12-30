//! Reuse the portfolio's ledger and current prices. A missing price,
//! stale observation or missing currency conversion cannot become zero.
use super::{ChartWorkspace, Snapshot, quotes};
use crate::model::portfolio::{
    PortfolioCurrency, PortfolioHolding, accounting::holdings, format::PortfolioValueFormatter,
};
use crate::service::portfolio::quotes::instrument_for;
use crate::ui::workspace::bottom_bar::{Company, Mover, Portfolio, Quote};
use local_charts_market_core::InstrumentId;
use std::{collections::HashMap, sync::Arc};

#[derive(Default)]
pub(super) struct Cache {
    revision: Option<u64>,
    held: Vec<PortfolioHolding>,
    wanted: Vec<InstrumentId>,
    next_change: Option<i64>,
    from: i64,
    evaluated: Option<(u64, i64, bool, bool)>,
    value: Option<Arc<Portfolio>>,
    dividend: Option<Company>,
}

impl Cache {
    pub(super) fn picks(&self) -> &[InstrumentId] {
        &self.wanted
    }
}

fn values(
    held: &[PortfolioHolding],
    currency: PortfolioCurrency,
    mut price: impl FnMut(InstrumentId) -> Option<Quote>,
) -> Option<Portfolio> {
    let mut total = 0.;
    let mut change = Some(0.);
    let mut movers = Vec::new();
    let mut delayed = false;
    for h in held {
        if h.asset.quote_currency != currency || !h.quantity.is_finite() || h.quantity <= 0. {
            return None;
        }
        let q = price(instrument_for(&h.asset))?;
        delayed |= q.delayed;
        let p = q.last.filter(|p| p.is_finite() && *p > 0.)?;
        total += p * h.quantity;
        if let Some(delta) = q.change.filter(|x| x.is_finite() && p - *x > 0.) {
            let amount = delta * h.quantity;
            let percent = delta / (p - delta) * 100.;
            if !(amount.is_finite() && percent.is_finite()) {
                return None;
            }
            movers.push(Mover {
                symbol: h.asset.display_ticker(),
                amount,
                percent,
                quote: q,
            });
            change = change.map(|c| c + amount);
        } else {
            change = None;
        }
    }
    if !total.is_finite() || held.is_empty() {
        return None;
    }
    let format = PortfolioValueFormatter::new(currency, false);
    let change = change.filter(|n| n.is_finite());
    // Ranking a partial set of changes can name the wrong top mover.
    if change.is_none() {
        movers.clear();
    }
    let day = change.map(|c| format.signed_money(c)).unwrap_or_default();
    let direction = change.map_or(0, |c| {
        if c > 0. {
            1
        } else if c < 0. {
            -1
        } else {
            0
        }
    });
    Some(Portfolio {
        delayed,
        value: format.money(total),
        day,
        direction,
        movers,
        currency: currency.code().to_owned(),
    })
}

impl ChartWorkspace {
    pub(super) fn bar_portfolio(&mut self, data: &mut Snapshot, dividends: bool) {
        self.bottom.portfolio.wanted.clear();
        let Some(host) = self.card_env.as_ref().and_then(|env| env.published()) else {
            return;
        };
        let cache = &mut self.bottom.portfolio;
        let revision = host.revision();
        if cache.revision != Some(revision)
            || data.now < cache.from
            || cache.next_change.is_some_and(|at| at <= data.now)
        {
            let snapshot = host.snapshot();
            let ids = snapshot
                .portfolios
                .iter()
                .filter(|p| {
                    !p.is_archived && snapshot.selected_portfolio_id.is_none_or(|id| id == p.id)
                })
                .map(|p| p.id)
                .collect();
            cache.from = data.now;
            cache.next_change = snapshot
                .transactions
                .iter()
                .map(|t| t.timestamp)
                .filter(|at| *at > data.now)
                .min();
            cache.held = holdings(
                &snapshot.transactions,
                &ids,
                Some(data.now),
                &HashMap::new(),
                data.now,
            )
            .unwrap_or_default();
            cache.revision = Some(revision);
            cache.evaluated = None;
        }
        if cache.held.is_empty() {
            return;
        }
        if !data.private && cache.held.len() <= crate::model::bottom_bar::MAX_PICKS {
            cache
                .wanted
                .extend(cache.held.iter().map(|h| instrument_for(&h.asset)));
        }
        let key = (
            self.quote_book.revision(),
            data.now.div_euclid(1000),
            data.private,
            dividends,
        );
        if cache.evaluated != Some(key) {
            cache.evaluated = Some(key);
            cache.dividend = None;
            if data.private {
                cache.value = Some(Arc::new(Portfolio::default()));
            } else {
                let currency = host.reporting_currency_for(host.snapshot().selected_portfolio_id);
                drop(host);
                let held = &self.bottom.portfolio.held;
                let value = values(held, currency, |i| {
                    let q = self.quote_book.get(&i)?;
                    Some(quotes::read(i, q, data.now))
                })
                .map(Arc::new);
                let dividend = if dividends {
                    held.iter()
                        .flat_map(|h| self.bar_events(&instrument_for(&h.asset), data.now))
                        .filter(|e| e.dividend)
                        .min_by_key(|e| e.day)
                } else {
                    None
                };
                self.bottom.portfolio.value = value;
                self.bottom.portfolio.dividend = dividend;
            }
        }
        data.portfolio = self.bottom.portfolio.value.clone();
        data.dividend = self.bottom.portfolio.dividend.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::portfolio::PortfolioAsset;
    use local_charts_market_core::DataSource;

    fn holding(symbol: &str, quantity: f64) -> PortfolioHolding {
        PortfolioHolding {
            asset: PortfolioAsset {
                key: format!("yahoo:{symbol}"),
                symbol: symbol.into(),
                name: String::new(),
                source: DataSource::Yahoo,
                quote_currency: PortfolioCurrency::Usd,
                metadata: HashMap::new(),
            },
            quantity,
            cost_basis: 0.,
            average_cost: 0.,
            realized_pnl: 0.,
            current_price: None,
            previous_day_price: None,
            current_value: None,
            unrealized_pnl: None,
            allocation: 0.,
            is_price_stale: false,
        }
    }

    fn quote(instrument: InstrumentId) -> Option<Quote> {
        let first = instrument.symbol == "LYNX";
        Some(Quote {
            instrument,
            last: Some(if first { 110. } else { 76. }),
            change: Some(if first { 10. } else { -4. }),
            percent: None,
            freshness: None,
            delayed: !first,
            as_of: None,
            spark: Vec::new(),
        })
    }

    #[test]
    fn valuation_is_complete_or_absent_and_rank_needs_all_prior_closes() {
        let usd = PortfolioCurrency::Usd;
        let mut held = vec![holding("LYNX", 0.5), holding("MESA", 2.)];
        let all = values(&held, usd, quote).unwrap();
        let format = PortfolioValueFormatter::new(usd, false);
        assert_eq!(all.value, format.money(207.));
        assert_eq!(all.day, format.signed_money(-3.));
        assert_eq!(all.direction, -1);
        assert!(all.delayed);
        let rows = all
            .movers
            .iter()
            .map(|m| {
                assert_eq!(m.quote.instrument.symbol, m.symbol);
                (m.symbol.as_str(), m.amount, m.percent, m.quote.last)
            })
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            [("LYNX", 5., 10., Some(110.)), ("MESA", -8., -5., Some(76.))]
        );
        let no_previous = values(&held, usd, |i| {
            let mut q = quote(i)?;
            if q.delayed {
                q.change = None;
            }
            Some(q)
        })
        .unwrap();
        assert_eq!(no_previous.value, all.value);
        assert_eq!(no_previous.direction, 0);
        assert!(no_previous.day.is_empty() && no_previous.movers.is_empty());
        assert!(values(&held, usd, |i| quote(i).filter(|q| !q.delayed)).is_none());
        for invalid in [None, Some(f64::NAN), Some(f64::INFINITY), Some(0.)] {
            assert!(
                values(&held, usd, |i| {
                    let mut q = quote(i)?;
                    if q.delayed {
                        q.last = invalid;
                    }
                    Some(q)
                })
                .is_none()
            );
        }
        held[1].asset.quote_currency = PortfolioCurrency::Cad;
        assert!(values(&held, usd, quote).is_none());
        assert!(values(&[], usd, quote).is_none());
    }
}
