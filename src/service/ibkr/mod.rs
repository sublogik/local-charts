//! The connection to Trader Workstation or IB Gateway that Interactive Brokers charts are read
//! through: where it listens, saved in the store (`ibkr.connection`, this computer only) and kept
//! in memory for the gateway to read.
//!
//! The program holds the sign-in to Interactive Brokers; the app has no key for it. IBKR Desktop,
//! which is asked where neither runs, wants an access token of its own ([`desktop`]).

pub mod desktop;
pub(crate) mod preview;
#[cfg(test)]
pub(crate) use super::wiring::gateway::LivePrice;
pub use super::wiring::gateway::{Activity, CONNECTION_KEY, Connection, MAX_RESERVED_LINES};
pub(crate) use super::wiring::gateway::{ChartLink, LiveFeed};
use crate::store::Store;
use local_charts_market::error::{ErrorKind, ProviderError};
use local_charts_market::venue::candles::CandleRequest;
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol};

/// The day session of a 24-hour chart. The nights are a second request on another venue, which can
/// take many seconds to answer or never do, so the chart shows these while it waits for the rest.
/// The stream this opens is the one the full read uses. `None` where the chart is one read.
pub(crate) fn day_session_first(
    symbol: &VenueSymbol,
    tf: Timeframe,
    count: u32,
) -> Option<Result<Vec<Kline>, ProviderError>> {
    if symbol.source() != DataSource::Ibkr
        || symbol.session() != SessionMode::Hours24
        || !tf.is_intraday()
        || local_charts_market_core::market::ibkr_listing::parse(symbol.as_str()).is_some()
    {
        return None;
    }
    let day = symbol.clone().in_session(SessionMode::Extended);
    Some(super::fetch_candles(&CandleRequest::latest(
        &day,
        tf,
        count as usize,
    )))
}

/// Paint the newest whole weekly or monthly buckets as soon as one history
/// page arrives. The normal refresh can reuse this page while filling the
/// older end. Never open a stream just to show an initial slice.
///
/// A continuous future has no pages, only windows that end now, so its chart of two hours or more
/// begins with a short one. Below that both are so few days that one request is sooner.
pub(crate) fn first_history(
    symbol: &VenueSymbol,
    tf: Timeframe,
    count: u32,
) -> Option<Result<Vec<Kline>, ProviderError>> {
    const PAGE: usize = 2_000;
    const SCREEN: usize = 150;
    if DataSource::Ibkr == symbol.source()
        && DataSource::Ibkr.is_continuous_future(symbol.as_str())
        && (Timeframe::HOUR_2.nominal_ms()..=Timeframe::DAY_1.nominal_ms())
            .contains(&tf.nominal_ms())
        && count as usize > SCREEN
    {
        return Some(super::fetch_candles(&CandleRequest::latest(
            symbol, tf, SCREEN,
        )));
    }
    if symbol.source() != DataSource::Ibkr || ![Timeframe::WEEK_1, Timeframe::MONTH_1].contains(&tf)
    {
        return None;
    }
    let plan = symbol.plan(tf)?;
    if plan.base() != Timeframe::DAY_1 || plan.base_count(count as usize) <= PAGE {
        return None;
    }
    let end = crate::clock::now_ms().saturating_add(1);
    let request = CandleRequest::between(symbol, Timeframe::DAY_1, 0, end, PAGE);
    Some(super::fetch_candles(&request).and_then(|daily| {
        let rows = plan.shape(daily, PAGE, count as usize);
        if rows.is_empty() {
            Err(ProviderError::new(DataSource::Ibkr, ErrorKind::NoData))
        } else {
            Ok(rows)
        }
    }))
}

/// Whether the prices come from IBKR Desktop now. Reads memory only.
pub(crate) fn reads_desktop() -> bool {
    super::wiring::gateway().road() == super::wiring::ibkr::Road::Desktop
}

/// The market of the chart the person works with: its candles are read before the others'.
pub(crate) fn focus(symbol: &str) {
    super::wiring::gateway().focus(&local_charts_market::ports::gateway::ticker(symbol));
}

/// Reading this local meter never connects or requests any data.
pub fn activity() -> Activity {
    super::wiring::gateway().activity()
}

/// Reads the saved connection; the one to use from now on. Call at launch.
pub fn load(store: &Store) {
    desktop::load(store);
    preview::enable(store.setting(preview::SETTING).unwrap_or(false));
    apply(store.setting(CONNECTION_KEY).unwrap_or_default());
}

/// Uses `connection` from now on. A new one is tried at the next request.
pub fn apply(connection: Connection) {
    if super::wiring::gateway::configure(connection) {
        preview::clear_memory();
    }
}

/// Both calls read local state. No frame ever probes a port or waits for TWS.
pub(crate) fn search_state() -> (u64, std::time::Duration) {
    let gateway = super::wiring::gateway();
    (gateway.generation(), gateway.search_delay())
}

pub(crate) fn cached_symbols(
    query: &str,
) -> Option<(Vec<local_charts_market::venue::search::SearchResult>, bool)> {
    let (found, complete) = super::for_source(DataSource::Ibkr)
        .search()
        .cached_tickers(query)?;
    Some((super::discovery::rank::settle(found), complete))
}

/// Preloading uses an existing socket only, never a connection probe.
pub(crate) fn connected_generation() -> Option<u64> {
    super::wiring::gateway().connected_generation()
}

/// What the Gateway sends for a market a chart of the tab `reader` shows, as it comes.
pub(crate) fn live_feed(
    symbol: &str,
    reader: u64,
    wake: impl FnOnce() -> super::notify::Notify,
) -> LiveFeed {
    super::wiring::gateway().live_feed(symbol, reader, wake)
}

/// How late a price is that the account has no live data for: a quarter of an hour, and ten
/// minutes from the futures exchanges.
pub(crate) fn delay_of(symbol: &str) -> std::time::Duration {
    use local_charts_market_core::market::ibkr_listing::{self, Kind};
    let futures = ibkr_listing::parse(symbol)
        .is_some_and(|listing| matches!(listing.kind, Kind::Future | Kind::ContinuousFuture));
    std::time::Duration::from_secs(if futures { 600 } else { 900 })
}

/// All tabs and windows share this one observation and one possible probe.
/// A reconnect never waits behind the chart loads it is meant to release.
pub(crate) fn chart_link(notify: impl FnOnce() -> super::notify::Notify) -> ChartLink {
    static CHECK: super::work_queue::WorkQueue = super::work_queue::WorkQueue::new(1);
    let gateway = super::wiring::gateway();
    let (status, probe) = gateway.chart_link(std::time::Instant::now());
    if probe {
        let wake = notify();
        CHECK.submit(move || {
            gateway.probe_link();
            wake.notify();
        });
    }
    status
}
