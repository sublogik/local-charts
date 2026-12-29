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
use local_charts_market::ports::gateway::Error;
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
        *lock(&self.asked) = now;
        lock(&self.readers)
            .entry(reader)
            .and_modify(|held| held.0 = now)
            .or_insert_with(|| (now, wake()));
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

    #[cfg(test)]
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
    let (stream, _request): (Subscription<TickTypes>, Request) = gateway
        .dispatch(Kind::Quote, |client| {
            client.market_data(&contract).subscribe()
        })?;
    let opened = Instant::now();
    let mut tape = Tape::new(midpoint);
    let mut taken: Option<Instant> = None;
    while !line.stopped.load(Ordering::Acquire)
        && lock(&line.asked).elapsed() < IDLE
        && opened.elapsed() < FRONT_FOR
    {
        match stream.next_timeout(WAIT) {
            Some(Ok(SubscriptionItem::Data(tick))) => {
                let was = tape.delayed;
                let price = tape.take(tick).map(|price| LivePrice {
                    price,
                    at_ms: (gateway.patience.now_ms)(),
                });
                if price.is_some() {
                    taken = None;
                    gateway.data_may_be_back(true);
                }
                if price.is_some() || tape.delayed != was {
                    {
                        let mut feed = lock(&line.feed);
                        feed.delayed = tape.delayed;
                        feed.price = price.or(feed.price).filter(|_| !tape.delayed);
                    }
                    line.tell();
                }
            }
            Some(Ok(SubscriptionItem::Notice(notice)))
                if notice.code == lookup::DELAYED_DATA_NOTICE =>
            {
                tape.delayed = true;
                lock(&line.feed).delayed = true;
                line.tell();
            }
            // The request stays open, for the prices to resume on. The first is the last there was.
            Some(Ok(SubscriptionItem::Notice(notice))) if notice.code == COMPETING_SESSION => {
                tape.begun = false;
                taken = Some(Instant::now());
                gateway.taken.note();
                lock(&line.feed).price = None;
                line.tell();
            }
            Some(Ok(SubscriptionItem::Notice(notice))) if notice.is_error() => {
                return Err(gateway.meter.refused(notice.code, notice.message));
            }
            Some(Ok(_)) => {}
            Some(Err(error)) => {
                return Err(gateway
                    .meter
                    .record(super::wire_error(error, || gateway.address())));
            }
            None if stream.is_terminated() => return Err(Error::Disconnected),
            // The next ask opens the line again, which finds out whether the data is still away.
            None if taken.is_some_and(|since| since.elapsed() >= ASK_TAKEN_AGAIN) => break,
            None => gateway.data_may_be_back(false),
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
    delayed: bool,
    /// The first trade is the last one there was when the line opened, which can be hours old.
    begun: bool,
    bid: Option<f64>,
    ask: Option<f64>,
}

impl Tape {
    fn new(midpoint: bool) -> Self {
        Self {
            midpoint,
            delayed: false,
            begun: false,
            bid: None,
            ask: None,
        }
    }

    /// The price `tick` brings, if it is one that was made now.
    fn take(&mut self, tick: TickTypes) -> Option<f64> {
        let (kind, price) = match tick {
            TickTypes::MarketDataType(kind) => {
                self.delayed = matches!(
                    kind,
                    MarketDataType::Delayed | MarketDataType::DelayedFrozen
                );
                // The one after a pause is the last there was, as the first is.
                self.begun = false;
                return None;
            }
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
        (!first && !self.delayed).then_some(made)
    }

    fn middle(&self) -> Option<f64> {
        Some((self.bid? + self.ask?) * 0.5)
    }
}
