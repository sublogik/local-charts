//! Searching shares and the latest prices.

use super::{
    TwsGateway,
    futures::{Cache, Family},
    wire_error,
};
use crate::service::cache::{display, memory};
use ibapi::contracts::tick_types::TickType;
use ibapi::contracts::{Contract, ContractDescription, SecurityType};
use ibapi::market_data::MarketDataType;
use ibapi::market_data::realtime::TickTypes;
use ibapi::subscriptions::SubscriptionItem;
use local_charts_market::ports::gateway::{
    BarFeed, Error, MarketDataKind, Price, PriceBasis, Priced, Share,
};
use local_charts_market_core::cache::{Budget, Class, Resident};
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::ibkr_listing::{self, Kind as AssetKind};
use local_charts_market_core::market::{broker_asset, session};
use std::sync::Arc;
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
pub(in crate::service::wiring) struct Directory {
    pool: Budget,
    pub(in crate::service::wiring) last_sent: Option<Instant>,
    responses: std::collections::VecDeque<Symbols>,
}

impl Default for Directory {
    fn default() -> Self {
        Self {
            pool: memory().clone(),
            last_sent: None,
            responses: Default::default(),
        }
    }
}

fn text_bytes(row: &Share) -> usize {
    row.ticker.capacity()
        + row.name.capacity()
        + row.exchange.capacity()
        + row.currency.capacity()
        + row
            .future
            .as_ref()
            .map_or(0, |expiry| expiry.root.capacity())
}

pub(super) fn keep_rows(
    pool: &Budget,
    key_bytes: usize,
    rows: Arc<Vec<Share>>,
) -> Resident<Vec<Share>> {
    let bytes = key_bytes
        + size_of::<Vec<Share>>()
        + rows.capacity() * size_of::<Share>()
        + rows.iter().map(text_bytes).sum::<usize>();
    pool.keep(Class::Parsed, bytes, rows)
}

struct Symbols {
    query: String,
    generation: u64,
    expires: Instant,
    trading_day: i64,
    rows: Resident<Vec<Share>>,
}

impl Directory {
    const CAPACITY: usize = 128;
    const LIFETIME: Duration = Duration::from_secs(15 * 60);

    pub(in crate::service::wiring) fn clear(&mut self) {
        self.last_sent = None;
        self.responses.clear();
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
            s.generation == generation
                && s.expires > now
                && s.rows.is_resident()
                && !s.query.eq_ignore_ascii_case(query)
        });
        // A chain is also cached by trading date in futures::Cache. Never
        // let this directory hide an expiry or an overnight rollover.
        let chain = rows
            .iter()
            .any(|r| matches!(r.kind, AssetKind::Future | AssetKind::ContinuousFuture));
        if self.responses.len() >= Self::CAPACITY
            && let Some(index) = self.responses.iter().rposition(|s| !s.rows.is_pinned())
        {
            self.responses.remove(index);
        }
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
            rows: keep_rows(
                &self.pool,
                size_of::<Symbols>() + query.len(),
                Arc::new(rows.to_vec()),
            ),
        });
    }

    pub(in crate::service::wiring) fn exact(
        &self,
        generation: u64,
        query: &str,
        now: Instant,
    ) -> Option<Vec<Share>> {
        let day = session::local_day(now_ms());
        let rows = self
            .responses
            .iter()
            .find(|s| {
                s.generation == generation
                    && s.expires > now
                    && s.trading_day == day
                    && s.query.eq_ignore_ascii_case(query.trim())
            })
            .and_then(|s| s.rows.get())?;
        display::show(&rows);
        Some((*rows).clone())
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
        let mut rows = Vec::new();
        for answer in &self.responses {
            if answer.generation != generation || answer.expires <= now || answer.trading_day != day
            {
                continue;
            }
            let Some(held) = answer.rows.get() else {
                continue;
            };
            let before = rows.len();
            rows.extend(
                held.iter()
                    .filter(|r| {
                        !matches!(r.kind, AssetKind::Future | AssetKind::ContinuousFuture)
                            && r.ticker
                                .get(..prefix.len())
                                .is_some_and(|start| start.eq_ignore_ascii_case(&prefix))
                            && seen.insert((r.kind, r.con_id))
                    })
                    .take(32 - before)
                    .cloned(),
            );
            if rows.len() > before {
                display::show(&held);
            }
            if rows.len() == 32 {
                break;
            }
        }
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
/// Once price and close have arrived, how long to wait for a trailing trade timestamp
/// or the data mode of a midpoint before finishing the quote.
const TIMESTAMP_GRACE: Duration = Duration::from_millis(150);
/// IBKR data-advisory code indicating delayed market data is being delivered.
pub(super) const DELAYED_DATA_NOTICE: i32 = 10167;

/// Only definitions for this connection. An answer that arrives while a
/// gateway is being reset cannot supply a tick size on the next connection.
pub(super) struct Details {
    generation: u64,
    value: Resident<Definition>,
}

impl Details {
    fn get(&self, generation: u64) -> Option<Arc<Definition>> {
        if self.generation != generation {
            return None;
        }
        self.value.get()
    }
}

/// What the program says of a contract besides where it trades.
#[derive(Clone)]
pub(super) struct Definition {
    pub name: String,
    pub fund: bool,
    /// Where a share is listed. Empty where the program does not say.
    pub exchange: String,
    /// The smallest step between two prices.
    pub tick: Option<f64>,
    /// IBKR's number of the contract; 0 where it is not said.
    pub con_id: i32,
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
    if let Some(details) = lock(&gateway.details)
        .get(&key)
        .and_then(|d| d.get(generation))
        && let Some((at, held)) = &details.resolved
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
        memory(),
        generation,
        key,
        Definition {
            name: String::new(),
            fund: false,
            exchange: String::new(),
            tick: None,
            con_id: share.con_id,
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
    pool: &Budget,
    generation: u64,
    key: String,
    details: Definition,
) {
    if cache.len() >= MAX_DETAILS
        && !cache.contains_key(&key)
        && let Some(evicted) = cache
            .iter()
            .filter(|(_, d)| !d.value.is_pinned())
            .min_by_key(|(_, d)| d.generation == generation && d.value.is_resident())
            .map(|(key, _)| key.clone())
    {
        cache.remove(&evicted);
    }
    let bytes = size_of::<Definition>()
        + key.capacity()
        + details.name.capacity()
        + details.exchange.capacity()
        + details
            .resolved
            .as_ref()
            .map_or(0, |(_, row)| text_bytes(row));
    cache.insert(
        key,
        Details {
            generation,
            value: pool.keep(Class::Parsed, bytes, Arc::new(details)),
        },
    );
}

/// The name and kind of a share, valid only for the current connection.
pub(super) fn details(
    gateway: &TwsGateway,
    ticker: &str,
    contract: &Contract,
) -> Option<Definition> {
    let generation = gateway.generation();
    let key = format!(
        "{ticker}:{}:{}:{}",
        contract.primary_exchange, contract.currency, contract.contract_id
    );
    if let Some(held) = lock(&gateway.details)
        .get(&key)
        .and_then(|d| d.get(generation))
    {
        return Some((*held).clone());
    }
    let found = gateway
        .call(|client| client.contract_details(contract).fetch())
        .ok()?;
    let first = found.first()?;
    let details = Definition {
        name: first.long_name.clone(),
        fund: first.stock_type.eq_ignore_ascii_case("ETF"),
        exchange: first.contract.primary_exchange.to_string(),
        tick: Some(first.min_tick).filter(|tick| tick.is_finite() && *tick > 0.0),
        con_id: first.contract.contract_id,
        resolved: None,
    };
    let mut cache = lock(&gateway.details);
    if generation != gateway.generation() {
        return None;
    }
    cache_details(&mut cache, memory(), generation, key, details.clone());
    Some(details)
}

/// What the program says a market is called and where it is listed.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Listed {
    pub name: Option<String>,
    pub exchange: Option<String>,
    /// The smallest step between two prices.
    pub tick: Option<f64>,
}

impl TwsGateway {
    /// IBKR's number of `ticker` on this connection. Blocks on a cache miss.
    pub(crate) fn conid(&self, ticker: &str) -> Option<i32> {
        let details = details(self, ticker, &super::bars::contract(ticker))?;
        (details.con_id > 0).then_some(details.con_id)
    }

    /// Resolves the listing on this connection. Blocks on a cache miss.
    pub(crate) fn listed(&self, ticker: &str) -> Option<Listed> {
        let details = details(self, ticker, &super::bars::contract(ticker))?;
        let said = |text: String| (!text.trim().is_empty()).then_some(text);
        Some(Listed {
            name: said(details.name),
            exchange: said(details.exchange),
            tick: details.tick,
        })
    }

    /// Dated futures contracts (active and expired) for `family`, cached per trading day
    /// apart from active-only picker searches. Used to build back-adjusted continuous series.
    pub(super) fn dated_futures_with_expired(
        &self,
        family: &Family,
    ) -> Result<Vec<Share>, Error> {
        let mut search = lock(&self.symbol_search);
        let generation = self.generation();
        if search.generation != generation {
            search.generation = generation;
            search.futures = Cache::default();
        }
        search.futures.dated_with_expired(self, family)
    }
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
    sides_at_ms: Option<i64>,
    priced_at: Option<Instant>,
    done: bool,
    /// The account had no line for it. One refused for itself (no subscription, not listed) is
    /// not waiting for a line.
    starved: bool,
}

impl QuoteStream<'_> {
    fn current(&self) -> Option<(PriceBasis, f64)> {
        if self.midpoint {
            let (bid, ask) = (self.bid?, self.ask?);
            (bid <= ask).then(|| (PriceBasis::Midpoint, bid.midpoint(ask)))
        } else {
            Some((PriceBasis::Trade, self.last?))
        }
    }

    fn is_ready(&self) -> bool {
        let timed = if self.midpoint {
            self.reported_kind.is_some()
        } else {
            self.trade_at_ms.is_some()
        };
        self.current().is_some()
            && self.close.is_some()
            && (timed
                || self
                    .priced_at
                    .is_some_and(|at| at.elapsed() >= TIMESTAMP_GRACE))
    }

    fn cancel(&mut self) {
        self.subscription.take();
        self.request.take();
        self.done = true;
    }

    fn apply_price(&mut self, kind: TickType, price: f64, now_ms: i64) {
        self.saw_delayed |= is_delayed_tick(kind);
        apply_quote_tick(
            &mut self.last,
            &mut self.bid,
            &mut self.ask,
            &mut self.close,
            kind,
            price,
        );
        if self.midpoint
            && matches!(
                kind,
                TickType::Bid | TickType::Ask | TickType::DelayedBid | TickType::DelayedAsk
            )
        {
            // Other streams in this batch might still take seconds to finish.
            self.sides_at_ms = Some(now_ms);
        }
        if self.current().is_some() && self.close.is_some() {
            self.priced_at.get_or_insert_with(Instant::now);
        } else {
            self.priced_at = None;
        }
    }

    fn apply_tick(&mut self, tick: TickTypes, now_ms: i64) {
        match tick {
            TickTypes::MarketDataType(kind) => {
                let mapped = map_market_data_type(kind);
                if mapped.is_delayed() {
                    self.saw_delayed = true;
                }
                if self
                    .reported_kind
                    .is_some_and(|previous| previous != mapped)
                {
                    // New feed mode, new price. Never reuse frozen sides as live ones.
                    self.bid = None;
                    self.ask = None;
                    self.last = None;
                    self.trade_at_ms = None;
                    self.sides_at_ms = None;
                    self.priced_at = None;
                }
                self.reported_kind = Some(mapped);
            }
            // The program sends a last price with the size of the trade, which the
            // client hands over as one item; the close comes alone.
            TickTypes::Price(tick) => {
                self.apply_price(tick.tick_type, tick.price, now_ms);
            }
            TickTypes::PriceSize(tick) => {
                self.saw_delayed |= is_delayed_tick(tick.size_tick_type);
                self.apply_price(tick.price_tick_type, tick.price, now_ms);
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
        let (basis, price) = match self.current() {
            Some(current) => current,
            None => (PriceBasis::PreviousClose, self.close?),
        };
        let received_at_ms = if basis == PriceBasis::Midpoint {
            self.sides_at_ms?
        } else {
            now_ms
        };
        Some(Price {
            ticker: self.ticker.to_owned(),
            last: price,
            bid: self.bid,
            ask: self.ask,
            previous_close: self.close.filter(|_| basis != PriceBasis::PreviousClose),
            trade_at_ms: self.trade_at_ms.filter(|_| basis == PriceBasis::Trade),
            received_at_ms,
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
///
/// Where the account's lines run out the round ends, and the markets it did not finish are said to
/// be waiting.
pub(super) fn priced(gateway: &TwsGateway, tickers: &[&str]) -> Result<Priced, Error> {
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
        return Ok(Priced::default());
    }
    let _slot = lock(&gateway.stock_quote);
    let mut answer = Priced {
        prices: Vec::with_capacity(unique.len()),
        waiting: Vec::new(),
    };
    let batch_size = quote_batch_limit(super::config::current().reserved_lines());
    let mut rest = unique.as_slice();
    while !rest.is_empty() {
        let (batch, later) = rest.split_at(batch_size.min(rest.len()));
        rest = later;
        let Some(error) = read_price_batch(gateway, batch, &mut answer)? else {
            continue;
        };
        if is_out_of_lines(&error) {
            answer
                .waiting
                .extend(rest.iter().map(|ticker| (*ticker).to_owned()));
        }
        // Nothing was priced or refused by name: the round as a whole failed, and backs off.
        if answer.prices.is_empty()
            && (answer.waiting.is_empty() || answer.waiting.len() == unique.len())
        {
            return Err(error);
        }
        break;
    }
    Ok(answer)
}

/// The account has no message or market data line to spare now.
fn is_out_of_lines(error: &Error) -> bool {
    matches!(
        error,
        Error::Refused {
            code: 100 | 101,
            ..
        }
    )
}

/// Reads one bounded batch of concurrent quote streams into `answer`. Returns what stopped it, if
/// something did, after the prices that had come by then.
fn read_price_batch(
    gateway: &TwsGateway,
    batch: &[&str],
    answer: &mut Priced,
) -> Result<Option<Error>, Error> {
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
                sides_at_ms: None,
                priced_at: None,
                done: false,
                starved: false,
            }),
            Err(error) => {
                if streams.is_empty() && answer.prices.is_empty() && !is_out_of_lines(&error) {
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
                    Ok(SubscriptionItem::Data(tick)) => {
                        stream.apply_tick(tick, (gateway.patience.now_ms)())
                    }
                    Ok(SubscriptionItem::Notice(notice)) if notice.code == DELAYED_DATA_NOTICE => {
                        stream.saw_delayed = true;
                    }
                    Ok(SubscriptionItem::Notice(notice)) if notice.is_error() => {
                        let error = gateway.meter.refused(notice.code, notice.message);
                        if is_out_of_lines(&error) {
                            stream.starved = true;
                            refused.get_or_insert(error);
                        }
                        cancelled = true;
                        break;
                    }
                    Ok(_) => {}
                    Err(e) => {
                        let error = gateway.meter.record(wire_error(e, || gateway.address()));
                        if is_out_of_lines(&error) {
                            stream.starved = true;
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
        // The markets that did get a line are read to the end when another gets none.
        if open_indices.is_empty() {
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
                Some(Ok(SubscriptionItem::Data(tick))) => {
                    stream.apply_tick(tick, (gateway.patience.now_ms)())
                }
                Some(Ok(SubscriptionItem::Notice(notice)))
                    if notice.code == DELAYED_DATA_NOTICE =>
                {
                    stream.saw_delayed = true;
                }
                Some(Ok(SubscriptionItem::Notice(notice))) if notice.is_error() => {
                    let error = gateway.meter.refused(notice.code, notice.message);
                    if is_out_of_lines(&error) {
                        stream.starved = true;
                        refused.get_or_insert(error);
                    }
                    cancelled = true;
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => {
                    let error = gateway.meter.record(wire_error(e, || gateway.address()));
                    if is_out_of_lines(&error) {
                        stream.starved = true;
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
    if refused.as_ref().is_some_and(is_out_of_lines) {
        let starved = streams.iter().filter(|stream| stream.starved);
        answer.waiting.extend(
            starved
                .map(|stream| stream.ticker)
                .chain(batch[streams.len()..].iter().copied())
                .map(str::to_owned),
        );
    }
    for mut stream in streams {
        stream.cancel();
        answer.prices.extend(stream.into_price(now_ms));
    }
    Ok(refused)
}

pub(super) fn map_market_data_type(kind: MarketDataType) -> MarketDataKind {
    match kind {
        MarketDataType::Realtime => MarketDataKind::Realtime,
        MarketDataType::Frozen => MarketDataKind::Frozen,
        MarketDataType::Delayed => MarketDataKind::Delayed,
        MarketDataType::DelayedFrozen => MarketDataKind::DelayedFrozen,
        MarketDataType::Unknown(_) => MarketDataKind::Unknown,
    }
}

pub(super) fn is_delayed_tick(kind: TickType) -> bool {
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

    // 2026-12-16, Wednesday during the New York session.
    const OPEN: i64 = 1_797_435_090_000;

    fn sides(ticker: &str, bid: f64, ask: f64) -> QuoteStream<'_> {
        use ibapi::market_data::realtime::{TickPrice, TickPriceSize};
        let mut stream = QuoteStream {
            ticker,
            starved: false,
            subscription: None,
            request: None,
            reported_kind: Some(MarketDataKind::Realtime),
            saw_delayed: false,
            midpoint: ibkr_listing::parse(ticker).unwrap().uses_midpoint(),
            last: None,
            bid: None,
            ask: None,
            close: Some(99.),
            trade_at_ms: None,
            sides_at_ms: None,
            priced_at: None,
            done: false,
        };
        stream.apply_tick(
            TickTypes::Price(TickPrice {
                tick_type: TickType::Bid,
                price: bid,
                ..Default::default()
            }),
            OPEN - 5,
        );
        stream.apply_tick(
            TickTypes::PriceSize(TickPriceSize {
                price_tick_type: TickType::Ask,
                price: ask,
                size_tick_type: TickType::AskSize,
                size: 1.,
                ..Default::default()
            }),
            OPEN,
        );
        stream
    }

    #[test]
    fn midpoint_prices_need_a_verified_live_delivery_but_no_trade_timestamp() {
        use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
        use local_charts_market::ports::fakes::Rig;
        use local_charts_market::venue::quotes::{QuoteRequest, QuoteSource};
        use local_charts_market::venues::Venues;
        use local_charts_market_core::{DataSource, exchange::Market};
        let rig = Rig::new();
        let venues = Venues::new(&rig.context());
        let source = DataSource::Ibkr;
        for ticker in [
            "EUR.USD@IDEALPRO.USD.CASH.1",
            "XAUUSD@SMART.USD.CMDTY.2",
            "IBUS500@SMART.USD.CFD.3",
            "BOND@SMART.USD.BOND.4",
        ] {
            for (kind, expected) in [
                (MarketDataKind::Realtime, Freshness::Live),
                (MarketDataKind::Unknown, Freshness::Unverified),
                (MarketDataKind::Frozen, Freshness::Frozen),
                (MarketDataKind::Delayed, Freshness::Delayed),
                (MarketDataKind::DelayedFrozen, Freshness::Frozen),
            ] {
                let mut stream = sides(ticker, 101., 103.);
                stream.reported_kind = Some(kind);
                let price = stream.into_price(OPEN).unwrap();
                assert_eq!(
                    (price.last, price.previous_close, price.trade_at_ms),
                    (102., Some(99.), None)
                );
                rig.gateway.answer_prices(vec![price]);
                let request = [QuoteRequest::plain(source, ticker)];
                let fetched = venues.ibkr.fetch_quotes(Market::Spot, &request).unwrap();
                let quote = &fetched.outcome.quotes[ticker];
                let row = WatchlistQuote::from_source((ticker, source), quote, OPEN + 100);
                assert_eq!(row.freshness, expected, "{ticker} {kind:?}");
                assert_eq!(
                    row.verified_live(source, OPEN + 100),
                    expected == Freshness::Live
                );
                assert!(!row.verified_live(source, OPEN + 3_600_000));
                assert_eq!(
                    row.timestamp_ms,
                    (kind == MarketDataKind::Realtime).then_some(OPEN)
                );
                assert!(quote.extended.is_none());
            }
        }
    }

    #[test]
    fn midpoint_requires_two_valid_uncrossed_sides_and_cannot_inherit_a_trade_time() {
        let pair = "EUR.USD@IDEALPRO.USD.CASH.1";
        for (bid, ask) in [(103., 101.), (0., 101.), (101., -1.), (f64::NAN, 101.)] {
            let stream = sides(pair, bid, ask);
            assert!(!stream.is_ready());
            let price = stream.into_price(OPEN).unwrap();
            assert_eq!((price.basis, price.last), (PriceBasis::PreviousClose, 99.));
            let mut stream = sides(pair, bid, ask);
            stream.close = None;
            assert!(stream.into_price(OPEN).is_none());
        }
        let mut stream = sides(pair, f64::MAX, f64::MAX);
        stream.trade_at_ms = Some(OPEN - 1_000);
        let price = stream.into_price(OPEN).unwrap();
        assert_eq!((price.last, price.trade_at_ms), (f64::MAX, None));
        let mut stream = sides(pair, 101., 103.);
        stream.reported_kind = None;
        assert!(!stream.is_ready(), "allow time for the feed mode to arrive");
    }

    #[test]
    fn midpoint_uses_the_time_of_its_sides_not_a_slow_batch_or_a_stray_last() {
        let pair = "EUR.USD@IDEALPRO.USD.CASH.1";
        let mut stream = sides(pair, 101., 103.);
        stream.last = Some(95.);
        stream.trade_at_ms = Some(OPEN - 3_600_000);
        let price = stream.into_price(OPEN + 5_000).unwrap();
        assert_eq!(
            (price.last, price.trade_at_ms, price.received_at_ms),
            (102., None, OPEN)
        );
        let mut stream = sides(pair, 101., 103.);
        stream.apply_tick(TickTypes::MarketDataType(MarketDataType::Frozen), OPEN);
        stream.apply_tick(TickTypes::MarketDataType(MarketDataType::Realtime), OPEN);
        let price = stream.into_price(OPEN).unwrap();
        assert_eq!(price.basis, PriceBasis::PreviousClose);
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
            starved: false,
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
            sides_at_ms: None,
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
        let pool = Budget::new(1024 * 1024);
        for index in 0..(MAX_DETAILS + 10) {
            cache_details(
                &mut cache,
                &pool,
                5,
                format!("T{index}:NASDAQ:USD:{index}"),
                Definition {
                    name: format!("Company {index}"),
                    fund: false,
                    exchange: String::new(),
                    tick: None,
                    con_id: 0,
                    resolved: None,
                },
            );
        }
        assert_eq!(cache.len(), MAX_DETAILS);
        let detail = cache.values().next().unwrap();
        assert!(detail.get(6).is_none());
        let held = detail.get(5).unwrap();
        let press = || pool.keep(Class::Parsed, 1024 * 1024, Arc::new("pressure"));
        let _pressure = press();
        assert!(Arc::ptr_eq(&held, &detail.get(5).unwrap()));
        drop(held);
        let _more = press();
        assert!(detail.get(5).is_none());
    }

    #[test]
    fn search_pressure_respects_visible_rows_session_prefix_and_pacing() {
        let pool = Budget::new(16384);
        let mut directory = Directory {
            pool: pool.clone(),
            ..Default::default()
        };
        let now = Instant::now();
        directory.last_sent = Some(now);
        let share = Share {
            con_id: 13,
            kind: AssetKind::Stock,
            ticker: "ABC".into(),
            name: "X".repeat(8192),
            exchange: "NYSE".into(),
            currency: "USD".into(),
            fund: false,
            future: None,
        };
        directory.remember(4, "ABC", std::slice::from_ref(&share), now);
        assert!(pool.bytes() > 8192);
        assert!(directory.lookup(5, "AB", now).is_none());
        assert!(
            directory
                .lookup(4, "ABC", now + Directory::LIFETIME)
                .is_none()
        );
        let mut window = display::Window::default();
        let (wake, _) = crate::service::notify::counting::counter();
        window.begin(wake.clone());
        assert_eq!(
            directory.lookup(4, "ab", now),
            Some((vec![share.clone()], false))
        );
        window.end();
        let press = || pool.keep(Class::Parsed, 16384, Arc::new("pressure"));
        let _pressure = press();
        window.begin(wake.clone());
        assert_eq!(
            directory.lookup(4, "abc", now),
            Some((vec![share.clone()], true))
        );
        window.end();
        pool.trim();
        assert_eq!(directory.exact(4, "ABC", now), Some(vec![share]));
        window.begin(wake);
        window.end();
        let _more = press();
        assert!(directory.lookup(4, "ABC", now).is_none());
        assert_eq!(directory.last_sent, Some(now));
    }
}
