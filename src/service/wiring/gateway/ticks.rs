//! The live price of each market a chart shows. The program updates a kept history request every
//! five seconds and gives a continuous future none at all, so a chart's forming candle follows
//! this stream in between: one market data line per market, however many charts show it, read by a
//! thread that ends when no chart has asked for a while. The bars stay the record: a price never
//! starts a candle and a refresh replaces what it drew.
//!
//! Only a real-time price is kept. A delayed one belongs to a bar that has already closed.

use super::activity::{Kind, Request};
use super::recovery::{ASK_TAKEN_AGAIN, COMPETING_SESSION};
use super::{TwsGateway, bars, lookup};
use crate::service::notify::Notify;
use ibapi::client::blocking::Subscription;
use ibapi::contracts::tick_types::TickType;
use ibapi::contracts::{Contract, SecurityType};
use ibapi::market_data::MarketDataType;
use ibapi::market_data::realtime::TickTypes;
use ibapi::subscriptions::SubscriptionItem;
use local_charts_market::ports::gateway::{Error, MarketDataKind};
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::ibkr_listing;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a line stays when no chart asks for its price: a tab switched away from and back
/// keeps it.
const IDLE: Duration = Duration::from_secs(20);
/// How long a line that ended with an error is left alone.
const RETRY_AFTER: Duration = Duration::from_secs(30);
/// A continuous future's line is on the contract that is its front one now, so it is asked again
/// now and then to follow the roll.
const FRONT_FOR: Duration = Duration::from_secs(60 * 60);
/// How long the reader waits for the program before it looks at who still wants it.
const WAIT: Duration = Duration::from_secs(1);

/// What the program sends for a market now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct LiveFeed {
    pub(crate) price: Option<LivePrice>,
    /// The program sends this market late: the account has no live data for it.
    pub(crate) delayed: bool,
    /// Another session of the login has the live data now, so none comes here.
    pub(crate) taken: bool,
}

/// A price as it arrived.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LivePrice {
    pub(crate) price: f64,
    /// When it arrived, by the gateway's clock.
    pub(crate) at_ms: i64,
}

/// One market's line.
struct Line {
    asked: Mutex<Instant>,
    feed: Mutex<LiveFeed>,
    /// Who to tell of a price: each tab that shows the market, and when it last asked.
    readers: Mutex<HashMap<u64, (Instant, Notify)>>,
    stopped: AtomicBool,
    /// When its reader ended, and whether by an error.
    ended: Mutex<Option<(Instant, bool)>>,
}

impl Line {
    fn ask(&self, reader: u64, wake: impl FnOnce() -> Notify) {
        let now = Instant::now();
        let wake = wake();
        *lock(&self.asked) = now;
        let mut readers = lock(&self.readers);
        if let Some(held) = readers.get_mut(&reader) {
            held.0 = now;
            held.1 = wake;
        } else {
            readers.insert(reader, (now, wake));
        }
    }

    fn tell(&self) {
        let mut readers = lock(&self.readers);
        readers.retain(|_, (asked, _)| asked.elapsed() < IDLE);
        for (_, wake) in readers.values() {
            wake.notify();
        }
    }
}

#[derive(Default)]
pub(super) struct Lines(Mutex<HashMap<String, Arc<Line>>>);

impl Lines {
    pub(super) fn stop(&self) {
        for (_, line) in lock(&self.0).drain() {
            line.stopped.store(true, Ordering::Release);
        }
    }

    pub(super) fn open(&self) -> usize {
        lock(&self.0)
            .values()
            .filter(|line| lock(&line.ended).is_none())
            .count()
    }
}

/// What the program sends for `ticker` now, and the ask that keeps its line open: call it for as
/// long as `reader` shows the market. Never waits and never connects: the line opens on a thread
/// of its own over the connection the bars made, and `wake` is called when a price arrives.
pub(super) fn feed(
    gateway: &Arc<TwsGateway>,
    ticker: &str,
    reader: u64,
    wake: impl FnOnce() -> Notify,
) -> LiveFeed {
    if gateway.connected_generation().is_none() {
        return LiveFeed::default();
    }
    let none = LiveFeed {
        taken: gateway.taken.is_taken(),
        ..LiveFeed::default()
    };
    let mut lines = lock(&gateway.lines.0);
    if let Some(line) = lines.get(ticker) {
        let ended = *lock(&line.ended);
        match ended {
            None => {
                line.ask(reader, wake);
                return LiveFeed {
                    taken: none.taken,
                    ..*lock(&line.feed)
                };
            }
            Some((at, true)) if at.elapsed() < RETRY_AFTER => return none,
            Some(_) => {}
        }
    }
    lines.retain(|_, line| {
        !matches!(*lock(&line.ended), Some((at, failed)) if !failed || at.elapsed() >= RETRY_AFTER)
    });
    let open = lines
        .values()
        .filter(|line| lock(&line.ended).is_none())
        .count();
    if open >= super::pacing::line_limit(super::config::current().reserved_lines()) {
        return none;
    }
    let line = Arc::new(Line {
        asked: Mutex::new(Instant::now()),
        feed: Mutex::default(),
        readers: Mutex::default(),
        stopped: AtomicBool::new(false),
        ended: Mutex::new(None),
    });
    line.ask(reader, wake);
    let (owned, name, gateway) = (Arc::clone(&line), ticker.to_owned(), Arc::clone(gateway));
    let started = std::thread::Builder::new()
        .name("ibkr-live-price".to_owned())
        .spawn(move || {
            let failed = read(&gateway, &name, &owned).is_err();
            *lock(&owned.ended) = Some((Instant::now(), failed));
        });
    if started.is_ok() {
        lines.insert(ticker.to_owned(), line);
    }
    none
}

/// Opens the line of `ticker` and reads it until nobody asks for it.
fn read(gateway: &TwsGateway, ticker: &str, line: &Line) -> Result<(), Error> {
    let contract = quoted_contract(gateway, ticker)?;
    let midpoint = ibkr_listing::parse(ticker).is_some_and(|listing| listing.uses_midpoint());
    let (stream, _request): (Subscription<TickTypes>, Request) =
        gateway.dispatch(Kind::Quote, |client| {
            let request = client.market_data(&contract);
            if midpoint || contract.security_type == Some(SecurityType::Crypto) {
                request.subscribe()
            } else {
                request
                    .generic_ticks([ibapi::market_data::realtime::GenericTick::RT_TRADE_VOLUME])
                    .subscribe()
            }
        })?;
    let opened = Instant::now();
    let mut tape = Tape::new(midpoint);
    let mut taken: Option<Instant> = None;
    while !line.stopped.load(Ordering::Acquire)
        && lock(&line.asked).elapsed() < IDLE
        && opened.elapsed() < FRONT_FOR
    {
        let tick = match stream.next_timeout(WAIT) {
            Some(Ok(SubscriptionItem::Data(tick))) => tick,
            Some(Ok(SubscriptionItem::Notice(notice)))
                if notice.code == lookup::DELAYED_DATA_NOTICE =>
            {
                TickTypes::MarketDataType(MarketDataType::Delayed)
            }
            // The request stays open, for the prices to resume on. The first is the last there was.
            Some(Ok(SubscriptionItem::Notice(notice))) if notice.code == COMPETING_SESSION => {
                tape.pause();
                taken = Some(Instant::now());
                gateway.taken.note();
                lock(&line.feed).price = None;
                line.tell();
                continue;
            }
            Some(Ok(SubscriptionItem::Notice(notice))) if notice.is_error() => {
                return Err(gateway.meter.refused(notice.code, notice.message));
            }
            Some(Ok(_)) => continue,
            Some(Err(error)) => {
                return Err(gateway
                    .meter
                    .record(super::wire_error(error, || gateway.address())));
            }
            None if stream.is_terminated() => return Err(Error::Disconnected),
            // The next ask opens the line again, which finds out whether the data is still away.
            None if taken.is_some_and(|since| since.elapsed() >= ASK_TAKEN_AGAIN) => break,
            None => {
                gateway.data_may_be_back(false);
                continue;
            }
        };
        if let TickTypes::String(value) = &tick
            && value.tick_type == TickType::RtTrdVolume
            && tape.mode == Some(MarketDataKind::Realtime)
        {
            gateway
                .alert_prices
                .trade(ticker, &value.value, (gateway.patience.now_ms)());
        }
        if let Some(feed) = tape.update(tick, gateway.patience.now_ms) {
            if feed.price.is_some() {
                taken = None;
                gateway.data_may_be_back(true);
            }
            *lock(&line.feed) = feed;
            line.tell();
        }
    }
    Ok(())
}

/// The contract whose prices are `ticker`'s: the program quotes no continuous future, only the
/// dated contract it stands for now.
fn quoted_contract(gateway: &TwsGateway, ticker: &str) -> Result<Contract, Error> {
    let contract = bars::contract(ticker);
    if contract.security_type != Some(SecurityType::ContinuousFuture) {
        return Ok(contract);
    }
    let front = gateway
        .call(|client| client.contract_details(&contract).fetch())?
        .into_iter()
        .map(|details| details.contract)
        .find(|front| front.contract_id > 0)
        .ok_or(Error::Disconnected)?;
    Ok(Contract {
        contract_id: front.contract_id,
        security_type: Some(SecurityType::Future),
        exchange: contract.exchange,
        currency: contract.currency,
        ..Contract::default()
    })
}

/// Reads prices out of the program's ticks.
struct Tape {
    midpoint: bool,
    /// No mode yet is different from one the program reported but we did not recognize.
    mode: Option<MarketDataKind>,
    /// The first trade is the last one there was when the line opened, which can be hours old.
    begun: bool,
    bid: Option<f64>,
    ask: Option<f64>,
}

impl Tape {
    fn new(midpoint: bool) -> Self {
        Self {
            midpoint,
            mode: None,
            begun: false,
            bid: None,
            ask: None,
        }
    }

    fn delayed(&self) -> bool {
        self.mode.is_some_and(MarketDataKind::is_delayed)
    }

    fn reset(&mut self, mode: Option<MarketDataKind>) {
        *self = Self {
            mode,
            ..Self::new(self.midpoint)
        };
    }

    /// Prices can resume after a competing session without another mode message. An explicit
    /// frozen, unknown or delayed feed still needs confirmation before its prices count.
    fn pause(&mut self) {
        self.reset(self.mode.filter(|kind| *kind != MarketDataKind::Realtime));
    }

    /// A change of feed withdraws the previous price, even when it brings no new price.
    fn update(&mut self, tick: TickTypes, now_ms: fn() -> i64) -> Option<LiveFeed> {
        let previous = self.mode;
        let price = self.take(tick).map(|price| LivePrice {
            price,
            at_ms: now_ms(),
        });
        (price.is_some() || previous != self.mode).then_some(LiveFeed {
            price,
            delayed: self.delayed(),
            ..LiveFeed::default()
        })
    }

    /// The price `tick` brings, if it is one that was made now.
    fn take(&mut self, tick: TickTypes) -> Option<f64> {
        let (kind, price) = match tick {
            TickTypes::MarketDataType(kind) => {
                self.reset(Some(lookup::map_market_data_type(kind)));
                return None;
            }
            _ if signals_delay(&tick) => {
                if !self.delayed() {
                    self.reset(Some(MarketDataKind::Delayed));
                }
                return None;
            }
            _ if !matches!(self.mode, None | Some(MarketDataKind::Realtime)) => return None,
            TickTypes::Price(tick) => (tick.tick_type, tick.price),
            TickTypes::PriceSize(tick) => (tick.price_tick_type, tick.price),
            _ => return None,
        };
        let price = (price.is_finite() && price > 0.0).then_some(price);
        let made = match kind {
            TickType::Bid if self.midpoint => {
                self.bid = price;
                self.middle()
            }
            TickType::Ask if self.midpoint => {
                self.ask = price;
                self.middle()
            }
            TickType::Last if !self.midpoint => price,
            _ => None,
        }?;
        let first = !std::mem::replace(&mut self.begun, true);
        (!first).then_some(made)
    }

    fn middle(&self) -> Option<f64> {
        Some((self.bid? + self.ask?) * 0.5)
    }
}

/// The program can identify a delayed line by its ticks alone.
fn signals_delay(tick: &TickTypes) -> bool {
    use lookup::is_delayed_tick;
    match tick {
        TickTypes::Price(t) => is_delayed_tick(t.tick_type),
        TickTypes::PriceSize(t) => {
            is_delayed_tick(t.price_tick_type) || is_delayed_tick(t.size_tick_type)
        }
        TickTypes::Size(t) => is_delayed_tick(t.tick_type),
        TickTypes::String(t) => is_delayed_tick(t.tick_type),
        TickTypes::Generic(t) => is_delayed_tick(t.tick_type),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibapi::market_data::realtime::TickPrice;

    fn tick(kind: TickType, price: f64) -> TickTypes {
        TickTypes::Price(TickPrice {
            tick_type: kind,
            price,
            ..Default::default()
        })
    }

    #[test]
    fn frozen_or_unknown_prices_never_move_a_live_candle() {
        for mode in [MarketDataType::Frozen, MarketDataType::Unknown(99)] {
            let mut tape = Tape::new(false);
            tape.take(TickTypes::MarketDataType(mode));
            assert_eq!(tape.take(tick(TickType::Last, 100.)), None);
            assert_eq!(tape.take(tick(TickType::Last, 101.)), None);
            // A real-time line starts with the last price there was. Only its next trade is new.
            tape.take(TickTypes::MarketDataType(MarketDataType::Realtime));
            assert_eq!(tape.take(tick(TickType::Last, 102.)), None);
            assert_eq!(tape.take(tick(TickType::Last, 103.)), Some(103.));
        }
    }

    #[test]
    fn a_delayed_tick_identifies_the_feed_without_a_mode_or_notice() {
        let mut tape = Tape::new(false);
        assert_eq!(tape.take(tick(TickType::DelayedLast, 99.)), None);
        assert!(tape.delayed());
        tape.take(TickTypes::MarketDataType(MarketDataType::Realtime));
        assert!(!tape.delayed());
        assert_eq!(tape.take(tick(TickType::Last, 100.)), None);
        assert_eq!(tape.take(tick(TickType::Last, 101.)), Some(101.));
    }

    #[test]
    fn a_live_midpoint_never_uses_a_frozen_side() {
        let mut tape = Tape::new(true);
        tape.take(TickTypes::MarketDataType(MarketDataType::Frozen));
        tape.take(tick(TickType::Ask, 105.));
        tape.take(TickTypes::MarketDataType(MarketDataType::Realtime));
        assert_eq!(tape.take(tick(TickType::Bid, 100.)), None);
        assert_eq!(tape.take(tick(TickType::Bid, 101.)), None);
        assert_eq!(tape.take(tick(TickType::Ask, 103.)), None);
        assert_eq!(tape.take(tick(TickType::Bid, 102.)), Some(102.5));
    }

    #[test]
    fn every_non_live_mode_withdraws_the_held_price_at_once() {
        use ibapi::market_data::realtime::TickPriceSize;
        for (change, delayed) in [
            (TickTypes::MarketDataType(MarketDataType::Frozen), false),
            (
                TickTypes::MarketDataType(MarketDataType::Unknown(99)),
                false,
            ),
            (TickTypes::MarketDataType(MarketDataType::Delayed), true),
            (
                TickTypes::MarketDataType(MarketDataType::DelayedFrozen),
                true,
            ),
            (tick(TickType::DelayedLast, 99.), true),
            (
                TickTypes::PriceSize(TickPriceSize {
                    price_tick_type: TickType::Last,
                    size_tick_type: TickType::DelayedLastSize,
                    price: 102.,
                    size: 1.,
                    ..Default::default()
                }),
                true,
            ),
        ] {
            let mut tape = Tape::new(false);
            tape.update(TickTypes::MarketDataType(MarketDataType::Realtime), || 1);
            assert_eq!(tape.update(tick(TickType::Last, 100.), || 2), None);
            let live = tape.update(tick(TickType::Last, 101.), || 3).unwrap();
            assert_eq!(
                live.price,
                Some(LivePrice {
                    price: 101.,
                    at_ms: 3
                })
            );
            let withdrawn = tape.update(change, || 4).expect("withdraw the live price");
            assert_eq!(withdrawn.price, None);
            assert_eq!(withdrawn.delayed, delayed);
            assert_eq!(tape.update(tick(TickType::Last, 103.), || 5), None);
            assert_eq!(tape.update(tick(TickType::Last, 104.), || 6), None);
        }
    }

    #[test]
    fn an_unmarked_line_still_updates_after_its_first_price() {
        let mut tape = Tape::new(false);
        assert_eq!(tape.take(tick(TickType::Last, 100.)), None);
        assert_eq!(tape.take(tick(TickType::Last, 101.)), Some(101.));
        tape.pause();
        assert_eq!(tape.take(tick(TickType::Last, 102.)), None);
        assert_eq!(tape.take(tick(TickType::Last, 103.)), Some(103.));
    }
}

#[cfg(test)]
mod watcher_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn re_asking_refreshes_the_wake_target_for_a_moved_tab() {
        let line = Line {
            asked: Mutex::new(Instant::now()),
            feed: Mutex::new(LiveFeed::default()),
            readers: Mutex::new(HashMap::new()),
            stopped: AtomicBool::new(false),
            ended: Mutex::new(None),
        };
        let a = Arc::new(AtomicUsize::new(0));
        let b = Arc::new(AtomicUsize::new(0));
        let a_ref = Arc::clone(&a);
        let b_ref = Arc::clone(&b);
        line.ask(1, move || {
            Notify::new(move || {
                a_ref.fetch_add(1, Ordering::SeqCst);
            })
        });
        line.ask(1, move || {
            Notify::new(move || {
                b_ref.fetch_add(1, Ordering::SeqCst);
            })
        });
        line.tell();
        assert_eq!(a.load(Ordering::SeqCst), 0);
        assert_eq!(b.load(Ordering::SeqCst), 1);
    }
}
