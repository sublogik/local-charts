//! `ports::gateway` on the real program: Trader Workstation or IB Gateway, on this computer or
//! another the person names, through its API socket (`ibapi`, the blocking client).
//!
//! The program is the one signed in to Interactive Brokers; the app holds no key or password and
//! only needs to be let in (the program's API setting, and its trusted address). Everything the
//! program does in its own words (pacing violations, no market data subscription) comes back as
//! `gateway::Error` for the venue to word.
//!
//! One connection serves every chart. The newest bars of a chart are kept current from one
//! `keepUpToDate` request per chart (`bars::Live`) instead of asked again every few seconds, which
//! the program would refuse as identical requests inside fifteen seconds.

mod activity;
mod bars;
#[allow(dead_code, reason = "The panel host is integrated separately")]
pub mod book;
#[cfg(test)]
pub(crate) mod chart_fixture;
mod config;
mod continuous;
mod daily;
#[cfg(test)]
mod fake_tests;
#[cfg(test)]
pub(crate) mod fake_tws;
mod futures;
#[cfg(test)]
mod futures_bench;
pub(crate) mod futures_table;
#[cfg(test)]
mod futures_tests;
#[cfg(test)]
mod futures_week;
#[cfg(test)]
mod live_tests;
mod lookup;
pub(in crate::service) mod news;
pub(crate) mod option_chain;
mod options;
mod pacing;
#[cfg(test)]
mod phone_tests;
mod recovery;
mod scanner;
#[cfg(test)]
mod stocks_bench;
#[cfg(test)]
mod stocks_tests;
#[allow(
    dead_code,
    reason = "Consumed by the IBKR reader when panels are mounted"
)]
pub(crate) mod ticket;
mod ticks;

// What `super::desktop` reads as this gateway does.
pub(super) use bars::is_trading_now;
pub(crate) use lookup::Listed;
pub(super) use lookup::{Directory, PAXOS_CRYPTO, normalize_search_query, parse_fx_pair};
use recovery::Stamp;
pub(crate) use recovery::{ChartLink, GatewayState};
pub(super) use scanner::{code as scan_code, spec as scan_spec};
pub(crate) use ticks::{LiveFeed, LivePrice};

pub use activity::Activity;
use activity::{Kind, Meter, Request};
pub(crate) use config::current as preview_connection;
pub use config::{Connection, KEY as CONNECTION_KEY, MAX_RESERVED_LINES};

use ibapi::RateLimiter;
use ibapi::client::blocking::Client;
use ibapi::market_data::MarketDataType;
use local_charts_market::ports::gateway::{
    Bar, BarsRequest, Error, Gateway, OptionMark, Priced, Share,
};
use local_charts_market_core::lock::lock;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The ids this app connects as, one per window of the program it may be sharing it with. The
/// program refuses an id another connection holds, so the next is tried.
const CLIENT_IDS: std::ops::Range<i32> = 4300..4310;

/// Set once in the separate, read-only alert program before starting any feed.
static ALERT_AGENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(windows)]
pub(crate) fn alert_agent() {
    ALERT_AGENT.store(true, Ordering::Release);
}

fn market_client_ids(agent: bool) -> std::ops::Range<i32> {
    if agent { 4310..4311 } else { CLIENT_IDS }
}

#[test]
fn the_agent_never_falls_back_to_a_desktop_client_id() {
    let agent = market_client_ids(true);
    assert_eq!(agent.len(), 1);
    assert!(market_client_ids(false).all(|id| !agent.contains(&id)));
}

/// How long a failed connection is believed before another is tried.
const RETRY_AFTER: Duration = Duration::from_secs(4);

/// An already held window for a passive chart preview. Never attempts a connection.
pub(crate) fn continuous_preview(
    ticker: &str,
    length: local_charts_market_core::Timeframe,
    feed: local_charts_market::ports::gateway::BarFeed,
    epoch: u64,
    now: i64,
    count: usize,
) -> Option<(i64, Vec<Bar>)> {
    #[cfg(test)]
    if let Some(gateway) = chart_fixture::roll_gateway(ticker) {
        return gateway
            .continuous
            .preview(ticker, length, feed, epoch, now, count);
    }
    super::gateway()
        .tws()
        .continuous
        .preview(ticker, length, feed, epoch, now, count)
}

/// Makes `connection` the one the gateway reaches the program by. Returns whether it changed.
pub fn configure(connection: Connection) -> bool {
    config::set(connection)
}

enum Link {
    Idle,
    Up {
        client: Arc<Client>,
        stamp: Stamp,
        address: String,
        wanted: Connection,
    },
    Down {
        since: Instant,
        why: Error,
        wanted: Connection,
    },
}

/// The market data connection's share of what the program takes; see `message_rate`.
struct Messages(RateLimiter);

impl Default for Messages {
    fn default() -> Self {
        Self(super::message_rate::market_data())
    }
}

#[derive(Default)]
pub struct TwsGateway {
    books: Mutex<book::Access>,
    /// A connection fixed for this gateway, which the setting does not change (tests).
    pinned: Option<Connection>,
    link: Mutex<Option<Link>>,
    watch: recovery::Watch,
    taken: recovery::Taken,
    symbol_search: Mutex<lookup::Search>,
    // Never hold this mutex while using the socket, including on cache misses.
    directory: Mutex<lookup::Directory>,
    daily: daily::Pages,
    continuous: continuous::Windows,
    /// Winning front-contract `con_id` from the last whole back-adjusted continuous stitch,
    /// so tail refreshes keep reading the rolled-into delivery during the pre-expiry roll window.
    front_leg: Mutex<HashMap<bars::LiveKey, i32>>,
    live: Arc<Mutex<HashMap<bars::LiveKey, Arc<bars::Live>>>>,
    lines: ticks::Lines,
    pub(crate) alert_prices: crate::service::alert::gateway::Routes,
    meter: Meter,
    messages: Messages,
    // Serialize chains separately from watchlists and live chart requests.
    option_batch: Mutex<()>,
    stock_quote: Mutex<()>,
    /// One opening request per feed. Other charts wait only for an identical opening.
    opening: Mutex<HashMap<bars::LiveKey, std::sync::Weak<Mutex<()>>>>,
    patience: bars::Patience,
    details: Mutex<HashMap<String, lookup::Details>>,
    /// Bumped whenever the connection is reset or switched to another endpoint so cached symbol
    /// searches never bleed across connections (without taking `symbol_search` under `link`).
    generation: AtomicU64,
}

impl Drop for TwsGateway {
    fn drop(&mut self) {
        self.stop_live();
    }
}

impl TwsGateway {
    pub fn activity(&self) -> Activity {
        self.meter.snapshot()
    }

    fn forget_pages(&self) {
        self.daily.clear();
        self.continuous.renew();
        lock(&self.front_leg).clear();
    }

    fn stop_live(&self) {
        self.forget_pages();
        self.lines.stop();
        for (_, live) in lock(&self.live).drain() {
            live.stop();
        }
    }

    /// Clears state tied to the previous connection or endpoint. Never locks `symbol_search` so
    /// callers holding `symbol_search` during a reconnect cannot deadlock; `search` observes the
    /// bumped generation instead.
    fn reset(&self) {
        self.stop_live();
        self.taken.forget();
        lock(&self.details).clear();
        lock(&self.directory).clear();
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    /// Drops everything read so far: another program is asked from now on.
    pub(super) fn forget(&self) {
        self.reset();
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// A gateway that reaches the program by `connection` whatever the setting says.
    #[cfg(test)]
    pub(super) fn at(connection: Connection) -> Self {
        let mut gateway = Self::default();
        gateway.pinned = Some(connection);
        gateway
    }

    /// A gateway pinned to a loopback port with a deterministic test clock.
    #[cfg(test)]
    pub(crate) fn at_test_clock(port: u16, now_ms: fn() -> i64) -> Arc<Self> {
        let mut gateway = Self::at(Connection {
            host: "127.0.0.1".to_owned(),
            port: Some(port),
            reserved_lines: 0,
        });
        gateway.patience.now_ms = now_ms;
        Arc::new(gateway)
    }

    /// Let a picker defer scheduling during the matching-symbol cooldown.
    /// A new keystroke then supersedes the old one before it reaches a worker.
    pub(crate) fn search_delay(&self) -> Duration {
        self.directory
            .try_lock()
            .ok()
            .and_then(|index| index.last_sent)
            .map_or(Duration::ZERO, |sent| {
                Duration::from_secs(1).saturating_sub(sent.elapsed())
            })
    }

    fn wanted(&self) -> Connection {
        self.pinned.clone().unwrap_or_else(config::current)
    }

    /// The live price of `ticker` for the tab `reader`; see [`ticks::feed`].
    pub(crate) fn live_feed(
        self: &Arc<Self>,
        ticker: &str,
        reader: u64,
        wake: impl FnOnce() -> crate::service::notify::Notify,
    ) -> LiveFeed {
        ticks::feed(self, ticker, reader, wake)
    }

    /// How many requests for candles could be sent now without one waiting for its turn.
    pub(crate) fn history_room(&self) -> usize {
        self.meter
            .pace
            .spare(pacing::open_limit(self.wanted().reserved_lines()))
    }

    /// Called on the provider queue when there is no chart to open the connection.
    #[cfg(not(test))]
    pub(crate) fn prepare_alerts(&self) {
        let _ = self.client();
    }

    /// The connection, made if there is none or the setting changed.
    fn client(&self) -> Result<Arc<Client>, Error> {
        let wanted = self.wanted();
        let mut link = lock(&self.link);
        match link.as_mut() {
            Some(Link::Up {
                client,
                stamp,
                wanted: held,
                ..
            }) if *held == wanted => {
                let current = Stamp::read(client);
                if current != *stamp {
                    // A new API transport or 1101 needs new subscriptions.
                    // 1102 keeps the valid subscriptions. Only refresh views
                    // and finite history pages in that case.
                    if current.invalidates_streams(*stamp) {
                        self.reset();
                    } else if !current.lost {
                        self.forget_pages();
                    }
                    *stamp = current;
                    if current.lost {
                        self.watch.offline();
                    } else if client.is_connected() {
                        self.watch.restored();
                    }
                }
                return Ok(client.clone());
            }
            Some(Link::Down {
                since,
                why,
                wanted: held,
            }) if *held == wanted && since.elapsed() < RETRY_AFTER => return Err(why.clone()),
            _ => {}
        }
        // Retire everything belonging to the previous endpoint before a
        // replacement client is allowed to serve even a cache hit.
        let replacing = link.is_some();
        if matches!(link.as_ref(), Some(Link::Up { .. })) {
            self.reset();
        }
        *link = Some(Link::Idle);
        match connect(&wanted, &self.messages) {
            Ok((client, address)) => {
                self.meter.connected();
                let client = Arc::new(client);
                let stamp = Stamp::read(&client);
                if stamp.lost {
                    self.watch.offline();
                } else if replacing {
                    self.watch.restored();
                } else {
                    self.watch.up();
                }
                *link = Some(Link::Up {
                    client: client.clone(),
                    stamp,
                    address,
                    wanted,
                });
                Ok(client)
            }
            Err(why) => {
                self.watch.offline();
                *link = Some(Link::Down {
                    since: Instant::now(),
                    why: why.clone(),
                    wanted,
                });
                Err(why)
            }
        }
    }

    /// Forgets a connection that is gone for good, so that the next call makes another.
    fn lost(&self, client: &Arc<Client>) {
        let mut link = lock(&self.link);
        if matches!(link.as_ref(), Some(Link::Up { client: held, .. }) if Arc::ptr_eq(held, client))
        {
            *link = Some(Link::Idle);
            self.watch.offline();
            self.reset();
        }
    }

    fn connected_client(&self) -> Result<Arc<Client>, Error> {
        let mut client = self.client()?;
        // The library reconnects a lost connection by itself, up to twenty times with growing
        // pauses, and a request made meanwhile waits for it: minutes in which the chart only
        // spins. A connection that is not up is dropped, which ends that reconnecting, and made
        // again here: at once if the program is back, else an answer that it is not running.
        if !client.is_connected() {
            self.lost(&client);
            client = self.client()?;
        }
        if !client.is_connected() || Stamp::read(&client).lost {
            return Err(Error::Disconnected);
        }
        Ok(client)
    }

    fn call<T>(
        &self,
        ask: impl FnOnce(&Arc<Client>) -> Result<T, ibapi::Error>,
    ) -> Result<T, Error> {
        self.dispatch(Kind::Lookup, ask).map(|(value, _)| value)
    }

    fn dispatch<T>(
        &self,
        kind: Kind,
        ask: impl FnOnce(&Arc<Client>) -> Result<T, ibapi::Error>,
    ) -> Result<(T, Request), Error> {
        self.meter.check(kind)?;
        let client = self.connected_client()?;
        let request = self.meter.begin(kind);
        ask(&client).map(|value| (value, request)).map_err(|error| {
            if matches!(
                error,
                ibapi::Error::ConnectionFailed | ibapi::Error::Shutdown
            ) {
                self.lost(&client);
            }
            self.meter.record(wire_error(error, || self.address()))
        })
    }

    /// Whether there is a connection and it is up: what a wait for an answer checks, to stop
    /// waiting for a program that is gone.
    pub(crate) fn connected_generation(&self) -> Option<u64> {
        let wanted = self.wanted();
        let link = self.link.try_lock().ok()?;
        matches!(link.as_ref(), Some(Link::Up { client, wanted: active, .. })
            if *active == wanted && client.is_connected() && !Stamp::read(client).lost)
        .then(|| self.generation())
    }

    fn is_up(&self) -> bool {
        matches!(lock(&self.link).as_ref(), Some(Link::Up { client, .. }) if client.is_connected() && !Stamp::read(client).lost)
    }

    /// Where the program answers, while it does. Asks nothing, and does not wait for a connection
    /// being made.
    pub(crate) fn found_at(&self) -> Option<String> {
        match self.link.try_lock().ok()?.as_ref() {
            Some(Link::Up {
                client, address, ..
            }) if client.is_connected() => Some(address.clone()),
            _ => None,
        }
    }

    fn address(&self) -> String {
        match lock(&self.link).as_ref() {
            Some(Link::Up { address, .. }) => address.clone(),
            _ => self.wanted().addresses().join(", "),
        }
    }
}

impl Gateway for TwsGateway {
    fn check(&self) -> Result<(), Error> {
        self.connected_client().map(|_| ())
    }

    fn bars(&self, request: &BarsRequest<'_>) -> Result<Vec<Bar>, Error> {
        crate::service::work_queue::while_waiting(|| bars::bars(self, request))
    }

    fn search(&self, query: &str) -> Result<Vec<Share>, Error> {
        lookup::search(self, query)
    }

    fn cached_search(&self, query: &str) -> Option<(Vec<Share>, bool)> {
        let wanted = self.wanted();
        let link = self.link.try_lock().ok()?;
        if !matches!(link.as_ref(), Some(Link::Up { client, wanted: held, .. })
            if *held == wanted && client.is_connected() && !Stamp::read(client).lost)
        {
            return None;
        }
        self.directory
            .try_lock()
            .ok()?
            .lookup(self.generation(), query, Instant::now())
    }

    fn priced(&self, tickers: &[&str]) -> Result<Priced, Error> {
        lookup::priced(self, tickers)
    }

    fn option_expiries(&self, ticker: &str) -> Result<Vec<i64>, Error> {
        options::expiries(self, ticker)
    }

    fn option_contracts(&self, ticker: &str, expiry_day: i64) -> Result<Vec<String>, Error> {
        options::contracts(self, ticker, expiry_day)
    }

    fn option_marks(&self, symbols: &[&str]) -> Result<Vec<OptionMark>, Error> {
        options::marks(self, symbols)
    }
}

/// Connects to the first address that answers.
fn connect(wanted: &Connection, messages: &Messages) -> Result<(Client, String), Error> {
    let mut failure = None;
    for address in wanted.addresses() {
        for id in market_client_ids(ALERT_AGENT.load(Ordering::Acquire)) {
            let target = address.clone();
            match Client::builder()
                // Bound both reads of a history page. A missing end marker must not
                // leave all four study workers waiting for the SDK's 30-minute default.
                .one_shot_timeout(Duration::from_secs(15))
                .client_id(id)
                .rate_limiter(messages.0.clone())
                .connector(move || crate::service::net::gateway::open(&target))
                .connect()
            {
                Ok(client) => {
                    // Real-time prices where the account has them, delayed where it has not.
                    let _ = client.switch_market_data_type(MarketDataType::DelayedFrozen);
                    return Ok((client, address));
                }
                Err(ibapi::Error::ClientIdInUse { .. }) => continue,
                Err(error) => {
                    failure.get_or_insert_with(|| wire_error(error, || address.clone()));
                    break;
                }
            }
        }
    }
    Err(failure.unwrap_or_else(|| Error::NotRunning(wanted.addresses().join(", "))))
}

/// What the program's failure is to the venue.
fn wire_error(error: ibapi::Error, address: impl FnOnce() -> String) -> Error {
    use ibapi::Error as E;
    match error {
        E::Notice(notice) => Error::Refused {
            code: notice.code,
            message: notice.message,
        },
        E::Timeout => Error::TimedOut,
        E::ConnectionReset | E::Reconnecting => Error::ConnectionLost,
        E::TwsLinkLost => Error::Disconnected,
        E::Io(_) | E::ConnectionFailed | E::Shutdown => Error::NotRunning(address()),
        E::ConnectionRejected(reason) => Error::NotRunning(format!("{} ({reason})", address())),
        E::ClientIdInUse { .. } => Error::NotRunning(address()),
        other => Error::Malformed(other.to_string()),
    }
}
