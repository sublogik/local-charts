//! Read-only rows for an open tray. Use the exact account group from
//! the summary and never expose account identifiers to the status bar.
#[cfg(test)]
mod tests;

use crate::{
    host::account::AccountView,
    service::watchlist_quotes::WatchlistQuoteBook,
    trading::ibkr::{
        balances::Rates,
        snapshot::{DOUBT_AFTER_MS, Position, ResultsIn},
        standing::AccountId,
    },
    ui::{account::text::Mask, workspace::bottom_bar::tray},
};
use std::collections::BTreeMap;

fn daily(position: &Position, rates: &Rates, in_base: bool, now: i64) -> Option<(String, i8)> {
    if !(0..=DOUBT_AFTER_MS).contains(&now.saturating_sub(position.results_ms?)) {
        return None;
    }
    let daily = position.results_now()?.daily?;
    let own = position.news.contract.id.currency.as_str();
    let base = rates.base.as_deref();
    let rate = rates.rate(own);
    let (value, unit) = match (position.results_in(base, rate)?, in_base, rate) {
        (ResultsIn::Own, true, Some(rate)) => (daily * rate, base?),
        (ResultsIn::Own, _, _) => (daily, own),
        (ResultsIn::Base, false, Some(rate)) => (daily / rate, own),
        (ResultsIn::Base, _, _) => (daily, base?),
    };
    if unit.is_empty() || !value.is_finite() {
        return None;
    }
    Some((
        Mask(false).gain(Some(value), unit),
        value.partial_cmp(&0.)? as i8,
    ))
}

pub(super) fn positions(
    view: &AccountView,
    accounts: &[AccountId],
    quotes: &WatchlistQuoteBook,
    now: i64,
) -> Vec<tray::Position> {
    let book = &view.snapshot;
    let rates = accounts
        .iter()
        .filter_map(|a| Some((a, Rates::of(book.figures.get(a)?))))
        .collect::<BTreeMap<_, _>>();
    book.positions
        .iter()
        .filter_map(|p| {
            let news = &p.news;
            if !accounts.contains(&news.account)
                || !news.quantity.is_finite()
                || news.quantity == 0.
            {
                return None;
            }
            let last = news.contract.instrument().and_then(|i| {
                let q = super::quotes::read(i.clone(), quotes.get_at_chart(&i, now)?, now);
                q.last.map(|_| q)
            });
            Some(tray::Position {
                symbol: news.contract.name(),
                quantity: Mask(false).quantity(news.quantity),
                last,
                day: rates
                    .get(&news.account)
                    .and_then(|r| daily(p, r, view.choices.in_base, now)),
            })
        })
        .collect()
}
