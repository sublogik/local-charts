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
use crate::model::panel::options::Snapshot;
use crate::service::provider_message;
use crate::service::watchlist_quotes::WatchlistQuoteBook;
use crate::service::work_queue::{self, Pending};
use adapter::{
    DEFAULT_SOURCE, SnapshotInput, TargetResolution, is_plain_equity_ticker, resolve_option_target,
    supports_option_chains,
};
use eframe::egui;
use local_charts_market::error::ProviderError;
use local_charts_market::venue::options::OptionChain as VenueChain;
use local_charts_market_core::market::{option, session};
use local_charts_market_core::{DataSource, InstrumentId};
use std::collections::{HashMap, VecDeque};

/// Default liquid ticker shown when opening Option Chain standalone without a linked market.
pub const DEFAULT_UNDERLYING: &str = "SPY";
const MAX_CACHED_EXPIRIES: usize = 12;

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
    result: Result<VenueChain, ProviderError>,
}

pub struct OptionChainHost {
    fetch: Fetch,
    source: DataSource,
    underlying: String,
    preferred_source: Option<DataSource>,
    /// User explicitly typed an underlying in the panel header; cleared when linked market changes
    /// or when user clicks "Follow linked".
    manual_override: bool,
    last_linked: Option<InstrumentId>,
    requested_expiry: Option<i64>,
    paused: bool,
    hidden: bool,
    generation: u64,
    revision: u64,
    request_token: u64,
    in_flight: Option<(u64, FetchKey)>,
    pending: Option<Pending<FetchOutcome>>,
    expiries: Vec<i64>,
    cached_chains: HashMap<i64, (i64, VenueChain)>,
    cache_order: VecDeque<i64>,
    last_error: Option<String>,
    unsupported_reason: Option<String>,
    spot_override: Option<f64>,
    change_pct_override: Option<f64>,
    snapshot: Snapshot,
    dirty: bool,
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
        let mut host = Self {
            fetch,
            source: DEFAULT_SOURCE,
            underlying: DEFAULT_UNDERLYING.to_owned(),
            preferred_source: None,
            manual_override: false,
            last_linked: None,
            requested_expiry: None,
            paused: false,
            hidden: false,
            generation: 1,
            revision: 1,
            request_token: 0,
            in_flight: None,
            pending: None,
            expiries: Vec::new(),
            cached_chains: HashMap::new(),
            cache_order: VecDeque::new(),
            last_error: None,
            unsupported_reason: None,
            spot_override: None,
            change_pct_override: None,
            snapshot: Snapshot::loading(
                std::sync::Arc::new(crate::model::panel::options::Underlying {
                    id: 1,
                    symbol: DEFAULT_UNDERLYING.into(),
                    currency: "USD".into(),
                    asset: crate::model::panel::options::Asset::Stock,
                }),
                today,
                now,
                1,
            ),
            dirty: true,
        };
        host.rebuild_snapshot(now);
        host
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
                self.expiries.clear();
                self.cached_chains.clear();
                self.cache_order.clear();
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
                self.dirty = true;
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
            return;
        }
        self.last_error = None;
        self.dirty = true;
    }

    /// Forces a refresh of the active expiration (e.g., clicking Reconnect).
    pub fn refresh(&mut self) {
        if self.unsupported_reason.is_some() || self.paused {
            return;
        }
        self.cancel_in_flight();
        if let Some(day) = self.requested_expiry {
            self.cached_chains.remove(&day);
            self.cache_order.retain(|d| *d != day);
        } else {
            self.cached_chains.clear();
            self.cache_order.clear();
        }
        self.last_error = None;
        self.dirty = true;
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
        self.dirty = true;
    }

    /// Marks the panel hidden (e.g. background stacked tab or sleeping slot): cancels any in-flight
    /// fetch so hidden tabs incur zero network requests or IBKR data lines.
    pub fn sleep(&mut self) {
        self.hidden = true;
        self.cancel_in_flight();
    }

    pub fn wake(&mut self) {
        self.hidden = false;
        self.dirty = true;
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
        self.requested_expiry = preferred_expiry;
        self.expiries.clear();
        self.cached_chains.clear();
        self.cache_order.clear();
        self.last_error = None;
        self.unsupported_reason = None;
        self.spot_override = None;
        self.change_pct_override = None;
        self.generation += 1;
        self.revision += 1;
        self.dirty = true;
        self.rebuild_snapshot(crate::clock::now_ms());
    }

    fn cancel_in_flight(&mut self) {
        self.request_token = self.request_token.wrapping_add(1);
        self.in_flight = None;
        self.pending = None;
    }

    /// Polls any in-flight background fetch, starts a fetch if awake & unpaused & needed,
    /// enriches spot/change from `quotes`, and refreshes the immutable [`Snapshot`] only when dirty.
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
                    self.dirty = true;
                }
            }
        }

        // Poll completion without blocking.
        let outcome = self.pending.as_mut().and_then(Pending::poll);
        if let Some(outcome) = outcome {
            self.pending = None;
            if self.in_flight.as_ref().is_some_and(|(tok, _)| *tok == outcome.token) {
                self.in_flight = None;
            }
            // Ignore stale results from a superseded symbol/expiry/pause.
            if outcome.token == self.request_token && !self.paused && !self.hidden {
                match outcome.result {
                    Ok(chain) => {
                        self.last_error = None;
                        if !chain.expiries.is_empty() {
                            self.expiries = chain.expiries.clone();
                        }
                        if let Some(day) = chain.expiry {
                            if self.requested_expiry.is_none() {
                                self.requested_expiry = Some(day);
                            }
                            self.insert_cache(day, now_ms, chain);
                        } else if let Some(day) = outcome.key.expiry {
                            self.insert_cache(day, now_ms, chain);
                        }
                    }
                    Err(err) => {
                        self.last_error = Some(provider_message::message(&err));
                    }
                }
                self.revision += 1;
                self.dirty = true;
            }
        }

        // Start a background fetch only when awake, unpaused, optionable, and data is missing.
        if !self.paused
            && !self.hidden
            && self.unsupported_reason.is_none()
            && self.in_flight.is_none()
            && self.last_error.is_none()
        {
            let needed = if let Some(day) = self.requested_expiry
                && !self.cached_chains.contains_key(&day)
            {
                Some(Some(day))
            } else if self.requested_expiry.is_none() && self.cached_chains.is_empty() {
                Some(None)
            } else if let Some(cal) = calendar_expiry
                && !self.cached_chains.contains_key(&cal)
            {
                Some(Some(cal))
            } else {
                None
            };
            if let Some(expiry) = needed {
                self.start_fetch(ctx, expiry);
            }
        }

        if self.dirty {
            self.rebuild_snapshot(now_ms);
        }
    }

    fn insert_cache(&mut self, day: i64, now_ms: i64, chain: VenueChain) {
        self.cached_chains.insert(day, (now_ms, chain));
        self.cache_order.retain(|d| *d != day);
        self.cache_order.push_back(day);
        while self.cache_order.len() > MAX_CACHED_EXPIRIES {
            if let Some(evicted) = self.cache_order.pop_front() {
                self.cached_chains.remove(&evicted);
            }
        }
    }

    fn start_fetch(&mut self, ctx: &egui::Context, expiry: Option<i64>) {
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
        self.in_flight = Some((token, key));
        self.pending = Some(work_queue::start_for(source, Some(ctx.into()), move || FetchOutcome {
            token,
            key: req_key,
            result: fetch(source, &underlying, expiry),
        }));
        self.dirty = true;
    }

    fn rebuild_snapshot(&mut self, now_ms: i64) {
        let today = session::local_day(now_ms);
        self.snapshot = adapter::build_snapshot(SnapshotInput {
            source: self.source,
            underlying: &self.underlying,
            today,
            now_ms,
            revision: self.revision,
            generation: self.generation,
            spot_override: self.spot_override,
            change_pct_override: self.change_pct_override,
            expiries: &self.expiries,
            cached_chains: &self.cached_chains,
            loading: self.in_flight.is_some(),
            paused: self.paused,
            error: self.last_error.as_deref(),
            unsupported_reason: self.unsupported_reason.as_deref(),
        });
        self.dirty = false;
    }
}
