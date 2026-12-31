//! The connection to Trader Workstation or IB Gateway that Interactive Brokers charts are read
//! through: where it listens, saved in the store (`ibkr.connection`, this computer only) and kept
//! in memory for the gateway to read.
//!
//! The program holds the sign-in to Interactive Brokers; the app has no key for it. IBKR Desktop,
//! which is asked where neither runs, wants an access token of its own ([`desktop`]).

#[allow(unused_imports, reason = "Public worker interface for the panel host")]
pub use super::wiring::gateway::book;
#[allow(unused_imports, reason = "Exposed for the separate trading panel host")]
pub(crate) use super::wiring::gateway::option_chain;

pub mod desktop;
pub(crate) mod forming;
pub(crate) mod preview;
pub(crate) use super::wiring::gateway::LivePrice;
#[expect(
    unused_imports,
    reason = "The 2.0 demand planner is assembled separately"
)]
pub(crate) use super::wiring::gateway::futures_table;
pub use super::wiring::gateway::{Activity, CONNECTION_KEY, Connection, MAX_RESERVED_LINES};
pub(crate) use super::wiring::gateway::{ChartLink, GatewayState, Listed, LiveFeed};
use crate::store::Store;
use local_charts_market::error::{ErrorKind, ProviderError};
pub(crate) use local_charts_market::names_another_session;
use local_charts_market::ports::gateway::ticker;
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

/// Continuous futures use windows ending now. From one hour through one day, show
/// the newest sessions before the full history, including when reopening an empty
/// chart after a lost connection. Let the caller keep its own reload policy.
pub(crate) fn first_continuous_count(
    symbol: &VenueSymbol,
    tf: Timeframe,
    count: u32,
) -> Option<u32> {
    const SCREEN: u32 = 150;
    (symbol.source() == DataSource::Ibkr
        && DataSource::Ibkr.is_continuous_future(symbol.as_str())
        && (Timeframe::HOUR_1.nominal_ms()..=Timeframe::DAY_1.nominal_ms())
            .contains(&tf.nominal_ms())
        && count > SCREEN)
        .then_some(SCREEN)
}

/// Paint the newest whole weekly or monthly buckets as soon as one history
/// page arrives. The normal refresh can reuse this page while filling the
/// older end. Never open a stream just to show an initial slice.
///
/// A continuous future has no pages, only windows that end now, so its chart of an hour or more
/// begins with a short one: one request more, unless its window is already held.
pub(crate) fn first_history(
    symbol: &VenueSymbol,
    tf: Timeframe,
    count: u32,
) -> Option<Result<Vec<Kline>, ProviderError>> {
    const PAGE: usize = 2_000;
    if let Some(first) = first_continuous_count(symbol, tf, count) {
        return Some(super::fetch_candles(&CandleRequest::latest(
            symbol,
            tf,
            first as usize,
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

/// The reader of the person's accounts, off until it is switched on. It cannot trade.
pub fn account_reader(
    notify: crate::service::notify::Notify,
) -> Box<dyn crate::trading::ibkr::port::AccountReader> {
    Box::new(super::wiring::gateway_trading::GatewayReader::new(notify))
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

/// Set once Settings ▸ Market Data ▸ Interactive Brokers successfully tests a connection.
static TESTED_CONNECTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn note_connected() {
    #[cfg(not(test))]
    TESTED_CONNECTED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Frame-safe runtime check for IBKR credentials/connections learned without writing SQLite.
pub fn is_runtime_configured() -> bool {
    TESTED_CONNECTED.load(std::sync::atomic::Ordering::Relaxed) || desktop::has_token()
}

/// Whether the user has saved an IBKR TWS/Gateway or IBKR Desktop configuration in `store`.
pub fn is_connection_configured_in(store: &Store) -> bool {
    if store
        .setting::<Connection>(CONNECTION_KEY)
        .is_some_and(|c| c.is_configured())
    {
        return true;
    }
    if store
        .setting::<desktop::Settings>(desktop::SETTINGS_KEY)
        .is_some_and(|s| s.port.is_some() || !s.certificate.is_empty())
    {
        return true;
    }
    desktop::has_token()
}

/// The agent is a separate process. Pick its client id before loading the
/// same read-only settings the desktop uses.
#[cfg(windows)]
pub(crate) fn load_for_alerts(store: &Store) {
    super::wiring::gateway::alert_agent();
    load(store);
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
    super::wiring::gateway().live_feed(&ticker(symbol), reader, wake)
}

/// How the program stands, from what is known here; `None` while it is being connected to.
pub(crate) fn state() -> Option<GatewayState> {
    super::wiring::tws_gateway().state()
}

/// How many more socket markets can be followed before one now followed is given up.
/// IBKR Desktop polls snapshots and has no live socket lines to lend.
pub(crate) fn room() -> usize {
    if reads_desktop() {
        return 0;
    }
    super::wiring::tws_gateway().room()
}

/// How many requests for candles could be sent now without one waiting for its turn.
pub(crate) fn history_room() -> usize {
    if reads_desktop() {
        return 0;
    }
    super::wiring::tws_gateway().history_room()
}

/// When the program last sent an update for the candles `base` of `symbol`, of its own accord.
pub(crate) fn bars_updated(symbol: &VenueSymbol, base: Timeframe) -> Option<i64> {
    if reads_desktop() {
        return None;
    }
    super::wiring::tws_gateway().bars_updated(symbol, base)
}

/// What the program says `symbol` is, asked once in a session. Blocks on the first ask.
pub(crate) fn listed(symbol: &str) -> Option<Listed> {
    if reads_desktop() {
        return None;
    }
    super::wiring::tws_gateway().listed(&ticker(symbol))
}

/// Whether `symbol` trades at `now_ms` in the hours it is asked for; `None` where they are not known.
pub(crate) fn is_trading(symbol: &VenueSymbol, now_ms: i64) -> Option<bool> {
    use local_charts_market_core::market::bucket::Grid;
    use local_charts_market_core::market::ibkr_listing::{self, Kind};
    let Some(listing) = ibkr_listing::parse(symbol.as_str()) else {
        return Some(symbol.grid().is_trading(now_ms));
    };
    if let Some(schedule) = listing.schedule() {
        return Some(schedule.is_open(now_ms));
    }
    match listing.grid() {
        Grid::Utc if listing.kind != Kind::Crypto => None,
        grid => Some(grid.is_market_open(now_ms)),
    }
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
