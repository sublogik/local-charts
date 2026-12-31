//! The live price of each market a chart shows. The program pushes nothing, so one question a second
//! asks for all of them together, however many charts there are, and only while a chart is on screen.
//! The bars stay the record: a price moves the forming candle between two reads and begins none.

use super::quotes::{BATCH, PRICES};
use super::{DesktopGateway, number};
use crate::service::notify::Notify;
use crate::service::wiring::gateway::{LiveFeed, LivePrice, is_trading_now};
use local_charts_market::ports::gateway::{BarFeed, Error, MarketDataKind};
use local_charts_market_core::DataSource;
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::ibkr_listing;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How long a market is still asked about when no chart shows it: a tab switched away from and back
/// keeps it.
const IDLE: Duration = Duration::from_secs(20);
/// How often a shut market is asked about, in reads of an open one.
const SHUT_EVERY: u32 = 15;
/// How long a market that could not be asked about is left alone.
const RETRY_AFTER: Duration = Duration::from_secs(30);
/// How long the prices drawn since the last read of the bars are kept.
const KEPT_MS: i64 = 90_000;

struct Line {
    asked: Instant,
    /// Who to tell of a price: each tab that shows the market, and when it last asked.
    readers: HashMap<u64, (Instant, Notify)>,
    conid: Option<i64>,
    failed: Option<Instant>,
    feed: LiveFeed,
    /// The price and volume last seen: a trade changes one of them.
    seen: Option<(f64, Option<u64>)>,
    recent: VecDeque<(i64, f64)>,
}

#[derive(Default)]
struct Held {
    lines: HashMap<String, Line>,
    running: bool,
    /// A market was added since the last read.
    added: bool,
}

#[derive(Default)]
pub(super) struct Lines {
    held: Mutex<Held>,
    changed: Condvar,
}

impl Lines {
    pub(super) fn clear(&self) {
        lock(&self.held).lines.clear();
        self.changed.notify_all();
    }

    /// The prices of `ticker` that came after `at_ms`.
    pub(super) fn prices_since(&self, ticker: &str, at_ms: i64) -> Vec<(i64, f64)> {
        let held = lock(&self.held);
        let line = held.lines.get(ticker);
        line.into_iter()
            .flat_map(|line| &line.recent)
            .filter(|(at, _)| *at > at_ms)
            .copied()
            .collect()
    }

    #[cfg(test)]
    pub(super) fn push_test_price(&self, ticker: &str, at_ms: i64, price: f64) {
        let mut held = lock(&self.held);
        let entry = held.lines.entry(ticker.to_owned()).or_insert_with(|| Line {
            asked: Instant::now(),
            readers: HashMap::new(),
            conid: None,
            failed: None,
            feed: LiveFeed::default(),
            seen: None,
            recent: VecDeque::new(),
        });
        entry.recent.push_back((at_ms, price));
    }
}

/// What the program has for `ticker` now, and the ask that keeps it read: call it for as long as
/// `reader` shows the market. Never waits and never connects; `wake` is called when a price comes.
pub(super) fn feed(
    gateway: &Arc<DesktopGateway>,
    ticker: &str,
    reader: u64,
    wake: impl FnOnce() -> Notify,
) -> LiveFeed {
    if !gateway.queue.is_up() || DataSource::Ibkr.is_continuous_future(ticker) {
        return LiveFeed::default();
    }
    let now = Instant::now();
    let mut held = lock(&gateway.lines.held);
    if !held.lines.contains_key(ticker) {
        held.added = true;
        held.lines.insert(
            ticker.to_owned(),
            Line {
                asked: now,
                readers: HashMap::new(),
                conid: None,
                failed: None,
                feed: LiveFeed::default(),
                seen: None,
                recent: VecDeque::new(),
            },
        );
        gateway.lines.changed.notify_all();
    }
    let mut feed = LiveFeed::default();
    if let Some(line) = held.lines.get_mut(ticker) {
        line.asked = now;
        match line.readers.entry(reader) {
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                let held = entry.get_mut();
                held.0 = now;
                held.1 = wake();
            }
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert((now, wake()));
            }
        }
        feed = line.feed;
    }
    if !held.running {
        let gateway = Arc::clone(gateway);
        held.running = std::thread::Builder::new()
            .name("ibkr-desktop-prices".to_owned())
            .spawn(move || read(&gateway))
            .is_ok();
    }
    feed
}

#[cfg(test)]
#[test]
fn lane_d2_desktop_feed_retargets_the_same_reader_after_moving_a_tab() {
    use crate::service::notify::counting::counter;
    use std::sync::atomic::Ordering;

    let gateway = Arc::new(DesktopGateway::new(
        Default::default(),
        || panic!("the offline fixture never requests access"),
        || 0,
    ));
    gateway.queue.lane_d2_online_without_io();
    // Prevent the price worker ever starting, then exercise real reader registration.
    lock(&gateway.lines.held).running = true;
    let (first, called_first) = counter();
    let (second, called_second) = counter();
    feed(&gateway, "AAPL", 123, || first);
    feed(&gateway, "AAPL", 123, || second);
    let callback = lock(&gateway.lines.held).lines["AAPL"].readers[&123]
        .1
        .clone();
    callback.notify();
    assert_eq!(
        called_second.load(Ordering::SeqCst),
        1,
        "moved tab got no repaint"
    );
    assert_eq!(
        called_first.load(Ordering::SeqCst),
        0,
        "old window was notified"
    );
}

/// Reads the prices of every market on screen until there is none.
fn read(gateway: &DesktopGateway) {
    let every = gateway.queue.limits().live_gap;
    loop {
        let mut tickers: Vec<(String, Option<i64>, Instant)> = {
            let mut held = lock(&gateway.lines.held);
            held.lines.retain(|_, line| line.asked.elapsed() < IDLE);
            held.added = false;
            if held.lines.is_empty() {
                held.running = false;
                return;
            }
            held.lines
                .iter()
                .filter(|(_, line)| line.failed.is_none_or(|at| at.elapsed() >= RETRY_AFTER))
                .map(|(ticker, line)| (ticker.clone(), line.conid, line.asked))
                .collect()
        };
        tickers.sort_by_key(|(_, _, asked)| std::cmp::Reverse(*asked));
        tickers.truncate(BATCH);
        let known: Vec<(String, i64)> = tickers
            .into_iter()
            .filter_map(|(ticker, conid, _)| {
                let found = conid.map_or_else(
                    || gateway.contract(&ticker).map(|contract| contract.conid),
                    Ok,
                );
                if let Some(line) = lock(&gateway.lines.held).lines.get_mut(&ticker) {
                    line.conid = found.as_ref().ok().copied();
                    let refused = matches!(found, Err(Error::Refused { .. }));
                    line.failed = refused.then(Instant::now);
                }
                Some((ticker, found.ok()?))
            })
            .collect();
        let conids: Vec<i64> = known.iter().map(|(_, conid)| *conid).collect();
        if !conids.is_empty() && gateway.look(&conids, PRICES, true).is_ok() {
            for (ticker, conid) in &known {
                take(gateway, ticker, *conid);
            }
        }
        let now = gateway.now_ms();
        let open = known
            .iter()
            .any(|(ticker, _)| is_trading_now(ticker, BarFeed::Extended, now));
        // A line that was just opened has its first figures a moment later.
        let priced = conids
            .iter()
            .all(|conid| gateway.book.get(*conid).is_some());
        let wait = if open || !priced {
            every
        } else {
            every * SHUT_EVERY
        };
        let until = Instant::now() + wait;
        let mut held = lock(&gateway.lines.held);
        while !held.added && !held.lines.is_empty() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            held = gateway
                .lines
                .changed
                .wait_timeout(held, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }
}

/// Hands what was read of a contract to the charts that show it.
fn take(gateway: &DesktopGateway, ticker: &str, conid: i64) {
    let Some(figures) = gateway.book.get(conid) else {
        return;
    };
    let kind = figures.kind();
    let midpoint = ibkr_listing::parse(ticker).is_some_and(|listing| listing.uses_midpoint());
    let price = if midpoint {
        figures.middle()
    } else {
        figures.trade()
    };
    let volume = figures.text(7762).and_then(|text| number(&text.into()));
    let mut held = lock(&gateway.lines.held);
    let Some(line) = held.lines.get_mut(ticker) else {
        return;
    };
    let was = line.feed;
    line.feed.delayed = kind.is_delayed();
    if kind != MarketDataKind::Realtime {
        line.feed.price = None;
        line.seen = None;
    } else if let Some(price) = price {
        let now = (price, volume.map(|volume| volume as u64));
        // The first is the last there was, which can be hours old.
        // A figure that comes later than the others is no trade.
        let traded = |(price, volume): (f64, Option<u64>)| {
            price != now.0 || (volume.is_some() && now.1.is_some() && volume != now.1)
        };
        if line.seen.is_some_and(traded) {
            let at_ms = gateway.now_ms();
            line.feed.price = Some(LivePrice { price, at_ms });
            line.recent.push_back((at_ms, price));
            line.recent.retain(|(at, _)| at_ms - at < KEPT_MS);
        }
        line.seen = Some(now);
    }
    if line.feed != was {
        line.readers.retain(|_, (asked, _)| asked.elapsed() < IDLE);
        for (_, wake) in line.readers.values() {
            wake.notify();
        }
    }
}
