//! Searching shares and the latest prices.

use super::{TwsGateway, wire_error};
use ibapi::contracts::tick_types::TickType;
use ibapi::contracts::{Contract, SecurityType};
use ibapi::market_data::MarketDataType;
use ibapi::market_data::realtime::TickTypes;
use ibapi::subscriptions::SubscriptionItem;
use local_charts_market::ports::gateway::{
    BarFeed, Error, MarketDataKind, Price, PriceBasis, Share,
};
use local_charts_market_core::lock::lock;
use std::time::{Duration, Instant};

/// IBKR permits one matching-symbol request per second across this connection.
/// Duplicate lookups share the answer. Never queue a separate quote for each result.
#[derive(Default)]
pub(super) struct Search {
    generation: u64,
    sent: Option<Instant>,
    last: Option<(String, Vec<Share>)>,
}
/// How long a price may take to arrive.
const PRICE_WITHIN: Duration = Duration::from_secs(3);
/// How often concurrent quote streams in a batch are polled when multiple remain open.
const PRICE_READ_EVERY: Duration = Duration::from_millis(20);
/// Maximum number of simultaneous stock `reqMktData` streams in one `prices()` batch.
const QUOTE_BATCH: usize = 8;

/// Maximum simultaneous stock `reqMktData` streams in one batch after reserving lines for another
/// app sharing the same IBKR account (100-line account cap).
fn quote_batch_limit(reserved_lines: usize) -> usize {
    QUOTE_BATCH.min(100usize.saturating_sub(reserved_lines).max(1))
}
/// Maximum number of cached contract detail entries.
const MAX_DETAILS: usize = 2_048;
/// Once both last and close have arrived, how long to wait for a trailing `LastTimestamp` /
/// `DelayedLastTimestamp` string tick before finishing the quote without blocking the batch.
const TIMESTAMP_GRACE: Duration = Duration::from_millis(150);
/// IBKR data-advisory code indicating delayed market data is being delivered.
const DELAYED_DATA_NOTICE: i32 = 10167;

/// What the program says of a share besides where it trades.
#[derive(Clone)]
pub(super) struct Details {
    pub name: String,
    pub fund: bool,
}

pub(super) fn search(gateway: &TwsGateway, query: &str) -> Result<Vec<Share>, Error> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    // Check the active connection before returning any cached search result.
    gateway.connected_client()?;
    let mut lane = lock(&gateway.symbol_search);
    let generation = gateway.generation();
    if lane.generation != generation {
        lane.generation = generation;
        lane.sent = None;
        lane.last = None;
    }
    if let Some(sent) = lane.sent {
        if let Some((held, results)) = &lane.last
            && query.eq_ignore_ascii_case(held)
            && sent.elapsed() < Duration::from_secs(15)
        {
            return Ok(results.clone());
        }
        let remaining = Duration::from_secs(1).saturating_sub(sent.elapsed());
        if !remaining.is_zero() {
            std::thread::sleep(remaining);
        }
    }
    lane.last = None;
    let found = gateway.call(|client| {
        lane.sent = Some(Instant::now());
        client.matching_symbols(query)
    })?;
    let mut shares = Vec::with_capacity(found.len());
    let mut requested = 0;
    for description in found {
        let contract = description.contract;
        if contract.security_type != Some(SecurityType::Stock) {
            continue;
        }
        let ticker = contract.symbol.to_string();
        let exchange = contract.primary_exchange.to_string();
        let currency = contract.currency.to_string();
        // Newer TWS versions include names. Avoid 16 serial round-trips for one
        // keystroke. Fetch the missing type/name for exact ticker hits and a small
        // number of older-server results, without dropping the remaining symbols.
        let exact = query.eq_ignore_ascii_case(&ticker);
        let extra = if exact || (contract.description.is_empty() && requested < 3) {
            requested += 1;
            details(gateway, &ticker, &contract)
        } else {
            None
        };
        let name = extra
            .as_ref()
            .map(|details| details.name.clone())
            .filter(|name| !name.is_empty())
            .or_else(|| (!contract.description.is_empty()).then(|| contract.description.clone()))
            .unwrap_or_else(|| ticker.clone());
        shares.push(Share {
            con_id: contract.contract_id,
            fund: extra.as_ref().is_some_and(|d| d.fund)
                || name.to_uppercase().split_whitespace().any(|s| s == "ETF"),
            name,
            ticker,
            exchange,
            currency,
        });
    }
    lane.generation = gateway.generation();
    lane.last = Some((query.to_owned(), shares.clone()));
    Ok(shares)
}

/// Inserts `details` into `cache`, evicting one entry when at `MAX_DETAILS`.
fn cache_details(
    cache: &mut std::collections::HashMap<String, Details>,
    key: String,
    details: Details,
) {
    if cache.len() >= MAX_DETAILS
        && !cache.contains_key(&key)
        && let Some(evicted) = cache.keys().next().cloned()
    {
        cache.remove(&evicted);
    }
    cache.insert(key, details);
}

/// The name and kind of a share, asked once and kept for the session.
pub(super) fn details(gateway: &TwsGateway, ticker: &str, contract: &Contract) -> Option<Details> {
    let key = format!(
        "{ticker}:{}:{}:{}",
        contract.primary_exchange, contract.currency, contract.contract_id
    );
    if let Some(held) = lock(&gateway.details).get(&key) {
        return Some(held.clone());
    }
    let found = gateway
        .call(|client| client.contract_details(contract).fetch())
        .ok()?;
    let first = found.first()?;
    let details = Details {
        name: first.long_name.clone(),
        fund: first.stock_type.eq_ignore_ascii_case("ETF"),
    };
    cache_details(&mut lock(&gateway.details), key, details.clone());
    Some(details)
}

struct QuoteStream<'a> {
    ticker: &'a str,
    subscription: Option<ibapi::client::blocking::Subscription<TickTypes>>,
    request: Option<super::Request>,
    reported_kind: Option<MarketDataKind>,
    saw_delayed: bool,
    last: Option<f64>,
    close: Option<f64>,
    trade_at_ms: Option<i64>,
    priced_at: Option<Instant>,
    done: bool,
}

impl QuoteStream<'_> {
    fn is_ready(&self) -> bool {
        (self.last.is_some() && self.close.is_some() && self.trade_at_ms.is_some())
            || self
                .priced_at
                .is_some_and(|at| at.elapsed() >= TIMESTAMP_GRACE)
    }

    fn cancel(&mut self) {
        self.subscription.take();
        self.request.take();
        self.done = true;
    }

    fn apply_tick(&mut self, tick: TickTypes) {
        match tick {
            TickTypes::MarketDataType(kind) => {
                let mapped = map_market_data_type(kind);
                if mapped.is_delayed() {
                    self.saw_delayed = true;
                }
                if mapped != MarketDataKind::Unknown {
                    self.reported_kind = Some(mapped);
                }
            }
            // The program sends a last price with the size of the trade, which the
            // client hands over as one item; the close comes alone.
            TickTypes::Price(tick) => {
                if is_delayed_tick(tick.tick_type) {
                    self.saw_delayed = true;
                }
                apply_price_tick(&mut self.last, &mut self.close, tick.tick_type, tick.price);
                if self.last.is_some() && self.close.is_some() {
                    self.priced_at.get_or_insert_with(Instant::now);
                }
            }
            TickTypes::PriceSize(tick) => {
                if is_delayed_tick(tick.price_tick_type) || is_delayed_tick(tick.size_tick_type) {
                    self.saw_delayed = true;
                }
                apply_price_tick(
                    &mut self.last,
                    &mut self.close,
                    tick.price_tick_type,
                    tick.price,
                );
                if self.last.is_some() && self.close.is_some() {
                    self.priced_at.get_or_insert_with(Instant::now);
                }
            }
            TickTypes::Size(tick) => {
                if is_delayed_tick(tick.tick_type) {
                    self.saw_delayed = true;
                }
            }
            TickTypes::String(tick) => match tick.tick_type {
                TickType::LastTimestamp => {
                    if let Some(ms) = parse_epoch_seconds_ms(&tick.value) {
                        self.trade_at_ms = Some(ms);
                    }
                }
                TickType::DelayedLastTimestamp => {
                    self.saw_delayed = true;
                    if let Some(ms) = parse_epoch_seconds_ms(&tick.value) {
                        self.trade_at_ms = Some(ms);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn into_price(self, now_ms: i64) -> Option<Price> {
        let data_kind = resolve_data_kind(self.reported_kind, self.saw_delayed);
        // The close the program streams is the one of the session before; with no trade yet it is
        // the only price there is, and then it is neither a live trade nor a "close before".
        let (basis, price, previous_close, trade_at_ms) = match self.last {
            Some(last) => (PriceBasis::Trade, last, self.close, self.trade_at_ms),
            None => {
                let close = self.close?;
                (PriceBasis::PreviousClose, close, None, None)
            }
        };
        Some(Price {
            ticker: self.ticker.to_owned(),
            last: price,
            previous_close,
            trade_at_ms,
            received_at_ms: now_ms,
            closed: !super::bars::is_trading_now(self.ticker, BarFeed::Regular, now_ms),
            data_kind,
            basis,
        })
    }
}

fn apply_price_tick(last: &mut Option<f64>, close: &mut Option<f64>, kind: TickType, price: f64) {
    if !price.is_finite() || price <= 0.0 {
        return;
    }
    match kind {
        TickType::Last | TickType::DelayedLast => *last = Some(price),
        TickType::Close | TickType::DelayedClose => *close = Some(price),
        _ => {}
    }
}

/// The last trade and the close before it of each share, batched in bounded concurrent groups of
/// streamed prices (`snapshot = false`): a streamed price is the one a person without a snapshot
/// allowance is not charged for, and the one delayed data answers.
pub(super) fn prices(gateway: &TwsGateway, tickers: &[&str]) -> Result<Vec<Price>, Error> {
    let mut unique = Vec::with_capacity(tickers.len());
    let mut seen = std::collections::HashSet::with_capacity(tickers.len());
    for &ticker in tickers {
        if seen.insert(ticker) {
            unique.push(ticker);
        }
    }
    if unique.is_empty() {
        return Ok(Vec::new());
    }
    let _slot = lock(&gateway.stock_quote);
    let mut prices = Vec::with_capacity(unique.len());
    let batch_size = quote_batch_limit(super::config::current().reserved_lines());
    for batch in unique.chunks(batch_size) {
        if read_price_batch(gateway, batch, &mut prices)? {
            break;
        }
    }
    Ok(prices)
}

/// Reads one bounded batch of concurrent quote streams. Returns `Ok(true)` if the connection hit
/// a line/capacity refusal (`100 | 101`) after already gathering earlier prices.
fn read_price_batch(
    gateway: &TwsGateway,
    batch: &[&str],
    prices: &mut Vec<Price>,
) -> Result<bool, Error> {
    let mut streams = Vec::with_capacity(batch.len());
    let mut refused: Option<Error> = None;
    for &ticker in batch {
        let contract = super::bars::contract(ticker);
        match gateway.dispatch(super::Kind::Quote, |client| {
            client.market_data(&contract).subscribe()
        }) {
            Ok((subscription, request)) => streams.push(QuoteStream {
                ticker,
                subscription: Some(subscription),
                request: Some(request),
                reported_kind: None,
                saw_delayed: false,
                last: None,
                close: None,
                trade_at_ms: None,
                priced_at: None,
                done: false,
            }),
            Err(error) => {
                if streams.is_empty() && prices.is_empty() {
                    return Err(error);
                }
                refused.get_or_insert(error);
                break;
            }
        }
    }
    let asked = Instant::now();
    loop {
        let mut open_indices = Vec::new();
        for (idx, stream) in streams.iter_mut().enumerate() {
            if stream.done {
                continue;
            }
            let Some(subscription) = stream.subscription.take() else {
                stream.done = true;
                continue;
            };
            let mut cancelled = false;
            while let Some(item) = subscription.try_next() {
                match item {
                    Ok(SubscriptionItem::Data(tick)) => stream.apply_tick(tick),
                    Ok(SubscriptionItem::Notice(notice)) if notice.code == DELAYED_DATA_NOTICE => {
                        stream.saw_delayed = true;
                    }
                    Ok(SubscriptionItem::Notice(notice)) if notice.is_error() => {
                        let error = gateway.meter.refused(notice.code, notice.message);
                        if matches!(notice.code, 100 | 101) {
                            refused.get_or_insert(error);
                        }
                        cancelled = true;
                        break;
                    }
                    Ok(_) => {}
                    Err(e) => {
                        let error = gateway.meter.record(wire_error(e, || gateway.address()));
                        if matches!(
                            error,
                            Error::Refused {
                                code: 100 | 101,
                                ..
                            }
                        ) {
                            refused.get_or_insert(error);
                        }
                        cancelled = true;
                        break;
                    }
                }
            }
            if cancelled || stream.is_ready() {
                // Drop the subscription before releasing the request guard so active_quotes only
                // decrements after cancellation is sent.
                drop(subscription);
                stream.cancel();
            } else {
                stream.subscription = Some(subscription);
                open_indices.push(idx);
            }
        }
        if open_indices.is_empty() || refused.is_some() {
            break;
        }
        let left = PRICE_WITHIN.saturating_sub(asked.elapsed());
        if left.is_zero() {
            break;
        }
        if open_indices.len() == 1 {
            let stream = &mut streams[open_indices[0]];
            let wait = match stream.priced_at {
                Some(at) => left.min(TIMESTAMP_GRACE.saturating_sub(at.elapsed())),
                None => left,
            };
            if wait.is_zero() {
                stream.cancel();
                break;
            }
            let Some(subscription) = stream.subscription.take() else {
                stream.done = true;
                break;
            };
            let mut cancelled = false;
            match subscription.next_timeout(wait) {
                Some(Ok(SubscriptionItem::Data(tick))) => stream.apply_tick(tick),
                Some(Ok(SubscriptionItem::Notice(notice)))
                    if notice.code == DELAYED_DATA_NOTICE =>
                {
                    stream.saw_delayed = true;
                }
                Some(Ok(SubscriptionItem::Notice(notice))) if notice.is_error() => {
                    let error = gateway.meter.refused(notice.code, notice.message);
                    if matches!(notice.code, 100 | 101) {
                        refused.get_or_insert(error);
                    }
                    cancelled = true;
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => {
                    let error = gateway.meter.record(wire_error(e, || gateway.address()));
                    if matches!(
                        error,
                        Error::Refused {
                            code: 100 | 101,
                            ..
                        }
                    ) {
                        refused.get_or_insert(error);
                    }
                    cancelled = true;
                }
                None => cancelled = true,
            }
            if cancelled || stream.is_ready() {
                drop(subscription);
                stream.cancel();
            } else {
                stream.subscription = Some(subscription);
            }
        } else {
            std::thread::sleep(PRICE_READ_EVERY.min(left));
        }
    }
    let now_ms = (gateway.patience.now_ms)();
    for mut stream in streams {
        stream.cancel();
        if let Some(price) = stream.into_price(now_ms) {
            prices.push(price);
        }
    }
    if let Some(error) = refused {
        if prices.is_empty() {
            return Err(error);
        }
        return Ok(true);
    }
    Ok(false)
}

fn map_market_data_type(kind: MarketDataType) -> MarketDataKind {
    match kind {
        MarketDataType::Realtime => MarketDataKind::Realtime,
        MarketDataType::Frozen => MarketDataKind::Frozen,
        MarketDataType::Delayed => MarketDataKind::Delayed,
        MarketDataType::DelayedFrozen => MarketDataKind::DelayedFrozen,
        MarketDataType::Unknown(_) => MarketDataKind::Unknown,
    }
}

fn is_delayed_tick(kind: TickType) -> bool {
    matches!(
        kind,
        TickType::DelayedBid
            | TickType::DelayedAsk
            | TickType::DelayedLast
            | TickType::DelayedBidSize
            | TickType::DelayedAskSize
            | TickType::DelayedLastSize
            | TickType::DelayedHigh
            | TickType::DelayedLow
            | TickType::DelayedVolume
            | TickType::DelayedClose
            | TickType::DelayedOpen
            | TickType::DelayedLastTimestamp
            | TickType::DelayedHalted
    )
}

fn parse_epoch_seconds_ms(text: &str) -> Option<i64> {
    text.trim()
        .parse::<i64>()
        .ok()
        .filter(|&seconds| seconds > 0)
        .and_then(|seconds| seconds.checked_mul(1_000))
}

fn resolve_data_kind(reported: Option<MarketDataKind>, saw_delayed: bool) -> MarketDataKind {
    match (reported, saw_delayed) {
        (Some(MarketDataKind::DelayedFrozen), _) => MarketDataKind::DelayedFrozen,
        (Some(MarketDataKind::Delayed), _) => MarketDataKind::Delayed,
        (Some(MarketDataKind::Frozen), true) => MarketDataKind::DelayedFrozen,
        (_, true) => MarketDataKind::Delayed,
        (Some(kind), false) => kind,
        (None, false) => MarketDataKind::Unknown,
    }
}

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_finite_or_non_positive_quote_prices_are_ignored() {
        let (mut last, mut close) = (None, None);
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            apply_price_tick(&mut last, &mut close, TickType::Last, bad);
            apply_price_tick(&mut last, &mut close, TickType::DelayedClose, bad);
        }
        assert_eq!((last, close), (None, None));
        apply_price_tick(&mut last, &mut close, TickType::DelayedLast, 123.45);
        apply_price_tick(&mut last, &mut close, TickType::Close, 120.0);
        assert_eq!((last, close), (Some(123.45), Some(120.0)));
    }

    #[test]
    fn details_cache_is_bounded() {
        let mut cache = std::collections::HashMap::new();
        for index in 0..(MAX_DETAILS + 10) {
            cache_details(
                &mut cache,
                format!("T{index}:NASDAQ:USD:{index}"),
                Details {
                    name: format!("Company {index}"),
                    fund: false,
                },
            );
        }
        assert_eq!(cache.len(), MAX_DETAILS);
    }
}
