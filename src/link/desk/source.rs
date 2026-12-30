//! Where the desk gets its data: the functions the desktop's own charts use, and nothing else of the
//! app. `layout_tests` holds `link` to that list.

use crate::model::link::GatewayStatus;
use crate::service::discovery::names;
use crate::service::ibkr::{ChartLink, GatewayState, Listed, LiveFeed};
use crate::service::notify::Notify;
use crate::service::{chart_series, ibkr, work_queue};
use local_charts_market::error::ProviderError;
use local_charts_market::venue::search::SearchResult;
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// A desk's number as a reader of live prices, for good its own: a line keeps the first handle a number
/// came with, so a desk with the number of one that ended would never be woken. A tab's is never as large.
pub(super) fn new_reader() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1 << 63);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Which workers a job runs on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Lane {
    Candles,
    /// The nights of a series that already shows its day session.
    Nights,
    Older,
    Search,
    /// What a market is called.
    Listed,
}

/// What the program says of a market now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Heard {
    pub feed: LiveFeed,
    /// When the program last updated its bars of its own accord.
    pub bars_ms: Option<i64>,
}

/// A cached window can be useful even when the Gateway could not refresh it.
pub(crate) struct Reading {
    pub candles: Vec<Kline>,
    pub age: Duration,
    pub stale: bool,
}

impl From<Vec<Kline>> for Reading {
    fn from(candles: Vec<Kline>) -> Self {
        Self {
            candles,
            age: Duration::ZERO,
            stale: false,
        }
    }
}

/// The desktop's market data, as the desk uses it. The first five block and are called on workers.
pub(crate) trait Source: Send + Sync + 'static {
    /// The newest candles; `restored` when they are read again because the connection came back.
    fn latest(
        &self,
        market: &VenueSymbol,
        timeframe: Timeframe,
        restored: Option<std::time::Instant>,
    ) -> Result<Reading, ProviderError>;
    /// The part of a slow series that can be shown while the rest is read.
    fn first(
        &self,
        market: &VenueSymbol,
        timeframe: Timeframe,
    ) -> Option<Result<Vec<Kline>, ProviderError>>;
    /// The candles before `end_ms`.
    fn older(
        &self,
        market: &VenueSymbol,
        timeframe: Timeframe,
        end_ms: i64,
    ) -> Result<Vec<Kline>, ProviderError>;
    fn search(&self, query: &str) -> Result<Vec<SearchResult>, ProviderError>;
    /// What the program says the market is.
    fn listed(&self, market: &VenueSymbol) -> Option<Listed>;

    /// What the desktop calls the market, from what it knows already.
    fn known_name(&self, market: &VenueSymbol) -> Option<String>;
    /// How long the next search would wait for its turn.
    fn search_delay(&self) -> Duration;
    /// Whether older candles can be had at `timeframe`.
    fn pages_back(&self, timeframe: Timeframe) -> bool;
    /// Follows the live price of `market`: asking is what keeps it coming.
    /// `reader` is the desk's number.
    fn hear(&self, market: &VenueSymbol, timeframe: Timeframe, reader: u64, wake: &Notify)
    -> Heard;
    /// The connection to the program, looked after as a chart does.
    fn link(&self, wake: &Notify) -> ChartLink;
    /// `None` while it is being connected to.
    fn state(&self) -> Option<GatewayStatus>;
    /// How many more markets can be followed before one of the desktop's is given up.
    fn room(&self) -> usize;
    /// How many requests for candles could be sent now without one waiting for its turn.
    fn history_room(&self) -> usize;
    fn is_trading(&self, market: &VenueSymbol, now_ms: i64) -> Option<bool>;
    fn run(&self, lane: Lane, market: &str, job: Box<dyn FnOnce() + Send>);
    fn now_ms(&self) -> i64;
}

/// The desktop's own.
pub(crate) struct Desktop;

impl Source for Desktop {
    fn latest(
        &self,
        market: &VenueSymbol,
        timeframe: Timeframe,
        restored: Option<std::time::Instant>,
    ) -> Result<Reading, ProviderError> {
        crate::service::fetch_klines_since(
            market,
            timeframe,
            chart_series::INITIAL_CANDLES,
            restored.map(chart_series::Reload::Restored),
        )
        .map(|live| Reading {
            candles: live.candles,
            age: live.age,
            stale: live.stale,
        })
    }

    fn first(
        &self,
        market: &VenueSymbol,
        timeframe: Timeframe,
    ) -> Option<Result<Vec<Kline>, ProviderError>> {
        ibkr::day_session_first(market, timeframe, chart_series::INITIAL_CANDLES)
    }

    fn older(
        &self,
        market: &VenueSymbol,
        timeframe: Timeframe,
        end_ms: i64,
    ) -> Result<Vec<Kline>, ProviderError> {
        // As many as one message holds. The desktop's own page is five of them, and all but the newest
        // would be read again with the phone's next. The Gateway shares what both ask for.
        chart_series::older(market, timeframe, end_ms, super::PAGE)
    }

    fn search(&self, query: &str) -> Result<Vec<SearchResult>, ProviderError> {
        crate::service::search(DataSource::Ibkr, query)
    }

    fn listed(&self, market: &VenueSymbol) -> Option<Listed> {
        ibkr::listed(market.as_str())
    }

    fn known_name(&self, market: &VenueSymbol) -> Option<String> {
        names::stock_company(DataSource::Ibkr, market.as_str())
    }

    fn search_delay(&self) -> Duration {
        ibkr::search_state().1
    }

    fn pages_back(&self, timeframe: Timeframe) -> bool {
        crate::service::pages_back(DataSource::Ibkr, timeframe)
    }

    fn hear(
        &self,
        market: &VenueSymbol,
        timeframe: Timeframe,
        reader: u64,
        wake: &Notify,
    ) -> Heard {
        let feed = ibkr::live_feed(market.as_str(), reader, || wake.clone());
        let base = market.plan(timeframe).map_or(timeframe, |plan| plan.base());
        Heard {
            feed,
            bars_ms: ibkr::bars_updated(market, base),
        }
    }

    fn link(&self, wake: &Notify) -> ChartLink {
        ibkr::chart_link(|| wake.clone())
    }

    fn state(&self) -> Option<GatewayStatus> {
        ibkr::state().map(|state| match state {
            GatewayState::Unknown => GatewayStatus::Unknown,
            GatewayState::Connected => GatewayStatus::Connected,
            GatewayState::Closed => GatewayStatus::Closed,
            GatewayState::SignedOut => GatewayStatus::SignedOut,
        })
    }

    fn room(&self) -> usize {
        ibkr::room()
    }

    fn history_room(&self) -> usize {
        ibkr::history_room()
    }

    fn is_trading(&self, market: &VenueSymbol, now_ms: i64) -> Option<bool> {
        ibkr::is_trading(market, now_ms)
    }

    fn run(&self, lane: Lane, market: &str, job: Box<dyn FnOnce() + Send>) {
        // A worker of its own: a name is never waited for in front of candles.
        static LISTED: work_queue::WorkQueue = work_queue::WorkQueue::new(1);
        match lane {
            Lane::Listed => LISTED.submit(job),
            Lane::Candles => work_queue::submit_for_market(DataSource::Ibkr, market, job),
            Lane::Nights => work_queue::submit_for_nights(job),
            Lane::Older => work_queue::submit_for_older(DataSource::Ibkr, market, job),
            Lane::Search => drop(work_queue::start_search(DataSource::Ibkr, None, job)),
        }
    }

    fn now_ms(&self) -> i64 {
        crate::clock::now_ms()
    }
}
