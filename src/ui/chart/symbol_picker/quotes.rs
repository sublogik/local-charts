//! Quotes for the picker. A frame names the exact instruments it painted. The coordinator
//! sees one leased demand, regardless of how many times a market appeared in the sheet.

use super::{DataSource, InstrumentId, SymbolPicker};
use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
use crate::service;
use crate::service::watchlist_quotes::QuoteAccess;
use eframe::egui;
use local_charts_market_core::market::quote::MarketDataKind;
use std::time::Duration;

fn feed_id() -> egui::Id {
    egui::Id::unique("symbol-picker-quotes")
}

pub fn install_quotes(ctx: &egui::Context, quotes: QuoteAccess) {
    ctx.data_mut(|data| data.insert_temp(feed_id(), quotes));
}

pub(super) fn installed(ctx: &egui::Context) -> Option<QuoteAccess> {
    ctx.data(|data| data.get_temp(feed_id()))
}

struct Lease {
    access: QuoteAccess,
    owner: u64,
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.access.coordinator.release(self.owner);
    }
}

impl SymbolPicker {
    pub(crate) fn attach_quotes(&mut self, access: QuoteAccess, owner: u64) {
        if self.prices.lease.as_ref().is_none_or(|l| l.owner != owner) {
            self.prices.lease = Some(Lease { access, owner });
        }
    }
}

#[derive(Default)]
pub(super) struct Prices {
    lease: Option<Lease>,
    // One small frame snapshot. A card and its row must never disagree in the same frame.
    visible: Vec<(InstrumentId, Option<WatchlistQuote>)>,
}

impl Prices {
    #[cfg(test)]
    pub(super) fn visible(&self) -> Vec<InstrumentId> {
        self.visible.iter().map(|(id, _)| id.clone()).collect()
    }

    pub(super) fn begin(&mut self) {
        self.visible.clear();
    }

    pub(super) fn book(&self) -> Option<service::watchlist_quotes::WatchlistQuoteBook> {
        Some(self.lease.as_ref()?.access.book.clone())
    }
    pub(super) fn read(&self, id: &InstrumentId) -> Option<WatchlistQuote> {
        self.lease.as_ref()?.access.book.get(id)
    }

    pub(super) fn see(&mut self, id: &InstrumentId) -> Option<WatchlistQuote> {
        if let Some((_, value)) = self.visible.iter().find(|(market, _)| market == id) {
            return value.clone();
        }
        let value = self.read(id);
        self.visible.push((id.clone(), value.clone()));
        value
    }

    pub(super) fn publish(&self, ctx: &egui::Context) {
        let Some(lease) = &self.lease else { return };
        let demand: Vec<_> = self
            .visible
            .iter()
            .map(|(id, _)| id)
            .filter(|id| {
                id.source != DataSource::CoinMarketCap
                    && !id.source.is_continuous_future(&id.symbol)
                    && service::glances_quote(id.source, &id.symbol)
            })
            .cloned()
            .collect();
        if demand.is_empty() {
            lease.access.coordinator.release(lease.owner);
        } else {
            lease
                .access
                .coordinator
                .set_sidebar_demand(lease.owner, demand, true);
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }
}

/// The quote's own state takes precedence over a calendar. A missing or untimed broker trade
/// cannot be described as live, even when a chart or the exchange is currently open.
pub(super) fn status(id: &InstrumentId, quote: Option<&WatchlistQuote>, now: i64) -> Freshness {
    let Some(q) = quote.filter(|q| q.shown().last.is_some_and(f64::is_finite)) else {
        return Freshness::Unavailable;
    };
    if q.freshness != Freshness::Live {
        return q.freshness;
    }
    if q.extended.is_some() {
        // shown() is the regular-session close, not the extended-hours print.
        return Freshness::MarketClosed;
    }
    if q.previous_close_only {
        return Freshness::PreviousClose;
    }
    let delivery = q.delivery.map(|d| d.kind);
    if matches!(
        delivery,
        Some(MarketDataKind::Frozen | MarketDataKind::DelayedFrozen)
    ) {
        return Freshness::Frozen;
    }
    if q.delayed
        || delivery.is_some_and(|d| d.is_delayed())
        || id.source.data_delay(&id.symbol).is_some()
    {
        return Freshness::Delayed;
    }
    if !q.verified_live(id.source, now) {
        return Freshness::Unverified;
    }
    Freshness::Live
}

/// Match the timestamp to the same trade as WatchlistQuote::shown().
pub(super) fn shown_at(q: &WatchlistQuote) -> Option<i64> {
    q.extended
        .as_ref()
        .map_or(q.timestamp_ms, |e| Some(e.regular_close_ms))
        .filter(|&t| (0..=253_402_300_799_999).contains(&t))
}
