//! Non-blocking host for the institutional Option Chain panel.
//!
//! Fetches option chains asynchronously over [`crate::service::work_queue`] across Yahoo
//! (keyless default), Alpaca, and IBKR, deduplicates in-flight loads, cancels stale responses on
//! symbol/expiry switch, caches up to 12 expiries per underlying (enabling instant switching and
//! calendar spreads), and guarantees zero requests/lines while paused or hidden.

pub mod adapter;
#[cfg(test)]
mod tests;

use crate::i18n::tr;
use crate::model::panel::options::{
    Expiry, Feed, Figure, Lines, Listing, PanelMode, Series, Snapshot, State,
};
use crate::service::provider_message;
use crate::service::watchlist_quotes::WatchlistQuoteBook;
use crate::service::work_queue::{self, Pending};
use adapter::{
    BuiltExpiry, DEFAULT_SOURCE, TargetResolution, build_expiry, build_series,
    is_plain_equity_ticker, resolve_option_target, supports_option_chains,
};
use eframe::egui;
use local_charts_market::error::ProviderError;
use local_charts_market::venue::options::OptionChain as VenueChain;
use local_charts_market_core::market::{option, session};
use local_charts_market_core::{DataSource, InstrumentId};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// Default liquid ticker shown when opening Option Chain standalone without a linked market.
pub const DEFAULT_UNDERLYING: &str = "SPY";
const MAX_CACHED_EXPIRIES: usize = 12;
/// How many adjacent future expiries to politely prefetch in the background once the active
/// expiry has loaded, so clicking the next weekly/monthly tab renders in <1 ms with 0 network wait.
const PREFETCH_ADJACENT: usize = 2;

pub type Fetch = fn(DataSource, &str, Option<i64>) -> Result<VenueChain, ProviderError>;

#[derive(Clone, Debug, PartialEq, Eq)]
struct FetchKey {
    source: DataSource,
    underlying: String,
    expiry: Option<i64>,
}

struct FetchOutcome {
    token: u64,
    key: FetchKey,
    prefetch: bool,
    result: Result<VenueChain, ProviderError>,
}

pub struct OptionChainHost {
    fetch: Fetch,
    source: DataSource,
    underlying: String,
    series: Arc<Series>,
    preferred_source: Option<DataSource>,
    /// User explicitly typed an underlying in the panel header; cleared when linked market changes
    /// or when user clicks "Follow linked".
    manual_override: bool,
    last_linked: Option<InstrumentId>,
    requested_expiry: Option<i64>,
    paused: bool,
    hidden: bool,
    prefetch_enabled: bool,
    generation: u64,
    revision: u64,
    request_token: u64,
    in_flight: Option<(u64, FetchKey, bool)>,
    pending: Option<Pending<FetchOutcome>>,
    expiries: Vec<i64>,
    cached_chains: HashMap<i64, BuiltExpiry>,
    cache_order: VecDeque<i64>,
    /// Expiries whose background prefetch failed during this target generation (don't retry in a loop).
    prefetch_failed: Vec<i64>,
    last_error: Option<String>,
    unsupported_reason: Option<String>,
    spot_override: Option<f64>,
    change_pct_override: Option<f64>,
    snapshot: Snapshot,
    meta_dirty: bool,
    full_dirty: bool,
}

impl Default for OptionChainHost {
    fn default() -> Self {
        Self::new()
    }
}

impl OptionChainHost {
    pub fn new() -> Self {
        Self::with_fetch(crate::service::option_chain)
    }

    pub fn with_fetch(fetch: Fetch) -> Self {
        let now = crate::clock::now_ms();
        let today = session::local_day(now);
        let (underlying_arc, series) = build_series(DEFAULT_SOURCE, DEFAULT_UNDERLYING);
        let mut host = Self {
            fetch,
            source: DEFAULT_SOURCE,
            underlying: DEFAULT_UNDERLYING.to_owned(),
            series,
            preferred_source: None,
            manual_override: false,
            last_linked: None,
            requested_expiry: None,
            paused: false,
            hidden: false,
            prefetch_enabled: !cfg!(test),
            generation: 1,
            revision: 1,
            request_token: 0,
            in_flight: None,
            pending: None,
            expiries: Vec::new(),
            cached_chains: HashMap::new(),
            cache_order: VecDeque::new(),
            prefetch_failed: Vec::new(),
            last_error: None,
            unsupported_reason: None,
            spot_override: None,
            change_pct_override: None,
            snapshot: Snapshot::loading(underlying_arc, today, now, 1),
            meta_dirty: false,
            full_dirty: true,
        };
        host.rebuild_snapshot_full(now);
        host
    }

    #[cfg(test)]
    pub fn set_prefetch_enabled(&mut self, enabled: bool) {
        self.prefetch_enabled = enabled;
    }

    pub fn source(&self) -> DataSource {
        self.source
    }

    pub fn underlying(&self) -> &str {
        &self.underlying
    }

    pub fn is_manual_override(&self) -> bool {
        self.manual_override
    }

    #[cfg(test)]
    pub fn is_in_flight(&self) -> bool {
        self.in_flight.is_some()
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// Follows the linked chart's market whenever linked and the linked instrument changes.
    pub fn sync_linked(&mut self, market: Option<&InstrumentId>) {
        if self.last_linked.as_ref() == market {
            return;
        }
        self.last_linked = market.cloned();
        self.manual_override = false;
        let Some(instrument) = market else {
            return;
        };
        self.apply_instrument(instrument);
    }

    /// Re-syncs to the currently linked market after a manual ticker override.
    pub fn follow_linked(&mut self, market: Option<&InstrumentId>) {
        self.manual_override = false;
        self.last_linked = market.cloned();
        if let Some(instrument) = market {
            self.apply_instrument(instrument);
        }
    }

    fn apply_instrument(&mut self, instrument: &InstrumentId) {
        match resolve_option_target(instrument, self.preferred_source) {
            TargetResolution::Optionable {
                source,
                underlying,
                preferred_expiry,
            } => {
                self.switch_target(source, underlying, preferred_expiry);
            }
            TargetResolution::Unsupported { symbol, source } => {
                self.cancel_in_flight();
                self.underlying = symbol.clone();
                self.source = source;
                let (_, series) = build_series(source, &symbol);
                self.series = series;
                self.expiries.clear();
                self.cached_chains.clear();
                self.cache_order.clear();
                self.prefetch_failed.clear();
                self.requested_expiry = None;
                self.last_error = None;
                self.spot_override = None;
                self.change_pct_override = None;
                self.unsupported_reason = Some(tr!(
                    "Options are not listed for {symbol}. Enter a US stock or ETF such as AAPL, NVDA, or SPY.",
                    symbol = symbol
                ));
                self.generation += 1;
                self.revision += 1;
                self.full_dirty = true;
            }
        }
    }

    /// Switches to a user-entered ticker or OCC option symbol (e.g. `NVDA` or `NVDA260116C00135000`).
    /// Returns the parsed OCC contract if one was entered so the UI can jump to that strike/right.
    pub fn set_underlying_input(&mut self, raw: &str) -> Option<option::OptionContract> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let target_source = self
            .preferred_source
            .filter(|s| supports_option_chains(*s))
            .unwrap_or_else(|| {
                if supports_option_chains(self.source) {
                    self.source
                } else {
                    DEFAULT_SOURCE
                }
            });
        if let Some(occ) = option::parse(trimmed) {
            self.manual_override = true;
            self.switch_target(target_source, occ.root.clone(), Some(occ.expiry_day));
            return Some(occ);
        }
        let upper = trimmed.to_ascii_uppercase();
        if is_plain_equity_ticker(&upper) {
            self.manual_override = true;
            self.switch_target(target_source, upper, None);
        }
        None
    }

    /// Switches the option data provider (`Yahoo`, `Alpaca`, `IBKR`).
    pub fn set_source(&mut self, source: DataSource) {
        if !supports_option_chains(source) {
            return;
        }
        self.preferred_source = Some(source);
        if self.unsupported_reason.is_some() {
            // Keep the current ticker if it is a plain US equity ticker, else default to SPY.
            let ticker = if is_plain_equity_ticker(&self.underlying) {
                self.underlying.clone()
            } else {
                DEFAULT_UNDERLYING.to_owned()
            };
            self.switch_target(source, ticker, None);
            return;
        }
        if self.source != source {
            let symbol = self.underlying.clone();
            let expiry = self.requested_expiry;
            self.switch_target(source, symbol, expiry);
        }
    }

    /// Requests a specific expiration date (e.g., when clicking an expiry pill or building a Calendar).
    pub fn request_expiry(&mut self, expiry_day: i64) {
        if self.unsupported_reason.is_some() {
            return;
        }
        self.requested_expiry = Some(expiry_day);
        if self.cached_chains.contains_key(&expiry_day) {
            // Touch LRU order so background prefetch never evicts the active expiry.
            self.cache_order.retain(|d| *d != expiry_day);
            self.cache_order.push_back(expiry_day);
            return;
        }
        // If a background prefetch is already fetching this exact expiry, promote it to foreground;
        // if it is prefetching some other expiry, cancel it immediately so this click starts now.
        if let Some((_, ref key, ref mut is_prefetch)) = self.in_flight
            && *is_prefetch
        {
            if key.expiry == Some(expiry_day) {
                *is_prefetch = false;
            } else {
                self.cancel_in_flight();
            }
        }
        self.prefetch_failed.retain(|&d| d != expiry_day);
        self.last_error = None;
        self.revision += 1;
        self.meta_dirty = true;
    }

    /// Forces a refresh of the active expiration (e.g., clicking Reconnect).
    pub fn refresh(&mut self) {
        if self.unsupported_reason.is_some() || self.paused {
            return;
        }
        self.cancel_in_flight();
        if let Some(day) = self.requested_expiry {
            self.remove_cached_expiry(day);
            self.prefetch_failed.retain(|&d| d != day);
        } else {
            self.cached_chains.clear();
            self.cache_order.clear();
            self.prefetch_failed.clear();
            self.full_dirty = true;
        }
        self.last_error = None;
        self.revision += 1;
        self.meta_dirty = true;
    }

    /// Halts all fetches and releases demand immediately when `paused` is true.
    pub fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        if paused {
            self.cancel_in_flight();
        }
        self.revision += 1;
        // Update active flags and line budget in place without rebuilding any contracts.
        for q in self.snapshot.quotes.values_mut() {
            q.active = !paused;
        }
        self.update_snapshot_meta(crate::clock::now_ms());
    }

    /// Marks the panel hidden (e.g. background stacked tab or sleeping slot): cancels any in-flight
    /// fetch so hidden tabs incur zero network requests or IBKR data lines.
    pub fn sleep(&mut self) {
        self.hidden = true;
        self.cancel_in_flight();
    }

    pub fn wake(&mut self) {
        if self.hidden {
            self.hidden = false;
            self.meta_dirty = true;
        }
    }

    fn switch_target(
        &mut self,
        source: DataSource,
        underlying: String,
        preferred_expiry: Option<i64>,
    ) {
        if self.source == source
            && self.underlying == underlying
            && self.unsupported_reason.is_none()
        {
            if let Some(day) = preferred_expiry {
                self.request_expiry(day);
            }
            return;
        }
        self.cancel_in_flight();
        self.source = source;
        self.underlying = underlying;
        let (_, series) = build_series(source, &self.underlying);
        self.series = series;
        self.requested_expiry = preferred_expiry;
        self.expiries.clear();
        self.cached_chains.clear();
        self.cache_order.clear();
        self.prefetch_failed.clear();
        self.last_error = None;
        self.unsupported_reason = None;
        self.spot_override = None;
        self.change_pct_override = None;
        self.generation += 1;
        self.revision += 1;
        self.full_dirty = true;
        self.rebuild_snapshot_full(crate::clock::now_ms());
    }

    fn cancel_in_flight(&mut self) {
        self.request_token = self.request_token.wrapping_add(1);
        self.in_flight = None;
        self.pending = None;
    }

    /// Polls any in-flight background fetch, starts a fetch (or polite adjacent-expiry prefetch)
    /// if awake & unpaused & needed, enriches spot/change from `quotes`, and updates [`Snapshot`]
    /// incrementally without rebuilding cached chains.
    pub fn poll(
        &mut self,
        ctx: &egui::Context,
        quotes: Option<&WatchlistQuoteBook>,
        calendar_expiry: Option<i64>,
        now_ms: i64,
    ) {
        // Enrich underlying spot & daily change from live quote book when available.
        if self.unsupported_reason.is_none()
            && let Some(book) = quotes
        {
            let instrument = InstrumentId::new(self.source, &self.underlying);
            let live = book
                .get(&instrument)
                .or_else(|| book.get(&InstrumentId::new(DataSource::Yahoo, &self.underlying)));
            if let Some(q) = live {
                let price = q.last.filter(|p| p.is_finite() && *p > 0.0);
                let pct = q.change_percent.filter(|v| v.is_finite());
                if price != self.spot_override || pct != self.change_pct_override {
                    self.spot_override = price;
                    self.change_pct_override = pct;
                    self.revision += 1;
                    self.meta_dirty = true;
                }
            }
        }

        // Poll completion without blocking.
        let outcome = self.pending.as_mut().and_then(Pending::poll);
        if let Some(outcome) = outcome {
            self.pending = None;
            let was_prefetch = self
                .in_flight
                .as_ref()
                .filter(|(tok, ..)| *tok == outcome.token)
                .map_or(outcome.prefetch, |(_, _, p)| *p);
            if self
                .in_flight
                .as_ref()
                .is_some_and(|(tok, ..)| *tok == outcome.token)
            {
                self.in_flight = None;
            }
            // Ignore stale results from a superseded symbol/expiry/pause.
            if outcome.token == self.request_token && !self.paused && !self.hidden {
                match outcome.result {
                    Ok(chain) => {
                        if !was_prefetch {
                            self.last_error = None;
                        }
                        if !chain.expiries.is_empty() && self.expiries != chain.expiries {
                            self.expiries = chain.expiries.clone();
                            let expiries: Vec<Expiry> = self
                                .expiries
                                .iter()
                                .copied()
                                .map(|day| Expiry {
                                    series: self.series.clone(),
                                    day,
                                })
                                .collect();
                            self.snapshot.expiries = expiries.into();
                        }
                        if let Some(day) = chain.expiry {
                            if self.requested_expiry.is_none() {
                                self.requested_expiry = Some(day);
                            }
                            self.insert_cache_incremental(day, now_ms, &chain);
                        } else if let Some(day) = outcome.key.expiry {
                            self.insert_cache_incremental(day, now_ms, &chain);
                        }
                        self.revision += 1;
                        self.meta_dirty = true;
                    }
                    Err(err) => {
                        if was_prefetch {
                            if let Some(day) = outcome.key.expiry
                                && !self.prefetch_failed.contains(&day)
                            {
                                self.prefetch_failed.push(day);
                            }
                        } else {
                            self.last_error = Some(provider_message::message(&err));
                            self.revision += 1;
                            self.meta_dirty = true;
                        }
                    }
                }
            }
        }

        // Start a background fetch only when awake, unpaused, optionable, and data is missing.
        if !self.paused
            && !self.hidden
            && self.unsupported_reason.is_none()
            && self.in_flight.is_none()
            && self.last_error.is_none()
        {
            let needed: Option<(Option<i64>, bool)> = if let Some(day) = self.requested_expiry
                && !self.cached_chains.contains_key(&day)
            {
                Some((Some(day), false))
            } else if self.requested_expiry.is_none() && self.cached_chains.is_empty() {
                Some((None, false))
            } else if let Some(cal) = calendar_expiry
                && !self.cached_chains.contains_key(&cal)
            {
                Some((Some(cal), false))
            } else if self.prefetch_enabled {
                self.next_prefetch_expiry(session::local_day(now_ms))
                    .map(|day| (Some(day), true))
            } else {
                None
            };
            if let Some((expiry, prefetch)) = needed {
                self.start_fetch(ctx, expiry, prefetch);
            }
        }

        if self.full_dirty {
            self.rebuild_snapshot_full(now_ms);
        } else if self.meta_dirty {
            self.update_snapshot_meta(now_ms);
        }
    }

    /// Picks the next uncached adjacent expiry within `PREFETCH_ADJACENT` neighbors of the active
    /// expiry (preferring forward neighbors `[pos+1, pos+2]`, and falling back to `[pos-1]` when
    /// near the tail of the expiry list) so clicking adjacent expiry tabs hits the cache in < 1 ms.
    fn next_prefetch_expiry(&self, today: i64) -> Option<i64> {
        let active = self.requested_expiry?;
        let pos = self.expiries.iter().position(|&d| d == active)?;
        let mut candidates = [0i64; PREFETCH_ADJACENT];
        let mut count = 0usize;
        for &d in self.expiries[pos + 1..].iter().filter(|&&d| d >= today) {
            if count < PREFETCH_ADJACENT {
                candidates[count] = d;
                count += 1;
            } else {
                break;
            }
        }
        if count < PREFETCH_ADJACENT {
            for &d in self.expiries[..pos].iter().rev().filter(|&&d| d >= today) {
                if count < PREFETCH_ADJACENT {
                    candidates[count] = d;
                    count += 1;
                } else {
                    break;
                }
            }
        }
        candidates[..count].iter().copied().find(|day| {
            !self.cached_chains.contains_key(day) && !self.prefetch_failed.contains(day)
        })
    }

    fn feed(&self) -> Feed {
        match self.source {
            DataSource::Ibkr => Feed::Live,
            _ => Feed::Delayed,
        }
    }

    fn insert_cache_incremental(&mut self, day: i64, now_ms: i64, vc: &VenueChain) {
        let built = build_expiry(
            &self.underlying,
            &self.series,
            day,
            now_ms,
            vc,
            self.generation,
            self.feed(),
            !self.paused,
        );
        // Remove any prior quotes for this day if refreshing.
        if let Some(old) = self.cached_chains.remove(&day) {
            for (id, _) in &old.quotes {
                self.snapshot.quotes.remove(id);
                self.snapshot.permission.remove(id);
            }
            self.snapshot.chains.retain(|c| c.expiry.day != day);
        }
        // Insert new chain in sorted expiry order and add its quotes directly to snapshot.
        let pos = self
            .snapshot
            .chains
            .partition_point(|c| c.expiry.day < day);
        self.snapshot.chains.insert(pos, built.chain.clone());
        self.snapshot.quotes.reserve(built.quotes.len());
        self.snapshot.permission.reserve(built.quotes.len());
        for (id, q) in &built.quotes {
            self.snapshot.quotes.insert(*id, q.clone());
            self.snapshot.permission.insert(*id, Listing::Cleared);
        }
        self.cached_chains.insert(day, built);
        self.cache_order.retain(|d| *d != day);
        self.cache_order.push_back(day);
        while self.cache_order.len() > MAX_CACHED_EXPIRIES {
            let victim_pos = self
                .cache_order
                .iter()
                .position(|&d| Some(d) != self.requested_expiry)
                .unwrap_or(0);
            if let Some(evicted) = self.cache_order.remove(victim_pos) {
                self.remove_cached_expiry(evicted);
            }
        }
    }

    fn remove_cached_expiry(&mut self, day: i64) {
        self.cache_order.retain(|d| *d != day);
        if let Some(old) = self.cached_chains.remove(&day) {
            for (id, _) in &old.quotes {
                self.snapshot.quotes.remove(id);
                self.snapshot.permission.remove(id);
            }
            self.snapshot.chains.retain(|c| c.expiry.day != day);
        }
    }

    fn start_fetch(&mut self, ctx: &egui::Context, expiry: Option<i64>, prefetch: bool) {
        self.request_token = self.request_token.wrapping_add(1);
        let token = self.request_token;
        let key = FetchKey {
            source: self.source,
            underlying: self.underlying.clone(),
            expiry,
        };
        let fetch = self.fetch;
        let source = key.source;
        let underlying = key.underlying.clone();
        let req_key = key.clone();
        self.in_flight = Some((token, key, prefetch));
        self.pending = Some(work_queue::start_for(
            source,
            Some(ctx.into()),
            move || FetchOutcome {
                token,
                key: req_key,
                prefetch,
                result: fetch(source, &underlying, expiry),
            },
        ));
        if !prefetch {
            self.meta_dirty = true;
        }
    }

    /// Fast O(1) metadata refresh for spot/change ticks, pause toggles, and loading/error state
    /// without re-hashing or rebuilding any cached contracts or quotes.
    fn update_snapshot_meta(&mut self, now_ms: i64) {
        let today = session::local_day(now_ms);
        self.snapshot.today = today;
        self.snapshot.now_ms = now_ms;
        self.snapshot.revision = self.revision;
        self.snapshot.generation = self.generation;
        self.snapshot.mode = PanelMode::Analysis;
        self.snapshot.source = Some(self.source);
        self.snapshot.unsupported_reason = self.unsupported_reason.as_deref().map(Arc::from);

        if self.unsupported_reason.is_some() {
            self.snapshot.state = State::Ready;
            self.meta_dirty = false;
            return;
        }

        let feed = self.feed();
        let mut spot = self.spot_override.filter(|v| v.is_finite() && *v > 0.0);
        let mut latest_at_ms: Option<i64> = None;
        let mut quoted = 0usize;
        for built in self.cached_chains.values() {
            latest_at_ms = Some(latest_at_ms.map_or(built.at_ms, |prev| prev.max(built.at_ms)));
            if spot.is_none() {
                spot = built.underlying_price;
            }
            quoted += built.quoted_count;
        }

        let stamp = latest_at_ms.unwrap_or(now_ms).max(1);
        self.snapshot.confirmed_ms = latest_at_ms;
        self.snapshot.catalog_ms = (!self.expiries.is_empty()).then_some(stamp);
        self.snapshot.spot = spot.and_then(|p| Figure::price(p, stamp));
        self.snapshot.spot_feed = if self.snapshot.spot.is_some() {
            feed
        } else {
            Feed::Unknown
        };
        self.snapshot.change_pct = self
            .change_pct_override
            .filter(|v| v.is_finite())
            .and_then(|v| Figure::received(v, stamp));

        self.snapshot.lines = if self.paused {
            Lines::default()
        } else if self.source == DataSource::Ibkr {
            Lines {
                open: quoted.min(40),
                granted: 40,
                rotating_since_ms: None,
            }
        } else {
            Lines {
                open: quoted,
                granted: quoted,
                rotating_since_ms: None,
            }
        };

        let foreground_loading = self
            .in_flight
            .as_ref()
            .is_some_and(|(_, _, prefetch)| !prefetch);
        self.snapshot.state = if let Some(err) = self.last_error.as_deref() {
            if self.snapshot.chains.is_empty() {
                State::Lost(Arc::from(err))
            } else {
                State::Ready
            }
        } else if foreground_loading && self.snapshot.chains.is_empty() {
            State::Loading
        } else {
            State::Ready
        };
        self.meta_dirty = false;
    }

    fn rebuild_snapshot_full(&mut self, now_ms: i64) {
        let today = session::local_day(now_ms);
        self.snapshot = Snapshot::loading(
            self.series.underlying.clone(),
            today,
            now_ms,
            self.generation,
        );
        let expiries: Vec<Expiry> = self
            .expiries
            .iter()
            .copied()
            .map(|day| Expiry {
                series: self.series.clone(),
                day,
            })
            .collect();
        self.snapshot.expiries = expiries.into();
        let mut sorted_days: Vec<i64> = self.cached_chains.keys().copied().collect();
        sorted_days.sort_unstable();
        for day in sorted_days {
            if let Some(built) = self.cached_chains.get(&day) {
                self.snapshot.chains.push(built.chain.clone());
                for (id, q) in &built.quotes {
                    self.snapshot.quotes.insert(*id, q.clone());
                    self.snapshot.permission.insert(*id, Listing::Cleared);
                }
            }
        }
        self.full_dirty = false;
        self.update_snapshot_meta(now_ms);
    }
}
