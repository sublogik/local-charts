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
#[cfg(test)]
pub(crate) mod chart_fixture;
mod config;
mod daily;
#[cfg(test)]
mod fake_tests;
#[cfg(test)]
pub(crate) mod fake_tws;
mod futures;
#[cfg(test)]
mod futures_bench;
#[cfg(test)]
mod futures_tests;
#[cfg(test)]
mod live_tests;
mod lookup;
mod options;
mod pacing;
mod recovery;
mod scanner;
mod ticks;

pub(crate) use recovery::ChartLink;
// What `super::desktop` reads as this gateway does.
pub(super) use bars::is_trading_now;
pub(super) use lookup::{Directory, PAXOS_CRYPTO, normalize_search_query, parse_fx_pair};
use recovery::Stamp;
pub(super) use scanner::{code as scan_code, spec as scan_spec};
pub(crate) use ticks::LiveFeed;
pub(crate) use ticks::LivePrice;

pub use activity::Activity;
use activity::{Kind, Meter, Request};
pub(crate) use config::current as preview_connection;
pub use config::{Connection, KEY as CONNECTION_KEY, MAX_RESERVED_LINES};

use ibapi::RateLimiter;
use ibapi::client::blocking::Client;
use ibapi::market_data::MarketDataType;
use local_charts_market::ports::gateway::{
    Bar, BarsRequest, Error, Gateway, OptionMark, Price, Share,
};
use local_charts_market_core::lock::lock;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The ids this app connects as, one per window of the program it may be sharing it with. The
/// program refuses an id another connection holds, so the next is tried.
const CLIENT_IDS: std::ops::Range<i32> = 4300..4310;

/// How long a failed connection is believed before another is tried.
const RETRY_AFTER: Duration = Duration::from_secs(4);

/// Makes `connection` the one the gateway reaches the program by. Returns whether it changed.
pub fn configure(connection: Connection) -> bool {
    config::set(connection)
}

/// A connection that is lost within this long of being made is unstable.
const UNSTABLE: Duration = Duration::from_secs(15);

/// How often in a row a connection was made soon after the one before it.
#[derive(Default)]
struct Reconnects {
    made: Option<Instant>,
    soon: u32,
}

impl Reconnects {
    fn made(&mut self, now: Instant) {
        let soon = self
            .made
            .replace(now)
            .is_some_and(|last| now.saturating_duration_since(last) < UNSTABLE);
        self.soon = if soon { self.soon + 1 } else { 0 };
    }

    /// Whether to leave the program alone for now: it takes connections and drops them again. One
    /// loss is followed by a new connection at once, more of them by ever longer pauses.
    fn waits(&self, now: Instant) -> bool {
        let pause = Duration::from_millis(500) * (1 << self.soon.min(4));
        self.soon > 0
            && self
                .made
                .is_some_and(|last| now.saturating_duration_since(last) < pause)
    }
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

/// Everything this app sends the program, whatever connection it goes by: 40 messages a second. The
/// program takes half as many as the account has market data lines, 50 for the usual 100, from all
/// the programs connected to it together:
/// <https://www.interactivebrokers.com/docs/tws-api/doc/pacing-limitations/introduction>.
struct Messages(RateLimiter);

impl Default for Messages {
    fn default() -> Self {
        Self(RateLimiter::per_second(40))
    }
}

#[derive(Default)]
pub struct TwsGateway {
    /// A connection fixed for this gateway, which the setting does not change (tests).
    pinned: Option<Connection>,
    link: Mutex<Option<Link>>,
    reconnects: Mutex<Reconnects>,
    watch: recovery::Watch,
    taken: recovery::Taken,
    symbol_search: Mutex<lookup::Search>,
    // Never hold this mutex while using the socket, including on cache misses.
    directory: Mutex<lookup::Directory>,
    daily: daily::Pages,
    live: Arc<Mutex<HashMap<bars::LiveKey, Arc<bars::Live>>>>,
    lines: ticks::Lines,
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

    fn stop_live(&self) {
        self.daily.clear();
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

    /// How old the newest bars of a series without a stream are, when they are served on because the
    /// last refresh failed. `None` while they are current.
    pub(crate) fn stale_bars(
        &self,
        symbol: &str,
        length: local_charts_market_core::Timeframe,
    ) -> Option<Duration> {
        let ticker = local_charts_market::ports::gateway::ticker(symbol);
        let age = self
            .daily
            .stale(&ticker, length, (self.patience.now_ms)())?;
        Some(Duration::from_millis(age.unsigned_abs()))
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
                        self.daily.clear();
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
        if lock(&self.reconnects).waits(Instant::now()) {
            self.watch.offline();
            return Err(Error::Disconnected);
        }
        match connect(&wanted, &self.messages) {
            Ok((client, address)) => {
                lock(&self.reconnects).made(Instant::now());
                self.meter.connected();
                let client = Arc::new(client);
                let stamp = Stamp::read(&client);
                if stamp.lost {
                    self.watch.offline();
                } else if replacing {
                    self.watch.restored();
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

    fn prices(&self, tickers: &[&str]) -> Result<Vec<Price>, Error> {
        lookup::prices(self, tickers)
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
        for id in CLIENT_IDS {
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
