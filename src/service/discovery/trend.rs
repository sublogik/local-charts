//! Recent closes of markets, read in the background and kept for a while, so a tile, a watchlist
//! row or the symbol picker can draw them. One loader reads one span (a week, a month, the last
//! day).

use crate::model::session_stats::MarketHours;
use crate::service::{
    self,
    cache::{display, memory},
};
use local_charts_market::error::ProviderError;
use local_charts_market_core::cache::{Budget, Class, Resident};
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::trend::{self, DayVolume, Trend};
use local_charts_market_core::{DataSource, InstrumentId, Kline, Timeframe};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a span of days is shown before it is read again.
const FRESH_FOR: Duration = Duration::from_secs(10 * 60);
/// How long the last day is shown before it is read again.
const DAY_FRESH_FOR: Duration = Duration::from_secs(2 * 60);
/// The candles of the last day: 24 hours of them.
const DAY_CANDLE: Timeframe = Timeframe::MINUTE_15;
const DAY_CANDLES: u32 = 96;
/// How long a market that gave no closes is left alone.
const RETRY_AFTER: Duration = Duration::from_secs(5 * 60);
/// Calendar days of the watchlist's month.
pub const MONTH_DAYS: u32 = 30;
/// Maximum number of markets kept in memory per loader.
const MAX_SLOTS: usize = 512;

struct Slot {
    closes: Option<Resident<Vec<f32>>>,
    /// Retry timing survives eviction and protects the provider too.
    unavailable: bool,
    /// The volume the last daily read gave; a market may report none.
    volume: Option<DayVolume>,
    /// When that read ended (or began, before it has).
    at: Instant,
    reading: Option<Arc<display::Delivery>>,
}

impl Slot {
    fn held(&self) -> Option<Arc<Vec<f32>>> {
        self.closes.as_ref()?.get()
    }

    fn trend(&self) -> Option<Trend> {
        if self.unavailable {
            return Some(Trend::Unavailable);
        }
        self.held().map(|prices| Trend::Ready((*prices).clone()))
    }

    fn pinned(&self) -> bool {
        self.reading.is_some() || self.closes.as_ref().is_some_and(Resident::is_pinned)
    }
}

/// Where a loader's candles come from: the providers, or canned ones under test.
pub type Fetch = fn(DataSource, &str, Timeframe, u32) -> Result<Vec<Kline>, ProviderError>;

/// What one read of a market gave.
struct Read {
    closes: Vec<f32>,
    /// Only daily candles tell a day's volume.
    volume: Option<DayVolume>,
}

#[derive(Clone, Copy, Debug)]
enum Span {
    /// Daily closes of this many calendar days.
    Days(u32),
    /// The last day's opening price and 15-minute closes; a stock's last session.
    LastDay,
}

#[derive(Default)]
struct State {
    slots: HashMap<String, Slot>,
    /// Cached snapshot rebuilt only after a change to any slot's `trend`.
    snapshot: Option<Resident<HashMap<String, Trend>>>,
    revision: u64,
}

/// Shared with the reading threads, so cloning it is cheap and every clone sees the same closes.
#[derive(Clone)]
pub struct TrendLoader {
    span: Span,
    fetch: Fetch,
    pool: Budget,
    state: Arc<Mutex<State>>,
}

impl TrendLoader {
    /// A loader of `days` calendar days of daily closes, read through `fetch`.
    pub fn new(days: u32, fetch: Fetch) -> Self {
        Self::reading(Span::Days(days.max(2)), fetch)
    }

    /// A loader of the last day, for a chart beside a price and its change.
    pub fn last_day(fetch: Fetch) -> Self {
        Self::reading(Span::LastDay, fetch)
    }

    fn reading(span: Span, fetch: Fetch) -> Self {
        Self {
            span,
            fetch,
            pool: memory().clone(),
            state: Arc::default(),
        }
    }

    /// What is known of one market.
    pub fn get(&self, key: &str) -> Option<Trend> {
        let state = lock(&self.state);
        let slot = state.slots.get(key)?;
        if slot.unavailable {
            return Some(Trend::Unavailable);
        }
        let prices = slot.held()?;
        display::show(&prices);
        Some(Trend::Ready((*prices).clone()))
    }

    /// The market's newest daily volume and its average; `None` until read, from a loader of the
    /// last day, or for a market that reports no volume.
    pub fn volume(&self, key: &str) -> Option<DayVolume> {
        let state = lock(&self.state);
        let slot = state.slots.get(key)?;
        if let Some(value) = slot.held() {
            display::show(&value);
        }
        slot.volume
    }

    /// Like [`Self::request`] for one market whose read is only worth making while `wanted` says
    /// so when its turn comes: a market scrolled past is not fetched.
    pub fn request_if(
        &self,
        instrument: &InstrumentId,
        wanted: impl Fn() -> bool + Send + 'static,
        arrived: Arc<dyn Fn() + Send + Sync>,
    ) {
        let claimed = self.claim(std::slice::from_ref(instrument), Instant::now());
        if let Some(instrument) = claimed.into_iter().next() {
            self.read_in_background(instrument, wanted, arrived, true);
        }
    }

    /// Reads a claimed market on its provider's workers, unless it is no longer wanted by then.
    /// `awaited`: a person looks at this one, so it does not wait behind a list's.
    fn read_in_background(
        &self,
        instrument: InstrumentId,
        wanted: impl Fn() -> bool + Send + 'static,
        arrived: Arc<dyn Fn() + Send + Sync>,
        awaited: bool,
    ) {
        let loader = self.clone();
        let (source, symbol) = (instrument.source, instrument.symbol.clone());
        let read = move || {
            if !wanted() {
                loader.release(&instrument.key());
                return;
            }
            let result = loader.read(&instrument);
            loader.finish(&instrument.key(), result, Instant::now());
            arrived();
        };
        if awaited {
            service::work_queue::submit_for_market(source, &symbol, read);
        } else {
            service::work_queue::submit_for_glance(source, &symbol, read);
        }
    }

    /// Gives up a read that was never made, so the next request makes it.
    fn release(&self, key: &str) {
        let mut state = lock(&self.state);
        let Some(slot) = state.slots.get_mut(key) else {
            return;
        };
        let reading = slot.reading.take();
        if !slot.unavailable && slot.held().is_none() {
            state.slots.remove(key);
        }
        state.snapshot = None;
        drop(state);
        // A second window may still want the read that the first cancelled.
        if let Some(job) = reading {
            job.wake();
        }
    }

    /// Asks again for the markets that gave nothing, without waiting out their pause: what was
    /// missing (a login, a network) may be there now.
    pub fn forget_unavailable(&self) {
        let mut state = lock(&self.state);
        let before = state.slots.len();
        state
            .slots
            .retain(|_, slot| slot.reading.is_some() || !slot.unavailable);
        if state.slots.len() != before {
            state.snapshot = None;
        }
    }

    /// What is known so far, by market key. A market still being read for the first time is not in
    /// it. Cached as an `Arc` and rebuilt only when a slot changes, so frame loops never clone the
    /// whole map.
    pub fn snapshot(&self) -> Arc<HashMap<String, Trend>> {
        self.snapshot_with_revision().0
    }

    /// Read the stamp under the snapshot lock so an arrival between frames cannot be
    /// attributed to the old map. A replacement loader gets its own stamp too.
    pub(crate) fn snapshot_with_revision(&self) -> (Arc<HashMap<String, Trend>>, u64) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let mut state = lock(&self.state);
        if let Some(cached) = state.snapshot.as_ref().and_then(Resident::get) {
            display::show(&cached);
            return (cached, state.revision);
        }
        let built: Arc<HashMap<String, Trend>> = Arc::new(
            state
                .slots
                .iter()
                .filter_map(|(key, slot)| Some((key.clone(), slot.trend()?)))
                .collect(),
        );
        let bytes = built.capacity() * size_of::<(String, Trend)>()
            + built
                .iter()
                .map(|(key, trend)| {
                    key.capacity()
                        + match trend {
                            Trend::Ready(rows) => rows.capacity() * size_of::<f32>(),
                            Trend::Unavailable => 0,
                        }
                })
                .sum::<usize>();
        state.snapshot = Some(self.pool.keep(
            Class::Parsed,
            bytes + size_of::<HashMap<String, Trend>>(),
            built.clone(),
        ));
        display::show(&built);
        state.revision = NEXT.fetch_add(1, Ordering::Relaxed);
        (built, state.revision)
    }

    /// Starts reading every market of `wanted` that has no closes yet or whose closes have gone
    /// stale; `arrived` runs after each read (a repaint request).
    pub fn request(&self, wanted: &[InstrumentId], arrived: Arc<dyn Fn() + Send + Sync>) {
        for instrument in self.claim(wanted, Instant::now()) {
            self.read_in_background(instrument, || true, Arc::clone(&arrived), false);
        }
    }

    /// Marks the markets of `wanted` that need a read as being read, and returns them.
    fn claim(&self, wanted: &[InstrumentId], now: Instant) -> Vec<InstrumentId> {
        let mut state = lock(&self.state);
        let mut claimed = Vec::new();
        for instrument in wanted {
            let key = instrument.key();
            if !state.slots.contains_key(&key) {
                while state.slots.len() >= MAX_SLOTS {
                    let evicted = state
                        .slots
                        .iter()
                        .filter(|(_, slot)| !slot.pinned())
                        .min_by_key(|(_, slot)| slot.at)
                        .map(|(k, _)| k.clone());
                    let Some(evicted) = evicted else {
                        break;
                    };
                    state.slots.remove(&evicted);
                    state.snapshot = None;
                }
            }
            let slot = state.slots.entry(key).or_insert_with(|| Slot {
                closes: None,
                unavailable: false,
                volume: None,
                at: now,
                reading: None,
            });
            let due = if let Some(prices) = slot.held() {
                display::show(&prices);
                now.saturating_duration_since(slot.at) >= self.fresh_for()
            } else {
                !slot.unavailable || now.saturating_duration_since(slot.at) >= RETRY_AFTER
            };
            if let Some(job) = &slot.reading {
                job.join();
            } else if due {
                slot.reading = Some(Arc::new(display::requested()));
                claimed.push(instrument.clone());
            }
        }
        claimed
    }

    fn fresh_for(&self) -> Duration {
        match self.span {
            Span::Days(_) => FRESH_FOR,
            Span::LastDay => DAY_FRESH_FOR,
        }
    }

    /// Records what a read found. A failed refresh keeps the closes already shown.
    fn finish(
        &self,
        key: &str,
        result: Result<Read, ProviderError>,
        now: Instant,
    ) -> Option<Arc<Vec<f32>>> {
        let mut state = lock(&self.state);
        let slot = state.slots.get_mut(key)?;
        let delivery = slot.reading.take();
        slot.at = now;
        if let Ok(read) = &result {
            slot.volume = read.volume;
        }
        let rows = match result {
            Ok(Read { closes, .. }) if closes.len() >= 2 => {
                let bytes = closes.capacity() * size_of::<f32>() + key.len() + size_of::<Slot>();
                let prices = Arc::new(closes);
                slot.closes = Some(self.pool.keep(Class::Candles, bytes, prices.clone()));
                slot.unavailable = false;
                Some(prices)
            }
            _ => {
                if let Some(old) = slot.held() {
                    Some(old)
                } else {
                    slot.closes = None;
                    slot.unavailable = true;
                    None
                }
            }
        };
        state.snapshot = None;
        drop(state);
        if let Some(delivery) = delivery {
            if let Some(rows) = &rows {
                delivery.hold(rows);
            }
            delivery.wake();
        }
        rows
    }

    fn read(&self, instrument: &InstrumentId) -> Result<Read, ProviderError> {
        let symbol = instrument.canonical_symbol();
        let fetch = |timeframe, limit| (self.fetch)(instrument.source, &symbol, timeframe, limit);
        match self.span {
            // One more candle than the span has days, so a market that trades every day fills it.
            Span::Days(days) => fetch(Timeframe::DAY_1, days + 1).map(|bars| Read {
                closes: trend::closes_within(&bars, days),
                volume: trend::day_volume(&bars),
            }),
            Span::LastDay if instrument.source.restates_history(&symbol) => {
                newest_of_a_series(fetch).map(|closes| Read {
                    closes,
                    volume: None,
                })
            }
            Span::LastDay => fetch(DAY_CANDLE, DAY_CANDLES).map(|bars| {
                let (hours_source, hours_symbol) = instrument.source.hours_market(&symbol);
                let closes = last_day_closes(
                    hours_source,
                    MarketHours::for_market(hours_source, &hours_symbol),
                    &bars,
                );
                Read {
                    closes,
                    volume: None,
                }
            }),
        }
    }
}

fn last_day_closes(source: DataSource, hours: MarketHours, bars: &[Kline]) -> Vec<f32> {
    if source == DataSource::MetaTrader {
        return trend::last_day_line(bars);
    }
    match hours {
        MarketHours::UsStock | MarketHours::TorontoStock => trend::last_session_line(bars),
        MarketHours::ListingDays(grid) => trend::last_trading_day_line(bars, grid),
        MarketHours::ExchangeDays | MarketHours::SaudiDays | MarketHours::ColombianDays => {
            trend::last_utc_day_line(bars)
        }
        _ => trend::last_day_line(bars),
    }
}

/// The newest closes of a custom series. It comes at its own pace, from ticks to a figure a
/// quarter, so what is drawn is its newest values however far apart, not the last day. A bar with
/// no value does not exist, so the shortest candle the series has gives exactly that: values far
/// apart are each a bar, and a busy feed shows its last day.
fn newest_of_a_series(
    fetch: impl Fn(Timeframe, u32) -> Result<Vec<Kline>, ProviderError>,
) -> Result<Vec<f32>, ProviderError> {
    let mut last = Ok(Vec::new());
    for timeframe in [
        DAY_CANDLE,
        Timeframe::DAY_1,
        Timeframe::WEEK_1,
        Timeframe::MONTH_1,
    ] {
        last = fetch(timeframe, DAY_CANDLES)
            .map(|bars| bars.iter().map(|bar| bar.close as f32).collect::<Vec<_>>());
        if last.as_ref().is_ok_and(|closes| closes.len() >= 2) {
            break;
        }
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market_core::DataSource;

    fn market(symbol: &str) -> InstrumentId {
        InstrumentId::new(DataSource::Binance, symbol)
    }

    /// No read here reaches a provider.
    fn no_candles(
        _: DataSource,
        _: &str,
        _: Timeframe,
        _: u32,
    ) -> Result<Vec<Kline>, ProviderError> {
        Ok(Vec::new())
    }

    #[test]
    fn a_market_is_read_once_while_it_is_being_read() {
        let loader = TrendLoader::new(7, no_candles);
        let now = Instant::now();
        let wanted = [market("BTCUSDT"), market("btcusdt"), market("ETHUSDT")];
        let claimed = loader.claim(&wanted, now);
        assert_eq!(claimed.len(), 2, "two spellings of one market are one read");
        assert!(loader.claim(&wanted, now).is_empty());
        assert!(
            loader.snapshot().is_empty(),
            "nothing is shown before it arrives"
        );
    }

    #[test]
    fn closes_are_shown_then_read_again_when_stale() {
        let loader = TrendLoader::new(7, no_candles);
        let btc = market("BTCUSDT");
        let now = Instant::now();
        loader.claim(std::slice::from_ref(&btc), now);
        let (_, initial) = loader.snapshot_with_revision();
        let read = Read {
            closes: vec![1.0, 2.0, 3.0],
            volume: None,
        };
        loader.finish(&btc.key(), Ok(read), now);
        let (shown, loaded) = loader.snapshot_with_revision();
        assert_ne!(initial, loaded);
        assert_eq!(loader.snapshot_with_revision().1, loaded);
        assert_eq!(
            shown.get(&btc.key()),
            Some(&Trend::Ready(vec![1.0, 2.0, 3.0]))
        );
        assert!(loader.claim(std::slice::from_ref(&btc), now).is_empty());
        let later = now + FRESH_FOR;
        assert_eq!(loader.claim(std::slice::from_ref(&btc), later).len(), 1);
        // The old closes stay on screen while the new ones are read, and survive a failed read.
        assert!(loader.snapshot().contains_key(&btc.key()));
        loader.finish(
            &btc.key(),
            Err(ProviderError::refused(
                local_charts_market_core::DataSource::Binance,
                "offline",
            )),
            later,
        );
        assert_eq!(
            loader.snapshot().get(&btc.key()),
            Some(&Trend::Ready(vec![1.0, 2.0, 3.0]))
        );
    }

    #[test]
    fn a_market_without_history_is_retried_later() {
        let loader = TrendLoader::new(7, no_candles);
        let market = market("NOPEUSDT");
        let now = Instant::now();
        loader.claim(std::slice::from_ref(&market), now);
        loader.finish(
            &market.key(),
            Err(ProviderError::refused(
                local_charts_market_core::DataSource::Binance,
                "unknown market",
            )),
            now,
        );
        assert_eq!(
            loader.snapshot().get(&market.key()),
            Some(&Trend::Unavailable)
        );
        assert!(loader.claim(std::slice::from_ref(&market), now).is_empty());
        assert_eq!(
            loader
                .claim(std::slice::from_ref(&market), now + RETRY_AFTER)
                .len(),
            1
        );
    }

    #[test]
    fn a_read_given_up_is_made_again_and_a_failed_one_forgotten_on_request() {
        let loader = TrendLoader::new(7, no_candles);
        let btc = market("BTCUSDT");
        let now = Instant::now();
        loader.claim(std::slice::from_ref(&btc), now);
        loader.release(&btc.key());
        assert_eq!(loader.claim(std::slice::from_ref(&btc), now).len(), 1);
        loader.finish(
            &btc.key(),
            Err(ProviderError::refused(
                local_charts_market_core::DataSource::Binance,
                "no key",
            )),
            now,
        );
        assert_eq!(loader.get(&btc.key()), Some(Trend::Unavailable));
        loader.forget_unavailable();
        assert_eq!(loader.get(&btc.key()), None);
        assert_eq!(loader.claim(std::slice::from_ref(&btc), now).len(), 1);
    }

    #[test]
    fn one_close_is_not_a_trend() {
        let loader = TrendLoader::new(7, no_candles);
        let market = market("BTCUSDT");
        let now = Instant::now();
        loader.claim(std::slice::from_ref(&market), now);
        let read = Read {
            closes: vec![5.0],
            volume: None,
        };
        loader.finish(&market.key(), Ok(read), now);
        assert_eq!(
            loader.snapshot().get(&market.key()),
            Some(&Trend::Unavailable)
        );
    }

    #[test]
    fn a_series_is_drawn_at_a_spacing_it_has() {
        let bar = |close: f64| Kline {
            open_time: 0,
            close_time: 0,
            open: close,
            high: close,
            low: close,
            close,
            volume: 0.0,
        };
        // Monthly candles refuse anything shorter.
        let monthly = |timeframe: Timeframe, _| {
            if timeframe == Timeframe::MONTH_1 {
                Ok(vec![bar(1.0), bar(2.0)])
            } else {
                Err(ProviderError::refused(DataSource::Custom, "unsupported"))
            }
        };
        assert_eq!(newest_of_a_series(monthly).unwrap(), [1.0, 2.0]);
        // Ticks over two days are two daily bars but many short ones: the short ones are drawn.
        let ticks = |timeframe: Timeframe, _| {
            Ok(if timeframe == Timeframe::DAY_1 {
                vec![bar(1.0), bar(3.0)]
            } else {
                vec![bar(1.0), bar(2.0), bar(3.0)]
            })
        };
        assert_eq!(newest_of_a_series(ticks).unwrap(), [1.0, 2.0, 3.0]);
    }

    #[test]
    fn a_session_that_has_just_opened_has_a_last_day() {
        fn first_candle(
            _: DataSource,
            _: &str,
            _: Timeframe,
            _: u32,
        ) -> Result<Vec<Kline>, ProviderError> {
            Ok(vec![Kline {
                open_time: 0,
                close_time: 899_999,
                open: 10.0,
                high: 11.0,
                low: 10.0,
                close: 11.0,
                volume: 1.0,
            }])
        }
        let loader = TrendLoader::last_day(first_candle);
        for source in [DataSource::Yahoo, DataSource::Binance] {
            let market = InstrumentId::new(source, "AAPL");
            let now = Instant::now();
            loader.claim(std::slice::from_ref(&market), now);
            let read = loader.read(&market);
            loader.finish(&market.key(), read, now);
            assert_eq!(
                loader.get(&market.key()),
                Some(Trend::Ready(vec![10.0, 11.0])),
                "{source:?}"
            );
        }
    }

    #[test]
    fn snapshot_is_reused_until_changed_and_slots_are_bounded() {
        let loader = TrendLoader::new(7, no_candles);
        let btc = market("BTCUSDT");
        let now = Instant::now();
        loader.claim(std::slice::from_ref(&btc), now);
        loader.finish(
            &btc.key(),
            Ok(Read {
                closes: vec![1.0, 2.0],
                volume: None,
            }),
            now,
        );
        let first = loader.snapshot();
        let second = loader.snapshot();
        assert!(Arc::ptr_eq(&first, &second));

        for index in 0..(MAX_SLOTS + 20) {
            let id = market(&format!("SYM{index}USDT"));
            loader.claim(
                std::slice::from_ref(&id),
                now + Duration::from_secs(index as u64 + 1),
            );
            loader.finish(
                &id.key(),
                Ok(Read {
                    closes: vec![1.0, 2.0],
                    volume: None,
                }),
                now + Duration::from_secs(index as u64 + 1),
            );
        }
        assert_eq!(lock(&loader.state).slots.len(), MAX_SLOTS);
        let after = loader.snapshot();
        assert!(!Arc::ptr_eq(&first, &after));
        assert!(after.len() <= MAX_SLOTS);
    }

    #[test]
    fn eviction_allows_a_reread_but_never_orphans_a_read_or_a_display() {
        let mut loader = TrendLoader::new(7, no_candles);
        loader.pool = Budget::new(0);
        let now = Instant::now();
        let first = market("first");
        loader.claim(std::slice::from_ref(&first), now);
        for i in 0..MAX_SLOTS {
            loader.claim(&[market(&format!("S{i}"))], now);
        }
        let mut window = display::Window::default();
        let (wake, calls) = crate::service::notify::counting::counter();
        window.begin(wake.clone());
        assert!(loader.claim(std::slice::from_ref(&first), now).is_empty());
        window.end();
        let held = loader
            .finish(
                &first.key(),
                Ok(Read {
                    closes: vec![1., 2.],
                    volume: None,
                }),
                now,
            )
            .unwrap();
        drop(held);
        loader.pool.trim();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        window.begin(wake.clone());
        assert!(loader.claim(std::slice::from_ref(&first), now).is_empty());
        let snapshot = loader.snapshot();
        window.end();
        loader.pool.trim();
        loader.claim(&[market("another")], now);
        assert!(loader.get(&first.key()).is_some());
        window.begin(wake);
        window.end();
        loader.pool.trim();
        assert!(loader.get(&first.key()).is_none());
        assert!(
            snapshot.contains_key(&first.key()),
            "the reader still owns this frame"
        );
        assert_eq!(loader.claim(&[first], now).len(), 1);
    }

    #[test]
    #[ignore = "Run in isolation because the synthetic server clock is process-wide"]
    fn lane_d2_terminal_formula_preview_keeps_the_same_span_as_its_legs() {
        use local_charts_market_core::market::{bucket::MOSCOW_ZONE, metatrader};
        metatrader::publish_clock(&MOSCOW_ZONE);
        let loader = TrendLoader::last_day(|_, _, _, _| {
            // Two quarter-hour bars either side of server midnight, Tuesday January 6.
            let midnight = 1_767_646_800_000;
            let quarter = 900_000;
            Ok([midnight - quarter, midnight]
                .into_iter()
                .enumerate()
                .map(|(i, open_time)| Kline {
                    open_time,
                    close_time: open_time + quarter - 1,
                    open: 1.0 + i as f64,
                    high: 2.0 + i as f64,
                    low: 1.0 + i as f64,
                    close: 2.0 + i as f64,
                    volume: 1.0,
                })
                .collect())
        });
        let direct = InstrumentId::new(DataSource::MetaTrader, "EURUSD");
        let formula = InstrumentId::new(DataSource::Formula, "MT5:EURUSD/MT5:GBPUSD");
        assert_eq!(
            formula.source.hours_market(&formula.symbol).0,
            DataSource::MetaTrader
        );
        assert_eq!(loader.read(&direct).unwrap().closes, vec![1.0, 2.0, 3.0]);
        assert_eq!(loader.read(&formula).unwrap().closes, vec![1.0, 2.0, 3.0]);
    }

    #[test]
    fn metatrader_zoned_listing_days_keep_the_trailing_24_hours() {
        use local_charts_market_core::market::bucket::{Grid, MOSCOW_ZONE};

        let grid = Grid::Zoned(&MOSCOW_ZONE);
        let hour = 3_600_000;
        let base = 1_767_564_000_000; // 2026-01-04T22:00:00Z (01:00 Mon in Moscow, Sun in UTC)
        let bars: Vec<Kline> = (0..12)
            .map(|i| Kline {
                open_time: base + i * hour,
                close_time: base + (i + 1) * hour - 1,
                open: i as f64,
                high: i as f64,
                low: i as f64,
                close: i as f64,
                volume: 1.0,
            })
            .collect();
        let mt = last_day_closes(
            DataSource::MetaTrader,
            MarketHours::ListingDays(grid),
            &bars,
        );
        let listing = last_day_closes(DataSource::Yahoo, MarketHours::ListingDays(grid), &bars);
        assert_eq!(mt, trend::last_day_line(&bars));
        assert_eq!(listing, trend::last_trading_day_line(&bars, grid));
        // Add a bar 21 hours before the newest close (Sunday afternoon in Moscow), so the trailing
        // 24h line includes 99.0 while the Moscow trading day (starting Monday 00:00) excludes it.
        let mut extended = vec![Kline {
            open_time: base - 10 * hour,
            close_time: base - 9 * hour - 1,
            open: 99.0,
            high: 99.0,
            low: 99.0,
            close: 99.0,
            volume: 1.0,
        }];
        extended.extend(bars);
        let mt = last_day_closes(
            DataSource::MetaTrader,
            MarketHours::ListingDays(grid),
            &extended,
        );
        let listing = last_day_closes(DataSource::Yahoo, MarketHours::ListingDays(grid), &extended);
        assert_eq!(mt, trend::last_day_line(&extended));
        assert_eq!(listing, trend::last_trading_day_line(&extended, grid));
        assert_ne!(mt, listing);
    }
}
