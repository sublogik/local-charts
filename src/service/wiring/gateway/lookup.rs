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
use local_charts_market_core::market::broker_asset;
use local_charts_market_core::market::ibkr_listing::{self, Kind as AssetKind};
use std::time::{Duration, Instant};

/// Major liquid futures roots resolved to IBKR's active front-month contract via `front_month`
/// when searched with or without a leading `/` or trailing `1!`.
const FUTURE_ROOTS: &[(&str, &str, &str)] = &[
    ("MES", "CME", "USD"),
    ("ES", "CME", "USD"),
    ("MNQ", "CME", "USD"),
    ("NQ", "CME", "USD"),
    ("MYM", "CBOT", "USD"),
    ("YM", "CBOT", "USD"),
    ("M2K", "CME", "USD"),
    ("RTY", "CME", "USD"),
    ("MGC", "COMEX", "USD"),
    ("GC", "COMEX", "USD"),
    ("SIL", "COMEX", "USD"),
    ("SI", "COMEX", "USD"),
    ("HG", "COMEX", "USD"),
    ("MCL", "NYMEX", "USD"),
    ("CL", "NYMEX", "USD"),
    ("NG", "NYMEX", "USD"),
    ("RB", "NYMEX", "USD"),
    ("HO", "NYMEX", "USD"),
    ("ZB", "CBOT", "USD"),
    ("ZN", "CBOT", "USD"),
    ("ZF", "CBOT", "USD"),
    ("ZT", "CBOT", "USD"),
    ("ZC", "CBOT", "USD"),
    ("ZW", "CBOT", "USD"),
    ("ZS", "CBOT", "USD"),
    ("6E", "CME", "USD"),
    ("6J", "CME", "USD"),
    ("6B", "CME", "USD"),
    ("6C", "CME", "USD"),
    ("6A", "CME", "USD"),
    ("6S", "CME", "USD"),
    ("M6E", "CME", "USD"),
    ("MBT", "CME", "USD"),
    ("MET", "CME", "USD"),
    ("VX", "CFE", "USD"),
    ("VXM", "CFE", "USD"),
    ("DAX", "EUREX", "EUR"),
    ("ESTX50", "EUREX", "EUR"),
    ("NKD", "CME", "USD"),
];

const PAXOS_CRYPTO: &[&str] = &["BTC", "ETH", "LTC", "BCH"];
/// Maximum front-month futures probes per search to stay light on TWS `contract_details`.
const MAX_FRONT_MONTH_PROBES: usize = 2;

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

/// What the program says of a contract besides where it trades.
#[derive(Clone)]
pub(super) struct Details {
    pub name: String,
    pub fund: bool,
    pub resolved: Option<Share>,
}

fn map_security_type(sec_type: Option<&SecurityType>) -> Option<AssetKind> {
    match sec_type? {
        SecurityType::Stock => Some(AssetKind::Stock),
        SecurityType::Future => Some(AssetKind::Future),
        SecurityType::Index => Some(AssetKind::Index),
        SecurityType::ForexPair => Some(AssetKind::Forex),
        SecurityType::Commodity => Some(AssetKind::Commodity),
        SecurityType::Crypto => Some(AssetKind::Crypto),
        SecurityType::CFD => Some(AssetKind::Cfd),
        SecurityType::MutualFund => Some(AssetKind::MutualFund),
        SecurityType::Bond => Some(AssetKind::Bond),
        _ => None,
    }
}

fn normalize_search_query(raw: &str) -> (String, bool) {
    let trimmed = raw.trim();
    let (without_prefix, futures_hint) = match trimmed.strip_prefix('/') {
        Some(rest) => (rest.trim(), true),
        None => (trimmed, false),
    };
    let (clean, cont_hint) = match without_prefix.strip_suffix("1!") {
        Some(rest) => (rest.trim(), true),
        None => (without_prefix, false),
    };
    (clean.to_owned(), futures_hint || cont_hint)
}

fn parse_fx_pair(raw: &str) -> Option<(String, String)> {
    let upper = raw.trim().to_ascii_uppercase();
    let joined = upper.replace(['/', '.'], "");
    if joined.len() == 6 && broker_asset::is_valid_fx_pair(&joined) {
        Some((joined[..3].to_owned(), joined[3..6].to_owned()))
    } else {
        None
    }
}

fn resolve_front_month(
    gateway: &TwsGateway,
    root: &str,
    exchange: &str,
    currency: &str,
) -> Option<Share> {
    let key = format!("FUT:{root}:{exchange}:{currency}");
    if let Some(held) = lock(&gateway.details).get(&key) {
        return held.resolved.clone();
    }
    let query = Contract::continuous_futures(root)
        .on_exchange(exchange)
        .in_currency(currency)
        .build();
    let resolved = gateway
        .call(|client| client.front_month(&query))
        .ok()
        .map(|details| {
            let c = details.contract;
            let ticker = if !c.local_symbol.is_empty() {
                c.local_symbol
            } else {
                c.symbol.to_string()
            };
            let exchange = if !c.exchange.is_empty() {
                c.exchange.to_string()
            } else {
                exchange.to_owned()
            };
            let currency = if !c.currency.0.is_empty() {
                c.currency.to_string()
            } else {
                currency.to_owned()
            };
            let name = if !details.long_name.is_empty() {
                details.long_name
            } else {
                format!("{root} Futures")
            };
            Share {
                con_id: c.contract_id,
                kind: AssetKind::Future,
                ticker,
                name,
                exchange,
                currency,
                fund: false,
            }
        });
    cache_details(
        &mut lock(&gateway.details),
        key,
        Details {
            name: String::new(),
            fund: false,
            resolved: resolved.clone(),
        },
    );
    resolved
}

fn resolve_direct_contract(
    gateway: &TwsGateway,
    cache_key: String,
    kind: AssetKind,
    query: &Contract,
    fallback_ticker: String,
    fallback_exchange: String,
    fallback_currency: String,
) -> Option<Share> {
    if let Some(held) = lock(&gateway.details).get(&cache_key) {
        return held.resolved.clone();
    }
    let resolved = gateway
        .call(|client| client.contract_details(query).fetch())
        .ok()
        .and_then(|rows| rows.into_iter().next())
        .map(|details| {
            let c = details.contract;
            let exchange = if !c.exchange.is_empty() {
                c.exchange.to_string()
            } else {
                fallback_exchange
            };
            let currency = if !c.currency.0.is_empty() {
                c.currency.to_string()
            } else {
                fallback_currency
            };
            let name = if !details.long_name.is_empty() {
                details.long_name
            } else {
                fallback_ticker.clone()
            };
            Share {
                con_id: c.contract_id,
                kind,
                ticker: fallback_ticker,
                name,
                exchange,
                currency,
                fund: false,
            }
        });
    cache_details(
        &mut lock(&gateway.details),
        cache_key,
        Details {
            name: String::new(),
            fund: false,
            resolved: resolved.clone(),
        },
    );
    resolved
}

pub(super) fn search(gateway: &TwsGateway, raw_query: &str) -> Result<Vec<Share>, Error> {
    let (query, _futures_hint) = normalize_search_query(raw_query);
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
        client.matching_symbols(&query)
    })?;
    let mut shares = Vec::with_capacity(found.len());
    let mut seen_ids = std::collections::HashSet::with_capacity(found.len());
    let mut requested = 0;
    let mut fut_candidates: Vec<(String, String, String)> = Vec::new();
    for description in found {
        let contract = description.contract;
        let Some(kind) = map_security_type(contract.security_type.as_ref()) else {
            continue;
        };
        let raw_symbol = contract.symbol.to_string();
        let currency = contract.currency.to_string();
        let exchange = match kind {
            AssetKind::Stock | AssetKind::Cfd => contract.primary_exchange.to_string(),
            AssetKind::Forex if contract.exchange.is_empty() => "IDEALPRO".to_owned(),
            _ if !contract.exchange.is_empty() => contract.exchange.to_string(),
            _ => contract.primary_exchange.to_string(),
        };
        let ticker = match kind {
            AssetKind::Future if !contract.local_symbol.is_empty() => contract.local_symbol.clone(),
            AssetKind::Forex if !raw_symbol.contains('.') && !currency.is_empty() => {
                format!("{raw_symbol}.{currency}")
            }
            _ => raw_symbol.clone(),
        };
        let exact = query.eq_ignore_ascii_case(&raw_symbol) || query.eq_ignore_ascii_case(&ticker);
        let extra = if kind == AssetKind::Stock
            && (exact || (contract.description.is_empty() && requested < 3))
        {
            requested += 1;
            details(gateway, &raw_symbol, &contract)
        } else {
            None
        };
        let name = extra
            .as_ref()
            .map(|details| details.name.clone())
            .filter(|name| !name.is_empty())
            .or_else(|| (!contract.description.is_empty()).then(|| contract.description.clone()))
            .unwrap_or_else(|| ticker.clone());
        let fund = kind == AssetKind::Stock
            && (extra.as_ref().is_some_and(|d| d.fund)
                || name.to_uppercase().split_whitespace().any(|s| s == "ETF"));
        if description
            .derivative_security_types
            .iter()
            .any(|t| matches!(t, SecurityType::Future))
            && let Some(&(root, exch, ccy)) = FUTURE_ROOTS
                .iter()
                .find(|(root, _, _)| root.eq_ignore_ascii_case(&raw_symbol))
            && !fut_candidates.iter().any(|(r, _, _)| r == root)
        {
            fut_candidates.push((root.to_owned(), exch.to_owned(), ccy.to_owned()));
        }
        if seen_ids.insert(contract.contract_id) {
            shares.push(Share {
                con_id: contract.contract_id,
                kind,
                fund,
                name,
                ticker,
                exchange,
                currency,
            });
        }
    }

    // Resolve matching futures roots (with or without leading `/` or `1!`) to their active front
    // month contract, capped at MAX_FRONT_MONTH_PROBES per search.
    let upper = query.to_ascii_uppercase();
    for &(root, exch, ccy) in FUTURE_ROOTS {
        if root == upper && !fut_candidates.iter().any(|(r, _, _)| r == root) {
            fut_candidates.insert(0, (root.to_owned(), exch.to_owned(), ccy.to_owned()));
        }
    }
    for &(root, exch, ccy) in FUTURE_ROOTS {
        if fut_candidates.len() >= MAX_FRONT_MONTH_PROBES {
            break;
        }
        if root.starts_with(&upper)
            && root != upper
            && upper.len() >= 2
            && !fut_candidates.iter().any(|(r, _, _)| r == root)
        {
            fut_candidates.push((root.to_owned(), exch.to_owned(), ccy.to_owned()));
        }
    }
    let has_future = shares.iter().any(|s| s.kind == AssetKind::Future);
    if !has_future {
        for (root, exch, ccy) in fut_candidates.into_iter().take(MAX_FRONT_MONTH_PROBES) {
            if let Some(front) = resolve_front_month(gateway, &root, &exch, &ccy)
                && seen_ids.insert(front.con_id)
            {
                shares.insert(0, front);
            }
        }
    }

    // Direct IDEALPRO forex resolution when searching e.g. `EURUSD`, `EUR/USD`, or `EUR.USD`.
    if let Some((base, quote)) = parse_fx_pair(&query)
        && !shares.iter().any(|s| {
            s.kind == AssetKind::Forex && s.ticker.eq_ignore_ascii_case(&format!("{base}.{quote}"))
        })
    {
        let fx_query = Contract::forex(base.as_str(), quote.as_str()).build();
        let cache_key = format!("CASH:{base}.{quote}:IDEALPRO");
        if let Some(pair) = resolve_direct_contract(
            gateway,
            cache_key,
            AssetKind::Forex,
            &fx_query,
            format!("{base}.{quote}"),
            "IDEALPRO".to_owned(),
            quote,
        ) && seen_ids.insert(pair.con_id)
        {
            shares.insert(0, pair);
        }
    }

    // Direct PAXOS crypto resolution when searching `BTC`, `BTCUSD`, `ETH`, `ETHUSD`, etc.
    let crypto_base = upper
        .strip_suffix("USD")
        .filter(|b| !b.is_empty())
        .unwrap_or(upper.as_str());
    if PAXOS_CRYPTO.contains(&crypto_base)
        && !shares
            .iter()
            .any(|s| s.kind == AssetKind::Crypto && s.ticker.eq_ignore_ascii_case(crypto_base))
    {
        let crypto_query = Contract::crypto(crypto_base)
            .on_exchange("PAXOS")
            .in_currency("USD")
            .build();
        let cache_key = format!("CRYPTO:{crypto_base}:PAXOS:USD");
        if let Some(coin) = resolve_direct_contract(
            gateway,
            cache_key,
            AssetKind::Crypto,
            &crypto_query,
            crypto_base.to_owned(),
            "PAXOS".to_owned(),
            "USD".to_owned(),
        ) && seen_ids.insert(coin.con_id)
        {
            shares.push(coin);
        }
    }

    lane.generation = gateway.generation();
    lane.last = Some((query, shares.clone()));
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
        resolved: None,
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
    midpoint: bool,
    last: Option<f64>,
    bid: Option<f64>,
    ask: Option<f64>,
    close: Option<f64>,
    trade_at_ms: Option<i64>,
    priced_at: Option<Instant>,
    done: bool,
}

impl QuoteStream<'_> {
    fn has_price(&self) -> bool {
        self.last.is_some() || (self.midpoint && self.bid.is_some() && self.ask.is_some())
    }

    fn is_ready(&self) -> bool {
        (self.last.is_some() && self.close.is_some() && self.trade_at_ms.is_some())
            || (self.midpoint && self.bid.is_some() && self.ask.is_some() && self.close.is_some())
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
                apply_quote_tick(
                    &mut self.last,
                    &mut self.bid,
                    &mut self.ask,
                    &mut self.close,
                    tick.tick_type,
                    tick.price,
                );
                if self.has_price() && self.close.is_some() {
                    self.priced_at.get_or_insert_with(Instant::now);
                }
            }
            TickTypes::PriceSize(tick) => {
                if is_delayed_tick(tick.price_tick_type) || is_delayed_tick(tick.size_tick_type) {
                    self.saw_delayed = true;
                }
                apply_quote_tick(
                    &mut self.last,
                    &mut self.bid,
                    &mut self.ask,
                    &mut self.close,
                    tick.price_tick_type,
                    tick.price,
                );
                if self.has_price() && self.close.is_some() {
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
        let mid = match (self.bid, self.ask) {
            (Some(bid), Some(ask)) if self.midpoint => Some((bid + ask) * 0.5),
            _ => None,
        };
        // The close the program streams is the one of the session before; with no trade (or
        // midpoint for FX/CFD) yet it is the only price there is, and then it is neither a live
        // trade nor a "close before".
        let (basis, price, previous_close, trade_at_ms) = match self.last.or(mid) {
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

fn apply_quote_tick(
    last: &mut Option<f64>,
    bid: &mut Option<f64>,
    ask: &mut Option<f64>,
    close: &mut Option<f64>,
    kind: TickType,
    price: f64,
) {
    if !price.is_finite() || price <= 0.0 {
        return;
    }
    match kind {
        TickType::Last | TickType::DelayedLast => *last = Some(price),
        TickType::Bid | TickType::DelayedBid => *bid = Some(price),
        TickType::Ask | TickType::DelayedAsk => *ask = Some(price),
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
                midpoint: ibkr_listing::parse(ticker).is_some_and(|l| l.uses_midpoint()),
                last: None,
                bid: None,
                ask: None,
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
        let (mut last, mut bid, mut ask, mut close) = (None, None, None, None);
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            apply_quote_tick(
                &mut last,
                &mut bid,
                &mut ask,
                &mut close,
                TickType::Last,
                bad,
            );
            apply_quote_tick(
                &mut last,
                &mut bid,
                &mut ask,
                &mut close,
                TickType::DelayedClose,
                bad,
            );
        }
        assert_eq!((last, bid, ask, close), (None, None, None, None));
        apply_quote_tick(
            &mut last,
            &mut bid,
            &mut ask,
            &mut close,
            TickType::DelayedLast,
            123.45,
        );
        apply_quote_tick(
            &mut last,
            &mut bid,
            &mut ask,
            &mut close,
            TickType::Close,
            120.0,
        );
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
                    resolved: None,
                },
            );
        }
        assert_eq!(cache.len(), MAX_DETAILS);
    }
}
