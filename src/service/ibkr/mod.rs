//! The connection to Trader Workstation or IB Gateway that Interactive Brokers charts are read
//! through: where it listens, saved in the store (`ibkr.connection`, this computer only) and kept
//! in memory for the gateway to read.
//!
//! The program holds the sign-in to Interactive Brokers; the app has no key for it.

pub(crate) mod preview;
pub(crate) use super::wiring::gateway::ChartLink;
pub use super::wiring::gateway::{Activity, CONNECTION_KEY, Connection, MAX_RESERVED_LINES};
use crate::store::Store;
use local_charts_market::error::{ErrorKind, ProviderError};
use local_charts_market::venue::candles::CandleRequest;
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol};

/// Paint the newest whole weekly or monthly buckets as soon as one history
/// page arrives. The normal refresh can reuse this page while filling the
/// older end. Never open a stream just to show an initial slice.
pub(crate) fn first_history(
    symbol: &VenueSymbol,
    tf: Timeframe,
    count: u32,
) -> Option<Result<Vec<Kline>, ProviderError>> {
    const PAGE: usize = 2_000;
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

/// Reading this local meter never connects or requests any data.
pub fn activity() -> Activity {
    super::wiring::gateway().activity()
}

/// Reads the saved connection; the one to use from now on. Call at launch.
pub fn load(store: &Store) {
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
