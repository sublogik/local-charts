//! Prices. The first question about a contract only opens its line; its figures come with later
//! answers, a few at a time, so each answer is merged into what is held. IBKR refreshes them twice a
//! second.
//!
//! No figure says when the last trade was. The moment a record changed is not it, as a new bid
//! changes the record too, so a price from here never has a trade time.

use super::DesktopGateway;
use super::endpoint::Endpoint;
use crate::service::wiring::gateway::is_trading_now;
use crate::service::work_queue;
use local_charts_market::ports::gateway::{
    BarFeed, DesktopFault, Error, MarketDataKind, Price, PriceBasis,
};
use local_charts_market_core::DataSource;
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::ibkr_listing;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Last, bid, ask, the close before, volume and what the account may see.
pub(super) const PRICES: &str = "31,84,86,7741,7762,6509";
/// Last, bid, ask, prior close, the volume in two forms, open interest and what the account may see.
pub(super) const MARKS: &str = "31,84,86,7741,7762,87,7638,6509";

/// The most contracts in one question.
pub(super) const BATCH: usize = 50;
/// How long the first figures of a contract may take, and how often they are looked for.
const PRICED_WITHIN: Duration = Duration::from_secs(3);
const LOOK_EVERY: Duration = Duration::from_millis(500);
/// How long figures just read answer for the next question.
const FRESH: Duration = Duration::from_millis(1_500);
/// Figures of a line that has been closed meanwhile are of another time.
const HELD_FOR: Duration = Duration::from_secs(20);

/// The figures held of a contract, by the number IBKR gives each.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Figures(HashMap<u16, String>);

impl Figures {
    fn merge(&mut self, row: &Value) {
        for (name, value) in row.as_object().into_iter().flatten() {
            let Ok(field) = name.parse() else { continue };
            let text = match value {
                Value::String(text) => text.trim().to_owned(),
                Value::Number(number) => number.to_string(),
                _ => continue,
            };
            self.0.insert(field, text);
        }
    }

    pub(super) fn text(&self, field: u16) -> Option<&str> {
        self.0.get(&field).map(String::as_str)
    }

    pub(super) fn price(&self, field: u16) -> Option<f64> {
        let price = figure(self.text(field)?)?;
        (price.is_finite() && price > 0.0).then_some(price)
    }

    pub(super) fn count(&self, field: u16) -> Option<u64> {
        let count = figure(self.text(field)?)?;
        (count.is_finite() && count >= 0.0).then_some(count as u64)
    }

    /// The last trade, or a close marked as such.
    fn last(&self) -> Option<(f64, PriceBasis)> {
        let text = self.text(31)?;
        let price = figure(text.trim_start_matches(['C', 'H']))?;
        let basis = if text.starts_with('C') {
            PriceBasis::PreviousClose
        } else {
            PriceBasis::Trade
        };
        (price.is_finite() && price > 0.0).then_some((price, basis))
    }

    /// The last trade that is one, not a close.
    pub(super) fn trade(&self) -> Option<f64> {
        self.last()
            .filter(|(_, basis)| *basis == PriceBasis::Trade)
            .map(|(price, _)| price)
    }

    pub(super) fn middle(&self) -> Option<f64> {
        Some((self.price(84)? + self.price(86)?) * 0.5)
    }

    pub(super) fn kind(&self) -> MarketDataKind {
        match self.text(6509).and_then(|text| text.chars().next()) {
            Some('R') => MarketDataKind::Realtime,
            Some('D') => MarketDataKind::Delayed,
            Some('Z') => MarketDataKind::Frozen,
            Some('Y') => MarketDataKind::DelayedFrozen,
            _ => MarketDataKind::Unknown,
        }
    }

    pub(super) fn refusal(&self) -> Option<Error> {
        match self.text(6509)?.chars().next()? {
            'N' => Some(not_subscribed()),
            'O' | 'i' => Some(Error::Desktop(DesktopFault::Agreement)),
            _ => None,
        }
    }

    /// Whether there is nothing more to wait for.
    fn is_settled(&self) -> bool {
        self.refusal().is_some() || (self.text(31).is_some() && self.text(6509).is_some())
    }
}

fn not_subscribed() -> Error {
    Error::Refused {
        code: 354,
        message: "Not subscribed to this market data".to_owned(),
    }
}

/// A figure as IBKR writes it: `1,300`, `12.5M`.
fn figure(text: &str) -> Option<f64> {
    let (digits, unit) = match text.chars().last()? {
        'K' | 'k' => (&text[..text.len() - 1], 1e3),
        'M' | 'm' => (&text[..text.len() - 1], 1e6),
        'B' | 'b' => (&text[..text.len() - 1], 1e9),
        _ => (text, 1.0),
    };
    let digits: String = digits.chars().filter(|digit| *digit != ',').collect();
    digits.trim().parse::<f64>().ok().map(|value| value * unit)
}

/// The figures of every contract whose line is open.
#[derive(Default)]
pub(super) struct Book(Mutex<HashMap<i64, (Instant, Figures)>>);

impl Book {
    pub(super) fn clear(&self) {
        lock(&self.0).clear();
    }

    /// Puts an answer to what is held.
    fn take(&self, answer: &Value) -> Result<(), Error> {
        let rows = answer
            .as_array()
            .ok_or_else(|| Error::Malformed("snapshot".to_owned()))?;
        let now = Instant::now();
        let mut held = lock(&self.0);
        held.retain(|_, (at, _)| at.elapsed() < HELD_FOR);
        for row in rows {
            // One that only names the contract holds no figure yet.
            let has_figures = row
                .as_object()
                .is_some_and(|row| row.keys().any(|name| name.parse::<u16>().is_ok()));
            if let Some(conid) = super::lookup::whole(&row["conid"])
                && has_figures
            {
                let (at, figures) = held.entry(conid).or_insert((now, Figures::default()));
                *at = now;
                figures.merge(row);
            }
        }
        Ok(())
    }

    pub(super) fn get(&self, conid: i64) -> Option<Figures> {
        let held = lock(&self.0);
        let (at, figures) = held.get(&conid)?;
        (at.elapsed() < HELD_FOR).then(|| figures.clone())
    }

    fn is_fresh(&self, conid: i64) -> bool {
        lock(&self.0)
            .get(&conid)
            .is_some_and(|(at, figures)| at.elapsed() < FRESH && figures.is_settled())
    }
}

impl DesktopGateway {
    /// How many price lines this app may hold: the account's usual hundred less those kept for
    /// another program.
    fn most_lines(&self) -> usize {
        100usize.saturating_sub((self.reserved_lines)()).max(1)
    }

    /// Reads the figures `fields` of `conids` once. `live` is the read for the charts on screen.
    pub(super) fn look(
        &self,
        conids: &[i64],
        fields: &'static str,
        live: bool,
    ) -> Result<(), Error> {
        for conids in self.queue.admit(conids, self.most_lines()).chunks(BATCH) {
            let epoch = self.queue.epoch();
            let ask = Endpoint::Snapshot {
                conids: conids.to_vec(),
                fields,
            };
            let answer = if live {
                self.queue.ask_live(ask)
            } else {
                self.queue.ask(ask, "")
            }?;
            if self.queue.epoch() != epoch {
                return Err(Error::ConnectionLost);
            }
            self.book.take(&answer)?;
        }
        Ok(())
    }

    /// Reads the figures of `conids` until each has some, for a few seconds at the most.
    pub(super) fn await_figures(
        &self,
        conids: &[i64],
        fields: &'static str,
        settled: impl Fn(&Figures) -> bool,
    ) -> Result<(), Error> {
        let began = Instant::now();
        let mut missing: Vec<i64> = conids.to_vec();
        loop {
            self.look(&missing, fields, false)?;
            missing.retain(|conid| !self.book.get(*conid).is_some_and(|held| settled(&held)));
            if missing.is_empty() || began.elapsed() >= PRICED_WITHIN {
                return Ok(());
            }
            work_queue::while_waiting(|| std::thread::sleep(LOOK_EVERY));
        }
    }
}

/// The latest price of each of `tickers`. One IBKR has none for is left out.
pub(super) fn prices(gateway: &DesktopGateway, tickers: &[&str]) -> Result<Vec<Price>, Error> {
    let mut seen = HashSet::new();
    let tickers: Vec<&str> = tickers
        .iter()
        .copied()
        .filter(|ticker| !DataSource::Ibkr.is_continuous_future(ticker) && seen.insert(*ticker))
        .collect();
    if tickers.is_empty() {
        return Ok(Vec::new());
    }
    let shares: Vec<&str> = tickers
        .iter()
        .copied()
        .filter(|ticker| {
            ibkr_listing::parse(ticker).is_none()
                && local_charts_market_core::market::option::parse(ticker).is_none()
        })
        .collect();
    gateway.resolve(&shares)?;
    let mut known = Vec::new();
    for ticker in tickers {
        match gateway.contract(ticker) {
            Ok(contract) => known.push((ticker, contract.conid)),
            Err(Error::Refused { code: 200, .. }) => {}
            Err(error) => return Err(error),
        }
    }
    let missing: Vec<i64> = known
        .iter()
        .map(|(_, conid)| *conid)
        .filter(|conid| !gateway.book.is_fresh(*conid))
        .collect();
    if !missing.is_empty() {
        gateway.await_figures(&missing, PRICES, Figures::is_settled)?;
    }
    let now = gateway.now_ms();
    let mut prices = Vec::with_capacity(known.len());
    let mut refused = None;
    for (ticker, conid) in known {
        let Some(figures) = gateway.book.get(conid) else {
            continue;
        };
        if let Some(why) = figures.refusal() {
            // An agreement that is missing is what the person can do something about.
            if refused.is_none() || matches!(why, Error::Desktop(_)) {
                refused = Some(why);
            }
        } else {
            prices.extend(price_of(ticker, &figures, now));
        }
    }
    match refused {
        Some(why) if prices.is_empty() => Err(why),
        _ => Ok(prices),
    }
}

fn price_of(ticker: &str, figures: &Figures, now_ms: i64) -> Option<Price> {
    let close = figures.price(7741);
    let midpoint = ibkr_listing::parse(ticker).is_some_and(|listing| listing.uses_midpoint());
    let middle = midpoint.then(|| figures.middle()).flatten();
    let (last, basis) = figures
        .last()
        .or(middle.map(|middle| (middle, PriceBasis::Trade)))
        .or(close.map(|close| (close, PriceBasis::PreviousClose)))?;
    Some(Price {
        ticker: ticker.to_owned(),
        last,
        bid: figures.price(84),
        ask: figures.price(86),
        previous_close: close.filter(|_| basis == PriceBasis::Trade),
        trade_at_ms: None,
        received_at_ms: now_ms,
        closed: !is_trading_now(ticker, BarFeed::Regular, now_ms),
        data_kind: figures.kind(),
        basis,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn figures(row: Value) -> Figures {
        let mut figures = Figures::default();
        figures.merge(&row);
        figures
    }

    #[test]
    fn a_price_is_read_as_ibkr_writes_it_and_never_with_a_trade_time() {
        let read = |row| price_of("AAPL", &figures(row), 5);
        let price = read(json!({"_updated":1_702_334_859_712_i64,"conid":265_598,
            "conidEx":"265598","31":"193.18","84":"193.06","86":"193.14","7741":"190.00","6509":"RpB"}))
        .unwrap();
        assert_eq!((price.last, price.basis), (193.18, PriceBasis::Trade));
        assert_eq!((price.bid, price.ask), (Some(193.06), Some(193.14)));
        assert_eq!(price.previous_close, Some(190.0));
        assert_eq!((price.trade_at_ms, price.received_at_ms), (None, 5));
        assert_eq!(price.data_kind, MarketDataKind::Realtime);
        let halted = read(json!({"31":"H1,300.5","7741":"1,290"})).unwrap();
        assert_eq!((halted.last, halted.basis), (1_300.5, PriceBasis::Trade));
        for row in [
            json!({"31":"C1,290","7741":"1,290"}),
            json!({"7741":"1,290"}),
        ] {
            let close = read(row).unwrap();
            assert_eq!(
                (close.last, close.basis),
                (1_290.0, PriceBasis::PreviousClose)
            );
            assert_eq!(close.previous_close, None);
        }
        assert_eq!(read(json!({"84":"-1","86":"0"})), None);
        let pair = figures(json!({"84":"1.10","86":"1.20"}));
        let pair = price_of("EUR.USD@IDEALPRO.USD.CASH.12", &pair, 5).unwrap();
        assert!((pair.last - 1.15).abs() < 1e-9);
        for (text, kind) in [
            ("DPB", MarketDataKind::Delayed),
            ("Z", MarketDataKind::Frozen),
            ("YpB", MarketDataKind::DelayedFrozen),
            ("v", MarketDataKind::Unknown),
        ] {
            assert_eq!(figures(json!({"6509":text})).kind(), kind);
        }
    }

    #[test]
    fn figures_that_come_apart_are_put_together() {
        let book = Book::default();
        book.take(&json!([{"conid":7,"conidEx":"7"}])).unwrap();
        assert_eq!(book.get(7), None, "the first answer only opens the line");
        book.take(&json!([{"conid":7,"84":"10.0","6509":"R"}]))
            .unwrap();
        book.take(&json!([{"conid":7,"31":"10.5"}])).unwrap();
        book.take(&json!([{"conid":7,"84":"10.1"}])).unwrap();
        let held = book.get(7).unwrap();
        assert_eq!((held.price(84), held.trade()), (Some(10.1), Some(10.5)));
        assert!(held.is_settled());
    }

    #[test]
    fn shortened_counts_are_written_out() {
        let read = figures(json!({"87":"1.2M","7638":"3,410","7762":"12500"}));
        assert_eq!(read.count(87), Some(1_200_000));
        assert_eq!(read.count(7638), Some(3_410));
        assert_eq!(read.count(7762), Some(12_500));
    }
}
