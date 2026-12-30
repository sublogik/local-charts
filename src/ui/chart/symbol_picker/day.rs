//! The bars of a displayed market's latest session. Keep times and volume from the same
//! one-shot read as the closes: simultaneous moves can only be compared on a common clock.

use super::InstrumentId;
use crate::model::session_stats::MarketHours;
use crate::service::{discovery::trend::Fetch, work_queue};
use eframe::egui::Context;
use local_charts_market_core::{Kline, Timeframe, market::trend};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const REST: Duration = Duration::from_millis(200);
const FRESH: Duration = Duration::from_secs(120);
pub(super) const STEP: i64 = 15 * 60 * 1_000;

type Answer = OnceLock<Arc<[Kline]>>;

struct Entry {
    seen: bool,
    since: Instant,
    asked: Option<Instant>,
    bars: Arc<Answer>,
}

#[derive(Default)]
pub(super) struct Days {
    slots: HashMap<String, Entry>,
}

impl Days {
    #[cfg(test)]
    pub(super) fn loaded(&mut self) -> bool {
        for entry in self.slots.values_mut() {
            entry.since = Instant::now() - REST;
        }
        self.slots.values().all(|entry| entry.bars.get().is_some())
    }

    #[cfg(test)]
    pub(super) fn wanted(&self) -> Vec<String> {
        self.slots.keys().cloned().collect()
    }

    // End every frame, including ones that drew no markets (the feed editor for example).
    // Dropping a slot withdraws queued work. In-flight replies only know their old slot.
    pub(super) fn finish(&mut self) {
        self.slots
            .retain(|_, entry| std::mem::take(&mut entry.seen));
    }

    pub(super) fn show(
        &mut self,
        ctx: &Context,
        id: &InstrumentId,
        fetch: Fetch,
    ) -> Option<Arc<[Kline]>> {
        if id.source.is_continuous_future(&id.symbol) || id.source.restates_history(&id.symbol) {
            return None;
        }
        let now = Instant::now();
        let entry = self.slots.entry(id.key()).or_insert_with(|| Entry {
            seen: false,
            since: now,
            asked: None,
            bars: Arc::default(),
        });
        entry.seen = true;
        if let Some(asked) = entry.asked {
            if asked.elapsed() < FRESH || entry.bars.get().is_none() {
                return entry.bars.get().cloned();
            }
            entry.asked = None;
            entry.bars = Arc::default();
        }
        let wait = REST.saturating_sub(entry.since.elapsed());
        if !wait.is_zero() {
            ctx.request_repaint_after(wait);
            return None;
        }
        entry.asked = Some(now);
        let wanted = Arc::downgrade(&entry.bars);
        let market = id.clone();
        let ctx = ctx.clone();
        work_queue::submit_for_glance(id.source, &id.symbol, move || {
            if wanted.strong_count() == 0 {
                return;
            }
            let symbol = market.canonical_symbol();
            let bars = fetch(market.source, &symbol, Timeframe::MINUTE_15, 96).unwrap_or_default();
            if let Some(target) = wanted.upgrade() {
                let _ = target.set(session(&market, bars));
                ctx.request_repaint();
            }
        });
        None
    }
}

fn session(id: &InstrumentId, mut bars: Vec<Kline>) -> Arc<[Kline]> {
    bars.retain(|b| {
        (0..=253_402_300_799_999).contains(&b.open_time)
            && (b.open_time..=b.open_time + STEP).contains(&b.close_time)
            && b.open.is_finite()
            && b.close.is_finite()
            && b.high.is_finite()
            && b.low.is_finite()
            && b.high >= b.open.max(b.close)
            && b.low <= b.open.min(b.close)
    });
    bars.sort_by_key(|b| b.open_time);
    bars.dedup_by_key(|b| b.open_time);
    // Use exactly the watchlist's session boundaries. The line has one opening point and
    // one close for every bar since that open, so the corresponding bars are a suffix.
    let line = match MarketHours::for_market(id.source, &id.symbol) {
        MarketHours::UsStock | MarketHours::TorontoStock => trend::last_session_line(&bars),
        MarketHours::ListingDays(grid) => trend::last_trading_day_line(&bars, grid),
        MarketHours::ExchangeDays | MarketHours::SaudiDays | MarketHours::ColombianDays => {
            trend::last_utc_day_line(&bars)
        }
        _ => trend::last_day_line(&bars),
    };
    let skip = bars.len().saturating_sub(line.len().saturating_sub(1));
    bars.drain(..skip);
    bars.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn day_uses_only_one_session_of_valid_timed_candles() {
        let latest = 1_750_000_000_000_i64;
        let valid = Kline {
            open_time: latest,
            close_time: latest + STEP - 1,
            open: 1.,
            close: 2.,
            high: 3.,
            low: 0.,
            volume: 4.,
        };
        let at = |t| Kline {
            open_time: t,
            close_time: t + STEP - 1,
            ..valid.clone()
        };
        let input = vec![
            valid.clone(),
            at(latest - STEP),
            at(latest - STEP),
            at(latest - 86_400_000),
            Kline {
                high: 1.,
                ..at(latest + STEP)
            },
            Kline {
                low: f64::NAN,
                ..at(latest + STEP * 2)
            },
            Kline {
                close_time: i64::MAX,
                ..at(latest + STEP * 3)
            },
            Kline {
                open_time: i64::MAX,
                close_time: i64::MAX,
                ..valid.clone()
            },
            Kline {
                close_time: latest - 1,
                ..valid.clone()
            },
        ];
        let bars = session(
            &InstrumentId::new(local_charts_market_core::DataSource::Binance, "BTCUSDT"),
            input,
        );
        assert_eq!(bars.as_ref(), [at(latest - STEP), valid]);
    }
}
