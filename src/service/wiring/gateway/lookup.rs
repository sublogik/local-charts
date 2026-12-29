//! Searching shares and the latest prices.

use super::{
    TwsGateway,
    futures::{Cache, Family},
    wire_error,
};
use ibapi::contracts::tick_types::TickType;
use ibapi::contracts::{Contract, ContractDescription, SecurityType};
use ibapi::market_data::MarketDataType;
use ibapi::market_data::realtime::TickTypes;
use ibapi::subscriptions::SubscriptionItem;
use local_charts_market::ports::gateway::{
    BarFeed, Error, MarketDataKind, Price, PriceBasis, Share,
};
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::ibkr_listing::{self, Kind as AssetKind};
use local_charts_market_core::market::{broker_asset, session};
use std::time::{Duration, Instant};

pub(in crate::service::wiring) const PAXOS_CRYPTO: &[&str] = &["BTC", "ETH", "LTC", "BCH"];
/// IBKR permits one matching-symbol request per second across this connection.
/// Duplicate lookups share the answer. Never queue a separate quote for each result.
#[derive(Default)]
pub(super) struct Search {
    generation: u64,
    sent: Option<Instant>,
    futures: Cache,
}
/// Confirmed definitions, never prices. Keep completed requests out of
/// the socket lock so every picker can answer even during another search.
#[derive(Default)]
pub(in crate::service::wiring) struct Directory {
    pub(in crate::service::wiring) last_sent: Option<Instant>,
    responses: std::collections::VecDeque<Symbols>,
}

struct Symbols {
    query: String,
    generation: u64,
    expires: Instant,
    trading_day: i64,
    rows: Vec<Share>,
}

impl Directory {
    const CAPACITY: usize = 128;
    const LIFETIME: Duration = Duration::from_secs(15 * 60);

    pub(in crate::service::wiring) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(in crate::service::wiring) fn remember(
        &mut self,
        generation: u64,
        query: &str,
        rows: &[Share],
        now: Instant,
    ) {
        let query = query.trim();
        if query.len() > 128 || rows.len() > 256 {
            return;
        }
        self.responses.retain(|s| {
            s.generation == generation && s.expires > now && !s.query.eq_ignore_ascii_case(query)
        });
        // A chain is also cached by trading date in futures::Cache. Never
        // let this directory hide an expiry or an overnight rollover.
        let chain = rows
            .iter()
            .any(|r| matches!(r.kind, AssetKind::Future | AssetKind::ContinuousFuture));
        self.responses.truncate(Self::CAPACITY - 1);
        let ttl = if chain || rows.is_empty() {
            Duration::from_secs(15)
        } else {
            Self::LIFETIME
        };
        self.responses.push_front(Symbols {
            generation,
            query: query.to_owned(),
            expires: now + ttl,
            trading_day: session::local_day(now_ms()),
            rows: rows.to_vec(),
        });
    }

    pub(in crate::service::wiring) fn exact(
        &self,
        generation: u64,
        query: &str,
        now: Instant,
    ) -> Option<Vec<Share>> {
        let day = session::local_day(now_ms());
        self.responses
            .iter()
            .find(|s| {
                s.generation == generation
                    && s.expires > now
                    && s.trading_day == day
                    && s.query.eq_ignore_ascii_case(query.trim())
            })
            .map(|s| s.rows.clone())
    }

    pub(in crate::service::wiring) fn lookup(
        &self,
        generation: u64,
        query: &str,
        now: Instant,
    ) -> Option<(Vec<Share>, bool)> {
        if let Some(rows) = self.exact(generation, query, now) {
            return Some((rows, true));
        }
        let prefix = query.trim().to_ascii_uppercase();
        if prefix.is_empty() || prefix.starts_with('/') || prefix.ends_with('!') {
            return None;
        }
        // A prefix may offer a listing but cannot prove that it is the
        // whole answer. Never turn a partial result into a negative hit.
        let mut seen = std::collections::HashSet::new();
        let day = session::local_day(now_ms());
        let rows: Vec<_> = self
            .responses
            .iter()
            .filter(|s| s.generation == generation && s.expires > now && s.trading_day == day)
            .flat_map(|s| &s.rows)
            .filter(|r| {
                !matches!(r.kind, AssetKind::Future | AssetKind::ContinuousFuture)
                    && r.ticker
                        .get(..prefix.len())
                        .is_some_and(|start| start.eq_ignore_ascii_case(&prefix))
                    && seen.insert((r.kind, r.con_id))
            })
            .take(32)
            .cloned()
            .collect();
        (!rows.is_empty()).then_some((rows, false))
    }
}

/// How long a price may take to arrive.
pub(super) const PRICE_WITHIN: Duration = Duration::from_secs(3);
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
/// Recheck direct forex and cryptocurrency mappings on a later search.
const DIRECT_TTL: Duration = Duration::from_secs(15 * 60);
/// Once both last and close have arrived, how long to wait for a trailing `LastTimestamp` /
/// `DelayedLastTimestamp` string tick before finishing the quote without blocking the batch.
const TIMESTAMP_GRACE: Duration = Duration::from_millis(150);
/// IBKR data-advisory code indicating delayed market data is being delivered.
pub(super) const DELAYED_DATA_NOTICE: i32 = 10167;

/// What the program says of a contract besides where it trades.
#[derive(Clone)]
pub(super) struct Details {
    pub name: String,
    pub fund: bool,
    resolved: Option<(Instant, Share)>,
}

fn map_security_type(sec_type: Option<&SecurityType>) -> Option<AssetKind> {
    match sec_type? {
        SecurityType::Stock => Some(AssetKind::Stock),
        SecurityType::Future => Some(AssetKind::Future),
        SecurityType::ContinuousFuture => Some(AssetKind::ContinuousFuture),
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

pub(in crate::service::wiring) fn normalize_search_query(raw: &str) -> (String, bool) {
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

pub(in crate::service::wiring) fn parse_fx_pair(raw: &str) -> Option<(String, String)> {
    let upper = raw.trim().to_ascii_uppercase();
    // The market adapter uses the broker's class-share spelling, converting
    // dots (including the separator in EUR.USD) into spaces.
    let joined = upper.replace(['/', '.', ' '], "");
    if joined.len() == 6 && broker_asset::is_valid_fx_pair(&joined) {
        Some((joined[..3].to_owned(), joined[3..6].to_owned()))
    } else {
        None
    }
}

/// A failed lookup (including a transient outage) says nothing about a later
/// search. Only cache successful, usable answers from this connection.
fn resolve_cached(
    gateway: &TwsGateway,
    key: String,
    now: Instant,
    fetch: impl FnOnce() -> Option<Share>,
) -> Option<Share> {
    let generation = gateway.generation();
    if let Some(Details {
        resolved: Some((at, held)),
        ..
    }) = lock(&gateway.details).get(&key)
        && now.saturating_duration_since(*at) < DIRECT_TTL
    {
        return Some(held.clone());
    }
    // The gateway may reconnect in fetch(). Never hold the details lock across I/O.
    let share = fetch().filter(|share| share.con_id > 0)?;
    let mut cache = lock(&gateway.details);
    if gateway.generation() != generation {
        return None;
    }
    cache_details(
        &mut cache,
        key,
        Details {
            name: String::new(),
            fund: false,
            resolved: Some((now, share.clone())),
        },
    );
    Some(share)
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
    resolve_cached(gateway, cache_key, Instant::now(), || {
        gateway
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
                    future: None,
                    ticker: fallback_ticker,
                    name,
                    exchange,
                    currency,
                    fund: false,
                }
            })
    })
}

fn matching_symbols(
    gateway: &TwsGateway,
    lane: &mut Search,
    query: &str,
) -> Result<Vec<ContractDescription>, Error> {
    if let Some(sent) = lane.sent {
        let remaining = Duration::from_secs(1).saturating_sub(sent.elapsed());
        if !remaining.is_zero() {
            std::thread::sleep(remaining);
        }
    }
    gateway.call(|client| {
        lane.sent = Some(Instant::now());
        lock(&gateway.directory).last_sent = lane.sent;
        client.matching_symbols(query)
    })
}

pub(super) fn search(gateway: &TwsGateway, raw_query: &str) -> Result<Vec<Share>, Error> {
    let (query, futures_hint) = normalize_search_query(raw_query);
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
        lane.futures = Cache::default();
    }
    if let Some(rows) = lock(&gateway.directory).exact(generation, raw_query, Instant::now()) {
        return Ok(rows);
    }
    let requested_future = ibkr_listing::future_query(raw_query);
    if let Some(wanted) = requested_future
        && (wanted.month.is_some() || futures_hint)
    {
        let rows = lane.futures.family(gateway, &wanted.into(), Some(wanted))?;
        if gateway.generation() != generation {
            return Err(Error::Disconnected);
        }
        lock(&gateway.directory).remember(generation, raw_query, &rows, Instant::now());
        return Ok(rows);
    }
    let mut families: Vec<Family> = requested_future.into_iter().map(Family::from).collect();
    let possible = ibkr_listing::possible_root(raw_query);
    let named = ibkr_listing::dated_root(&query).is_some();
    if requested_future.is_none()
        && let Some(root) = possible
    {
        families = lane.futures.known_families(root);
        if families.is_empty() && futures_hint {
            // reqMatchingSymbols indexes shares and cannot be relied on
            // for futures. Request the exact root and instrument type.
            // Only fully qualified contracts in the response are usable.
            families.push(Family::new(root, "", ""));
        }
    }
    // An unfamiliar stock such as ZQXH7 can look like a contract month.
    // A confirmed family or an explicit futures search can bypass shares.
    let found = if !families.is_empty() && (futures_hint || named) {
        Vec::new()
    } else {
        match matching_symbols(gateway, &mut lane, &query) {
            Ok(found) => found,
            Err(Error::Refused { code: 200, .. }) if !families.is_empty() || possible.is_some() => {
                Vec::new()
            }
            Err(error) => return Err(error),
        }
    };
    // An unknown plain root may not be in the share index at all. A single
    // exact contract search can still identify it. Avoid name searches,
    // stock numbers, currency pairs and the dedicated crypto path.
    let speculative = families.is_empty() && !futures_hint;
    if (found.is_empty()
        || (named
            && !found
                .iter()
                .any(|s| query.eq_ignore_ascii_case(&s.contract.symbol.to_string()))))
        && families.is_empty()
        && let Some(root) = possible
        && parse_fx_pair(&query).is_none()
        && !PAXOS_CRYPTO.contains(&query.to_ascii_uppercase().trim_end_matches("USD"))
    {
        families.push(Family::new(root, "", ""));
    }
    let mut shares = Vec::with_capacity(found.len());
    let mut seen_ids = std::collections::HashSet::with_capacity(found.len());
    let mut requested = 0;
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
            && requested_future.is_none()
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
        // For a family outside the built-in shortcuts, use the broker's
        // exact exchange listing. Do not guess a venue from a stock that merely
        // has futures as a derivative.
        if let Some(family) = Family::from_listing(&contract, &query)
            && !families.contains(&family)
        {
            families.push(family);
        }
        if seen_ids.insert(contract.contract_id) {
            shares.push(Share {
                con_id: contract.contract_id,
                kind,
                future: None,
                fund,
                name,
                ticker,
                exchange,
                currency,
            });
        }
    }

    // A broker may return just one future from matching_symbols. Expand
    // exact families with contract details; preserve non-futures sharing the
    // ticker. The continuous series can legitimately share a dated conId.
    let mut chains = Vec::new();
    let mut failure = None;
    for family in families {
        match lane
            .futures
            .family(gateway, &family, family.parse(raw_query))
        {
            Ok(rows) => chains.extend(rows),
            // A failed guess for an ordinary symbol is an empty search.
            // Real connection and entitlement problems remain visible.
            Err(Error::Refused { code: 200, .. }) if speculative && family.unqualified() => {}
            Err(error) => failure = Some(error),
        }
    }
    if !chains.is_empty() {
        shares.retain(|s| !matches!(s.kind, AssetKind::Future | AssetKind::ContinuousFuture));
        chains.append(&mut shares);
        shares = chains;
    } else if shares.is_empty()
        && let Some(error) = failure
    {
        return Err(error);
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
    let upper = query.to_ascii_uppercase();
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

    if gateway.generation() != generation {
        return Err(Error::Disconnected);
    }
    lock(&gateway.directory).remember(generation, raw_query, &shares, Instant::now());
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
            bid: self.bid,
            ask: self.ask,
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
    let value = (price.is_finite() && price > 0.0).then_some(price);
    match kind {
        // A side withdrawn later in the same batch supersedes the earlier tick.
        TickType::Bid | TickType::DelayedBid => *bid = value,
        TickType::Ask | TickType::DelayedAsk => *ask = value,
        TickType::Last | TickType::DelayedLast if value.is_some() => *last = value,
        TickType::Close | TickType::DelayedClose if value.is_some() => *close = value,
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
        if !local_charts_market_core::DataSource::Ibkr.is_continuous_future(ticker)
            && seen.insert(ticker)
        {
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
        let left = gateway.patience.price.saturating_sub(asked.elapsed());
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
    fn broker_fx_symbols_survive_class_share_normalization() {
        for text in ["EURUSD", "eur/usd", "EUR.USD", "EUR USD"] {
            assert_eq!(
                parse_fx_pair(text),
                Some(("EUR".to_owned(), "USD".to_owned()))
            );
        }
        assert_eq!(parse_fx_pair("BRK B"), None);
    }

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
        for (kind, value) in [
            (TickType::Bid, 123.44),
            (TickType::Ask, 123.46),
            (TickType::Ask, -1.0),
        ] {
            apply_quote_tick(&mut last, &mut bid, &mut ask, &mut close, kind, value);
        }
        let at = 1_794_580_200_000;
        let stream = QuoteStream {
            ticker: "AAPL",
            subscription: None,
            request: None,
            reported_kind: Some(MarketDataKind::Realtime),
            saw_delayed: false,
            midpoint: false,
            last,
            bid,
            ask,
            close,
            trade_at_ms: Some(at),
            priced_at: None,
            done: false,
        };
        assert!(stream.is_ready(), "do not wait for a missing side");
        let quote = stream.into_price(at + 250).unwrap();
        assert_eq!((quote.bid, quote.ask), (Some(123.44), None));
        assert_eq!((quote.last, quote.previous_close), (123.45, Some(120.0)));
        assert_eq!(quote.basis, PriceBasis::Trade);
        assert_eq!(quote.trade_at_ms, Some(at));
    }

    #[test]
    fn contract_resolution_retries_after_errors_and_refreshes_old_mappings() {
        let gateway = TwsGateway::default();
        let key = "FUT:ES:CME:USD";
        let future = |ticker: &str, con_id| Share {
            kind: AssetKind::Future,
            future: None,
            ticker: ticker.to_owned(),
            con_id,
            exchange: "CME".to_owned(),
            currency: "USD".to_owned(),
            name: String::new(),
            fund: false,
        };
        let first = future("ESH7", 123);
        let next = future("ESM7", 456);
        let now = Instant::now();
        let later = now + DIRECT_TTL;
        assert_eq!(resolve_cached(&gateway, key.into(), now, || None), None);
        assert_eq!(
            resolve_cached(&gateway, key.into(), now, || Some(future("ES", 0))),
            None
        );
        assert!(lock(&gateway.details).is_empty());
        assert_eq!(
            resolve_cached(&gateway, key.into(), now, || Some(first.clone())),
            Some(first.clone())
        );
        assert_eq!(
            resolve_cached(&gateway, key.into(), now, || panic!(
                "fresh contract refetched"
            )),
            Some(first)
        );
        assert_eq!(resolve_cached(&gateway, key.into(), later, || None), None);
        assert_eq!(
            resolve_cached(&gateway, key.into(), later, || Some(next.clone())),
            Some(next)
        );
        // A reconnection during another lookup clears the old session's cache.
        assert_eq!(
            resolve_cached(&gateway, "CASH:EUR.USD:IDEALPRO".into(), later, || {
                gateway.reset();
                Some(Share {
                    kind: AssetKind::Forex,
                    ..future("EUR.USD", 789)
                })
            }),
            None
        );
        assert!(lock(&gateway.details).is_empty());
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
