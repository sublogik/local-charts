//! The watchlist quote state machine, free of threads and clocks of its own so every
//! rule is testable with a fake provider and explicit times.
//!
//! Sidebars (one per window) say which markets they need and whether they are on
//! screen. Needs are merged by market, so one that sits in three lists or two windows is
//! requested once. Prices come from one batched request per source per round, plus a
//! one shared ticker socket per streamed source. A source that fails or is rate limited backs off
//! alone, keeping its last prices marked stale; a symbol the provider rejects is found
//! by splitting the batch and then left out for ten minutes.

use super::book::WatchlistQuoteBook;
use super::provider::{QuoteProvider, Supply};
use crate::i18n::tr;
use crate::model::alert::AlertProviderHealth;
use crate::model::watchlist::daily_change::{DailyChange, day_of};
use crate::model::watchlist::quote::{
    Freshness, WatchlistQuote, confirmed_ms, evaluate_freshness, page_samples,
    refresh_interval_secs,
};
use crate::service::provider_message::quote_message;
use local_charts_market::error::{ErrorKind, ProviderError, Scope};
use local_charts_market::venue::quotes::{Outcome, QuoteRequest};
use local_charts_market::venue::streams::StreamTick;
use local_charts_market_core::exchange::Market;
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::quote::SourceQuote;
use local_charts_market_core::market::session;
use local_charts_market_core::{DataSource, InstrumentId, Listing, VenueSymbol};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Mutex;

#[derive(Clone, Debug)]
pub struct Config {
    /// How often the loop plans a round. Each source is refreshed at its own interval.
    pub poll_interval_ms: i64,
    /// A source that fails is tried again after this long (seconds), doubling up to the cap.
    pub failure_backoff: (f64, f64),
    /// A rate limit backs off further.
    pub rate_limit_backoff: (f64, f64),
    pub rejected_retry_ms: i64,
    /// What the engine remembers about a market nobody asks for is dropped after this long.
    pub idle_grace_ms: i64,
    /// Products of a streamed source the socket has not answered yet are filled from REST after
    /// this long...
    pub stream_fallback_delay_ms: i64,
    /// ...and any product the socket has been quiet about is refreshed from REST this often.
    pub stream_refresh_ms: i64,
    /// A REST refresh of a streamed market that gives no price a day ago borrows the one its last
    /// tick gave, for this long: a quiet market keeps its change instead of losing it every refresh.
    pub stream_reference_ms: i64,
    pub chain_lookups_per_round: usize,
    /// Markets whose UTC-day reference is looked up in one round.
    pub reference_lookups_per_round: usize,
    /// A market that gave no UTC-day reference (it has not traded since 00:00 UTC) is asked
    /// again after this long.
    pub reference_retry_ms: i64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            poll_interval_ms: 5_000,
            failure_backoff: (5.0, 30.0),
            rate_limit_backoff: (15.0, 60.0),
            rejected_retry_ms: 600_000,
            idle_grace_ms: 600_000,
            stream_fallback_delay_ms: 6_000,
            stream_refresh_ms: 30_000,
            stream_reference_ms: 600_000,
            chain_lookups_per_round: 5,
            reference_lookups_per_round: 5,
            reference_retry_ms: 300_000,
        }
    }
}

/// Expire a lost or queued job. Once it starts, the provider's own request timeout
/// governs the call: another polling round must never duplicate running broker work.
const POLL_CLAIM_MS: i64 = 60_000;

struct PollClaim {
    issued_ms: i64,
    running: bool,
}

/// How long a look-up of a market's previous close may run before it is asked for again.
const REFERENCE_CLAIM_MS: i64 = 120_000;

/// How long a formula's request may be out before it is taken for lost: its lane may be waiting
/// on slow providers.
const FORMULA_CLAIM_MS: i64 = 600_000;

/// When a formula is next asked.
#[derive(Clone, Copy, Default)]
struct FormulaTurn {
    /// When the request now out was handed out.
    asked_ms: Option<i64>,
    running: bool,
    next_ms: i64,
    backoff_secs: f64,
}

/// How long a sidebar's demand lasts without being renewed. A sidebar draws every
/// frame it is on screen; one on a background tab or in a hidden or covered window
/// draws none, so its demand lapses instead of polling for nobody.
pub const SIDEBAR_LEASE_MS: i64 = 3_000;

/// The least time between two passes that forget idle markets.
const PRUNE_EVERY_MS: i64 = 5_000;

/// The price a market's change since 00:00 UTC is measured from, for one UTC day.
#[derive(Clone, Copy, Debug)]
struct DayReference {
    day: i64,
    /// `None` when the market gave none that day, as of `looked_up_ms`.
    price: Option<f64>,
    looked_up_ms: i64,
}

/// The rest of a leased sidebar's list, never part of its stream or focus.
#[derive(Default, PartialEq)]
pub(super) struct OtherPages {
    /// Rows whose place on a page depends on a live figure: read in turns.
    ranked: BTreeMap<String, InstrumentId>,
    /// Rows that only keep their last price: their order is fixed, or a filter or a folded
    /// section hides them.
    kept: BTreeSet<String>,
}

impl OtherPages {
    pub(super) fn new(ranked: &[InstrumentId], kept: &[InstrumentId]) -> Self {
        Self {
            ranked: ranked.iter().map(|id| (id.key(), id.clone())).collect(),
            kept: kept.iter().map(InstrumentId::key).collect(),
        }
    }

    fn holds(&self, key: &str) -> bool {
        self.ranked.contains_key(key) || self.kept.contains(key)
    }
}

/// The rows of other pages one listing's last round read besides its live demand.
struct Sample {
    at: i64,
    keys: BTreeSet<String>,
}

/// The least time between two samples of a listing, less a second of slack as in
/// [`Engine::is_due`]. A slower provider keeps its own interval.
const SAMPLE_EVERY_MS: i64 = 15_000 - 1_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lease {
    Persistent,
    Sidebar,
    StatusBar,
}

struct Consumer {
    other: OtherPages,
    instruments: BTreeMap<String, InstrumentId>,
    active: bool,
    /// Demand that lapses unless renewed (see `SIDEBAR_LEASE_MS`).
    lease: Lease,
    /// When the consumer last asked.
    seen_ms: i64,
    /// The market it has selected, by instrument key: the only one of a source whose socket
    /// (`QuoteStream::named_only`) streams for the watchlist.
    focus: Option<String>,
}

#[derive(Clone)]
struct SourceState {
    backoff_secs: f64,
    next_allowed_ms: i64,
    last_poll_ms: i64,
    last_successful_quote_ms: Option<i64>,
    last_error: Option<String>,
}

impl Default for SourceState {
    fn default() -> Self {
        Self {
            backoff_secs: 0.0,
            next_allowed_ms: i64::MIN,
            last_poll_ms: i64::MIN / 2,
            last_successful_quote_ms: None,
            last_error: None,
        }
    }
}

/// What a fetch round decided to ask one of a source's markets.
#[derive(Clone, Debug)]
pub struct Planned {
    pub listing: Listing,
    /// The issue time is the same token the engine retained under this listing or formula.
    claimed_ms: i64,
    /// `(instrument key, request)`.
    pub requests: Vec<(String, QuoteRequest)>,
}

pub struct Engine {
    book: WatchlistQuoteBook,
    config: Config,
    consumers: HashMap<u64, Consumer>,
    /// The rows of other pages each listing read last.
    samples: HashMap<Listing, Sample>,
    /// When each row of another page last had its turn, answered or not.
    sampled: HashMap<String, i64>,
    /// How many markets of each listing one request carries.
    batches: HashMap<Listing, usize>,
    status_only: HashSet<String>,
    known: HashMap<String, WatchlistQuote>,
    /// When each price was last confirmed by its provider; what freshness is judged by.
    received: HashMap<String, i64>,
    /// The markets asked for when the demand was last reconciled.
    asked: HashSet<String>,
    /// Markets asked for again after a time nobody asked, that their provider has not answered
    /// since: what the book holds of them is the price from before.
    unconfirmed: HashSet<String>,
    /// Per listing: a source's markets are separate APIs, which fail and back off on their own.
    sources: HashMap<Listing, SourceState>,
    rejected: HashMap<String, i64>,
    chains: HashMap<String, String>,
    chain_pending: HashMap<String, i64>,
    unresolved_chains: HashSet<String>,
    /// Per streamed source: the markets its shared socket carries, each with the instrument key
    /// whose price it is and its listing.
    stream_products: HashMap<DataSource, HashMap<VenueSymbol, (String, Listing)>>,
    /// When each streamed market was first asked for, by instrument key.
    stream_subscribed_at: HashMap<String, i64>,
    /// The price a day ago the last tick of each streamed market gave, and when: instrument key ->
    /// (price, time).
    stream_references: HashMap<String, (f64, i64)>,
    /// For markets whose ticks carry no market state: whether the last poll called each shut,
    /// and when it answered.
    polled_states: HashMap<String, (bool, i64)>,
    /// The last quote polled of each market that is polled beside its socket, and when it
    /// answered: what a tick is compared with, and completed from.
    polls: HashMap<String, (SourceQuote, i64)>,
    /// When each remembered market stopped being asked for (see `Config::idle_grace_ms`).
    idle_since: HashMap<String, i64>,
    last_prune_ms: i64,
    /// How the provider the engine runs on gets each source's prices.
    supplies: HashMap<Listing, Supply>,
    /// Per source: whether its trades come from the shared trade socket, for the selected row
    /// only, not every visible market (`QuoteStream::named_only`).
    named_only: HashMap<DataSource, bool>,
    /// What a crypto market's change is measured against (Settings ▸ Appearance). `known` holds
    /// the exchange's own figures whatever this is; the book gets them measured as it says.
    daily_change: DailyChange,
    /// Per market: the previous daily close, for `DailyChange::PreviousClose`.
    day_references: HashMap<String, DayReference>,
    /// Markets whose look-up is running in the background, and when it was handed out: a look-up
    /// the lane never ran, or that never came back, is asked again after `REFERENCE_CLAIM_MS`.
    reference_pending: HashMap<String, i64>,
    /// Per formula, by instrument key. A formula's markets are other providers', so it is asked
    /// outside the round and backs off on its own.
    formulas: HashMap<String, FormulaTurn>,
    /// The day of its own grid each source was last published on, so that the quotes of a source
    /// whose day has turned are shown again without waiting for a new price.
    day_seen: HashMap<DataSource, i64>,
    /// Listings with an async quote poll currently running on their worker lane.
    in_flight: HashMap<Listing, PollClaim>,
}

impl Engine {
    pub fn new(book: WatchlistQuoteBook, config: Config, provider: &dyn QuoteProvider) -> Self {
        Self {
            book,
            config,
            consumers: HashMap::new(),
            samples: HashMap::new(),
            sampled: HashMap::new(),
            status_only: HashSet::new(),
            known: HashMap::new(),
            received: HashMap::new(),
            asked: HashSet::new(),
            unconfirmed: HashSet::new(),
            sources: HashMap::new(),
            rejected: HashMap::new(),
            chains: HashMap::new(),
            chain_pending: HashMap::new(),
            unresolved_chains: HashSet::new(),
            stream_products: HashMap::new(),
            stream_subscribed_at: HashMap::new(),
            stream_references: HashMap::new(),
            polled_states: HashMap::new(),
            polls: HashMap::new(),
            idle_since: HashMap::new(),
            last_prune_ms: i64::MIN / 2,
            daily_change: DailyChange::default(),
            day_references: HashMap::new(),
            reference_pending: HashMap::new(),
            formulas: HashMap::new(),
            day_seen: HashMap::new(),
            in_flight: HashMap::new(),
            supplies: DataSource::ALL
                .into_iter()
                .flat_map(|source| {
                    [Market::Spot, Market::Perpetual].map(|market| Listing::new(source, market))
                })
                .map(|listing| (listing, provider.supply(listing)))
                .collect(),
            batches: DataSource::ALL
                .into_iter()
                .flat_map(|source| {
                    [Market::Spot, Market::Perpetual].map(|market| Listing::new(source, market))
                })
                .map(|listing| (listing, provider.batch_size(listing)))
                .collect(),
            named_only: DataSource::ALL
                .into_iter()
                .map(|source| (source, provider.named_only(source)))
                .collect(),
        }
    }

    fn supply(&self, listing: Listing) -> Supply {
        self.supplies[&listing]
    }

    /// Eligibility belongs to the contract, not only its venue. IBKR's continuous
    /// history cannot provide any live watchlist price, including a fallback poll.
    fn supply_for(&self, instrument: &InstrumentId) -> Supply {
        if instrument.source.is_continuous_future(&instrument.symbol) {
            Supply::None
        } else {
            self.supply(instrument.listing())
        }
    }

    /// Reads the provider's supplies and socket shapes again, for a key saved or removed since the
    /// engine started: an Alpaca socket opens when its keys arrive and closes when they go.
    pub fn refresh_supplies(&mut self, provider: &dyn QuoteProvider, now: i64) {
        for listing in self.supplies.keys().copied().collect::<Vec<_>>() {
            self.supplies.insert(listing, provider.supply(listing));
            self.batches.insert(listing, provider.batch_size(listing));
        }
        for source in DataSource::ALL {
            let focused = provider.named_only(source);
            self.named_only.insert(source, focused);
        }
        self.reconcile(now);
    }

    pub fn poll_interval_ms(&self) -> i64 {
        self.config.poll_interval_ms
    }

    // MARK: Subscriptions

    /// What `consumer` (a window's sidebar) needs now. An inactive consumer keeps its
    /// place but asks for nothing until it is active again.
    pub fn update(
        &mut self,
        consumer: u64,
        instruments: Vec<InstrumentId>,
        active: bool,
        now: i64,
    ) {
        self.put(
            consumer,
            instruments,
            active,
            Lease::Persistent,
            OtherPages::default(),
            now,
        );
    }

    /// Like `update`, for a sidebar: the demand also lapses when it stops being renewed
    /// (a background tab, a hidden or covered window), see `expire_leases`.
    pub fn update_leased(
        &mut self,
        consumer: u64,
        instruments: Vec<InstrumentId>,
        active: bool,
        now: i64,
    ) {
        self.put(
            consumer,
            instruments,
            active,
            Lease::Sidebar,
            OtherPages::default(),
            now,
        );
    }

    pub(super) fn update_pages(
        &mut self,
        consumer: u64,
        instruments: Vec<InstrumentId>,
        other: OtherPages,
        now: i64,
    ) {
        self.put(consumer, instruments, true, Lease::Sidebar, other, now);
    }

    pub(super) fn update_status(&mut self, owner: u64, instruments: Vec<InstrumentId>, now: i64) {
        let none = OtherPages::default();
        self.put(owner, instruments, true, Lease::StatusBar, none, now);
    }

    fn put(
        &mut self,
        consumer: u64,
        instruments: Vec<InstrumentId>,
        active: bool,
        lease: Lease,
        other: OtherPages,
        now: i64,
    ) {
        let instruments: BTreeMap<String, InstrumentId> = instruments
            .into_iter()
            .map(|instrument| (instrument.key(), instrument))
            .collect();
        // A sidebar republishes its rows every frame: an unchanged set only renews.
        if let Some(held) = self.consumers.get_mut(&consumer)
            && held.instruments == instruments
            && held.active == active
            && held.lease == lease
            && held.other == other
        {
            held.seen_ms = now;
            return;
        }
        // A consumer that is re-inserted keeps the row it had selected, unless that row is no
        // longer one of its own: a filtered-out row is no focus of its socket.
        let focus = self
            .consumers
            .get(&consumer)
            .and_then(|held| held.focus.clone())
            .filter(|focus| instruments.contains_key(focus));
        self.consumers.insert(
            consumer,
            Consumer {
                other,
                instruments,
                active,
                lease,
                seen_ms: now,
                focus,
            },
        );
        self.reconcile(now);
    }

    /// The market `consumer`'s sidebar has selected, by instrument key. A source whose socket
    /// is on the shared trade socket (`QuoteStream::named_only`) streams this one and nothing
    /// else; `None` leaves it unstreamed.
    pub fn set_focus(&mut self, consumer: u64, focus: Option<InstrumentId>, now: i64) {
        let Some(held) = self.consumers.get_mut(&consumer) else {
            return;
        };
        let focus = focus.map(|instrument| instrument.key());
        if held.focus == focus {
            return;
        }
        held.focus = focus;
        self.reconcile(now);
    }

    /// The markets the focused icons of active sidebars have selected, by instrument key.
    fn focus_keys(&self) -> HashSet<String> {
        self.consumers
            .values()
            .filter(|consumer| consumer.active)
            .filter_map(|consumer| consumer.focus.clone())
            .collect()
    }

    /// Refresh a visible view's existing set without rebuilding its markets on every frame.
    pub(super) fn renew_sidebar(&mut self, owner: u64, now: i64) {
        if let Some(held) = self.consumers.get_mut(&owner)
            && held.lease == Lease::Sidebar
        {
            held.seen_ms = now;
            if !held.active {
                held.active = true;
                self.reconcile(now);
            }
        }
    }

    /// Silences leased consumers that stopped asking; true when any did. They keep their
    /// place and wake on their next `update_leased`.
    pub fn expire_leases(&mut self, now: i64) -> bool {
        let mut expired = false;
        for consumer in self.consumers.values_mut() {
            if consumer.lease != Lease::Persistent
                && consumer.active
                && now - consumer.seen_ms > SIDEBAR_LEASE_MS
            {
                consumer.active = false;
                expired = true;
            }
        }
        if expired {
            self.reconcile(now);
        } else if now - self.last_prune_ms >= PRUNE_EVERY_MS {
            // The focused loop runs up to 20 times a second. Build the demand
            // map only when cleanup actually needs it.
            self.prune(&self.wanted(), now);
        }
        expired
    }

    /// A leased consumer is half way to lapsing: the caller asks the UI to draw so a
    /// visible sidebar renews (a hidden one will not, and lapses).
    pub fn lease_aging(&self, now: i64) -> bool {
        self.consumers.values().any(|consumer| {
            consumer.lease == Lease::Sidebar
                && consumer.active
                && now - consumer.seen_ms > SIDEBAR_LEASE_MS / 2
        })
    }

    pub fn release(&mut self, consumer: u64, now: i64) {
        self.consumers.remove(&consumer);
        self.reconcile(now);
    }

    /// The markets whose price in the book is from before anybody asked for them again.
    pub fn unconfirmed(&self) -> HashSet<String> {
        self.unconfirmed.clone()
    }

    /// Every market an active sidebar needs, once each.
    pub fn wanted(&self) -> BTreeMap<String, InstrumentId> {
        let mut wanted = BTreeMap::new();
        for consumer in self.consumers.values().filter(|consumer| consumer.active) {
            for (key, instrument) in &consumer.instruments {
                wanted
                    .entry(key.clone())
                    .or_insert_with(|| instrument.clone());
            }
        }
        wanted
    }

    fn poll_pending(&self, listing: Listing, now: i64) -> bool {
        self.in_flight.get(&listing).is_some_and(|claim| {
            claim.running || (0..POLL_CLAIM_MS).contains(&now.saturating_sub(claim.issued_ms))
        })
    }

    /// Adds rows of other pages to the round of each listing that is due, as many as
    /// [`page_samples`] allows. Rows that have never had a turn go first, then the ones whose
    /// price is oldest, so every row comes round however prices reorder the list and a market
    /// that never answers holds nobody up.
    fn rotate_pages(&mut self, wanted: &BTreeMap<String, InstrumentId>, now: i64) {
        let mut waiting = HashMap::<Listing, BTreeMap<(i64, &String), &InstrumentId>>::new();
        for (key, id) in self
            .consumers
            .values()
            .filter(|consumer| consumer.active)
            .flat_map(|consumer| &consumer.other.ranked)
        {
            let listing = id.listing();
            if wanted.contains_key(key)
                || self
                    .samples
                    .get(&listing)
                    .is_some_and(|last| now.saturating_sub(last.at) < SAMPLE_EVERY_MS)
                || !self.is_due(listing, now)
                || self.poll_pending(listing, now)
                || self.supply_for(id) == Supply::None
                || self.rejected.get(key).is_some_and(|until| *until > now)
                // Not to be asked without a network, and none was found.
                || self.unresolved_chains.contains(key)
            {
                continue;
            }
            let turn = self.sampled.get(key).max(self.received.get(key));
            waiting
                .entry(listing)
                .or_default()
                .insert((turn.copied().unwrap_or(i64::MIN), key), id);
        }
        let mut rounds = Vec::new();
        for (listing, rows) in waiting {
            let shown = wanted
                .iter()
                .filter(|(key, id)| id.listing() == listing && self.is_polled(key, id, now))
                .count();
            let batch = self.batches.get(&listing).copied().unwrap_or(1);
            let keys: BTreeSet<String> = rows
                .into_keys()
                .take(page_samples(listing.source, shown, batch))
                .map(|(_, key)| key.clone())
                .collect();
            rounds.push((listing, keys));
        }
        for (listing, keys) in rounds {
            for key in &keys {
                // A pool whose network is still being looked up is asked for when it is known.
                if self.supply(listing) != Supply::Pools || self.chains.contains_key(key) {
                    self.sampled.insert(key.clone(), now);
                }
            }
            self.samples.insert(listing, Sample { at: now, keys });
        }
    }

    fn samples_at(&self, now: Option<i64>) -> impl Iterator<Item = (&String, &InstrumentId)> {
        self.samples
            .values()
            .filter(move |sample| now.is_none_or(|now| now == sample.at))
            .flat_map(|sample| &sample.keys)
            .filter_map(|key| {
                self.consumers
                    .values()
                    .filter(|consumer| consumer.active)
                    .find_map(|consumer| consumer.other.ranked.get_key_value(key))
            })
    }

    /// A rotating quote can also need a pool network or a daily reference.
    fn with_samples(&self, now: Option<i64>) -> BTreeMap<String, InstrumentId> {
        let mut targets = self.wanted();
        for (key, id) in self.samples_at(now) {
            targets.insert(key.clone(), id.clone());
        }
        targets
    }

    fn is_wanted(&self, key: &str, sample_at: Option<i64>) -> bool {
        self.consumers
            .values()
            .any(|consumer| consumer.active && consumer.instruments.contains_key(key))
            || self.samples_at(sample_at).any(|(sample, _)| sample == key)
    }

    #[cfg(test)]
    pub fn subscriber_count(&self, instrument: &InstrumentId) -> usize {
        let key = instrument.key();
        self.consumers
            .values()
            .filter(|consumer| consumer.active && consumer.instruments.contains_key(&key))
            .count()
    }

    pub fn has_subscriptions(&self) -> bool {
        self.consumers.values().any(|consumer| {
            consumer.active
                && (!consumer.instruments.is_empty() || !consumer.other.ranked.is_empty())
        })
    }

    pub fn provider_health(&self) -> Vec<AlertProviderHealth> {
        let wanted = self.wanted();
        let mut listings: Vec<Listing> = wanted.values().map(InstrumentId::listing).collect();
        listings.sort_by_key(|listing| listing_order(*listing));
        listings.dedup();
        listings
            .into_iter()
            .map(|listing| {
                let state = self.sources.get(&listing).cloned().unwrap_or_default();
                let has_data_gap = wanted.iter().any(|(key, instrument)| {
                    instrument.listing() == listing
                        && self
                            .known
                            .get(key)
                            .is_none_or(|quote| !quote.freshness.is_current())
                });
                AlertProviderHealth {
                    source: listing.source,
                    market: listing.market,
                    last_successful_quote_ms: state.last_successful_quote_ms,
                    last_error: state.last_error,
                    retry_at_ms: (state.next_allowed_ms > 0).then_some(state.next_allowed_ms),
                    has_data_gap,
                }
            })
            .collect()
    }

    /// The products the shared socket of `source` should carry, sorted.
    pub fn stream_products(&self, source: DataSource) -> Vec<VenueSymbol> {
        let mut products: Vec<VenueSymbol> = self
            .stream_products
            .get(&source)
            .map(|products| products.keys().cloned().collect())
            .unwrap_or_default();
        products.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        products
    }

    fn reconcile(&mut self, now: i64) {
        let wanted = self.wanted();
        self.status_only.clear();
        for consumer in self
            .consumers
            .values()
            .filter(|c| c.active && c.lease == Lease::StatusBar)
        {
            self.status_only
                .extend(consumer.instruments.keys().cloned());
        }
        if !self.status_only.is_empty() {
            self.status_only.retain(|key| {
                !self.consumers.values().any(|c| {
                    c.active && c.lease != Lease::StatusBar && c.instruments.contains_key(key)
                })
            });
        }
        self.prune(&wanted, now);
        for key in wanted.keys() {
            if !self.asked.contains(key) && self.received.contains_key(key) {
                self.unconfirmed.insert(key.clone());
            }
        }
        self.asked = wanted.keys().cloned().collect();
        if wanted.is_empty() {
            self.stream_products.clear();
            return;
        }
        for (key, instrument) in &wanted {
            if self.supply_for(instrument) == Supply::None && !self.known.contains_key(key) {
                let reason = if instrument.source.is_continuous_future(&instrument.symbol) {
                    tr!(
                        "IBKR continuous charts refresh periodically. Choose a dated contract for watchlist quotes."
                    )
                } else if instrument.symbol.starts_with("portfolio:") {
                    tr!("Portfolio cards have no market quote")
                } else {
                    tr!("Index charts have no market quote")
                };
                self.publish(key, WatchlistQuote::unsupported(Some(reason.to_owned())));
            }
        }
        // Prices that aged while nothing was polling must not read as live on return.
        self.age_quotes(now);
        self.sync_streams(&wanted, now);
    }

    /// Forgets markets nobody has asked for during the grace period: their prices, the
    /// moments they were confirmed, their refusals and socket bookkeeping. Without this a
    /// long session that imports, deletes and browses many markets only ever grows, and a
    /// market that returns hours later would show an hours-old price at once.
    fn prune(&mut self, wanted: &BTreeMap<String, InstrumentId>, now: i64) {
        // Reconciling and planning are frequent; forgetting is not urgent.
        if now - self.last_prune_ms < PRUNE_EVERY_MS {
            return;
        }
        self.last_prune_ms = now;
        // A canceled job can leave a reservation or lookup answer even when no
        // price has ever arrived. Include those markets and avoid copying active keys.
        let remembered = self
            .known
            .keys()
            .chain(self.received.keys())
            .chain(self.rejected.keys())
            .chain(self.stream_subscribed_at.keys())
            .chain(self.stream_references.keys())
            .chain(self.polled_states.keys())
            .chain(self.polls.keys())
            .chain(self.chains.keys())
            .chain(self.chain_pending.keys())
            .chain(self.unresolved_chains.iter())
            .chain(self.day_references.keys())
            .chain(self.reference_pending.keys())
            .chain(self.formulas.keys())
            .chain(self.sampled.keys());
        for key in remembered {
            if wanted.contains_key(key)
                || self
                    .consumers
                    .values()
                    .any(|v| v.active && v.other.holds(key))
            {
                self.idle_since.remove(key);
            } else if !self.idle_since.contains_key(key) {
                self.idle_since.insert(key.clone(), now);
            }
        }
        let expired: Vec<String> = self
            .idle_since
            .iter()
            .filter(|(_, since)| now - **since > self.config.idle_grace_ms)
            .map(|(key, _)| key.clone())
            .collect();
        if expired.is_empty() {
            return;
        }
        for key in &expired {
            self.idle_since.remove(key);
            self.known.remove(key);
            self.received.remove(key);
            self.unconfirmed.remove(key);
            self.rejected.remove(key);
            self.stream_subscribed_at.remove(key);
            self.stream_references.remove(key);
            self.polled_states.remove(key);
            self.polls.remove(key);
            self.chains.remove(key);
            self.chain_pending.remove(key);
            self.unresolved_chains.remove(key);
            self.day_references.remove(key);
            self.reference_pending.remove(key);
            self.formulas.remove(key);
            self.sampled.remove(key);
        }
        self.book.remove(&expired);
    }

    #[cfg(test)]
    pub fn remembered_markets(&self) -> usize {
        self.known.len()
            + self.received.len()
            + self.rejected.len()
            + self.stream_subscribed_at.len()
            + self.stream_references.len()
            + self.polled_states.len()
            + self.polls.len()
            + self.chains.len()
            + self.chain_pending.len()
            + self.unresolved_chains.len()
            + self.day_references.len()
            + self.reference_pending.len()
            + self.formulas.len()
            + self.sampled.len()
            + self.idle_since.len()
    }

    fn sync_streams(&mut self, wanted: &BTreeMap<String, InstrumentId>, now: i64) {
        let focused = self.focus_keys();
        let mut streams: HashMap<DataSource, HashMap<VenueSymbol, (String, Listing)>> =
            HashMap::new();
        for (key, instrument) in wanted {
            if self.supply_for(instrument) != Supply::Streamed {
                continue;
            }
            // The fallback poll starts from when the market was first asked for, whether or not
            // the socket carries it this moment.
            self.stream_subscribed_at.entry(key.clone()).or_insert(now);
            // A watchlist socket cannot price an option or an open-interest series.
            // Their poll fallback still starts at the time recorded above.
            if instrument.source.option(&instrument.symbol).is_some()
                || !instrument.source.streams_symbol(&instrument.symbol)
            {
                continue;
            }
            let named_only = self
                .named_only
                .get(&instrument.source)
                .copied()
                .unwrap_or(false);
            if named_only && !focused.contains(key) {
                continue;
            }
            streams.entry(instrument.source).or_default().insert(
                instrument.venue_symbol(),
                (key.clone(), instrument.listing()),
            );
        }
        self.stream_products = streams;
    }

    // MARK: Planning a round

    /// DEX pairs saved without a known network, to look up this round.
    pub fn missing_chains(&self) -> Vec<InstrumentId> {
        self.with_samples(None)
            .into_iter()
            .filter(|(key, instrument)| {
                self.supply_for(instrument) == Supply::Pools
                    && !self.chain_pending.contains_key(key)
                    && !self.chains.contains_key(key)
                    && !self.unresolved_chains.contains(key)
            })
            .map(|(_, instrument)| instrument)
            .take(self.config.chain_lookups_per_round)
            .collect()
    }

    pub fn claim_chains(&mut self, now: i64) -> Vec<InstrumentId> {
        self.chain_pending
            .retain(|_, since| now - *since < REFERENCE_CLAIM_MS);
        let due = self.missing_chains();
        for instrument in &due {
            self.chain_pending.insert(instrument.key(), now);
        }
        due
    }

    pub fn set_chain(&mut self, instrument: &InstrumentId, chain: Option<String>, asked_at: i64) {
        let key = instrument.key();
        if self.chain_pending.get(&key) != Some(&asked_at) {
            return;
        }
        self.chain_pending.remove(&key);
        match chain {
            Some(chain) => {
                self.chains.insert(key, chain);
            }
            None => {
                // Don't ask again this session; the row keeps its dash and says why.
                self.unresolved_chains.insert(key.clone());
                self.publish(
                    &key,
                    WatchlistQuote {
                        freshness: Freshness::Unavailable,
                        note: Some(tr!("Couldn't find this pair's network").to_owned()),
                        ..WatchlistQuote::default()
                    },
                );
            }
        }
    }

    // MARK: Change since 00:00 UTC

    /// Takes the choice of what a crypto market's change is measured against, and shows every
    /// price again as it says.
    pub fn set_daily_change(&mut self, choice: DailyChange, now: i64) {
        if self.daily_change == choice {
            return;
        }
        self.daily_change = choice;
        let all = self.known.clone();
        self.publish_batch(self.measured(all, now));
    }

    /// Markets whose previous daily close is not known for today, to look up this round.
    pub fn missing_references(&self, now: i64) -> Vec<InstrumentId> {
        if self.daily_change != DailyChange::PreviousClose {
            return Vec::new();
        }
        self.with_samples(None)
            .into_iter()
            .filter(|(key, instrument)| {
                let Some(grid) = DailyChange::day_grid(instrument.source) else {
                    return false;
                };
                match self.day_references.get(key) {
                    None => true,
                    Some(reference) if reference.day != day_of(grid, now) => true,
                    Some(reference) => {
                        reference.price.is_none()
                            && now - reference.looked_up_ms >= self.config.reference_retry_ms
                    }
                }
            })
            .map(|(_, instrument)| instrument)
            .take(self.config.reference_lookups_per_round)
            .collect()
    }

    /// [`Self::missing_references`] that no look-up is running for, handed out: the caller runs
    /// each in the background and reports it with [`Self::set_reference`].
    pub fn claim_references(&mut self, now: i64) -> Vec<InstrumentId> {
        self.reference_pending
            .retain(|_, since| now - *since < REFERENCE_CLAIM_MS);
        let pending = &self.reference_pending;
        let due: Vec<InstrumentId> = self
            .missing_references(now)
            .into_iter()
            .filter(|instrument| !pending.contains_key(&instrument.key()))
            .collect();
        for instrument in &due {
            self.reference_pending.insert(instrument.key(), now);
        }
        due
    }

    /// Records what a look-up found (`None`: the market has not traded today, or the look-up
    /// failed) and shows the market's price measured from it.
    pub fn set_reference(&mut self, instrument: &InstrumentId, price: Option<f64>, now: i64) {
        let Some(grid) = DailyChange::day_grid(instrument.source) else {
            return;
        };
        let key = instrument.key();
        if self.reference_pending.get(&key) != Some(&now) {
            return;
        }
        self.reference_pending.remove(&key);
        self.day_references.insert(
            key.clone(),
            DayReference {
                day: day_of(grid, now),
                price,
                looked_up_ms: now,
            },
        );
        if let Some(quote) = self.known.get(&key) {
            let updates = HashMap::from([(key, quote.clone())]);
            self.publish_batch(self.measured(updates, now));
        }
    }

    /// `quotes` as the book shows them: with `DailyChange::PreviousClose`, a crypto or forex
    /// market's change is measured from its previous daily close, once that is known for today.
    /// Until then it keeps the exchange's own rolling figure rather than going blank.
    fn measured(
        &self,
        mut quotes: HashMap<String, WatchlistQuote>,
        now: i64,
    ) -> HashMap<String, WatchlistQuote> {
        if self.daily_change != DailyChange::PreviousClose {
            return quotes;
        }
        for (key, quote) in &mut quotes {
            let Some(grid) = self.source_of(key).and_then(DailyChange::day_grid) else {
                continue;
            };
            let previous = self
                .day_references
                .get(key)
                .filter(|reference| reference.day == day_of(grid, now))
                .and_then(|reference| reference.price);
            if let Some(previous) = previous {
                *quote = quote.since_previous_close(previous);
            }
        }
        quotes
    }

    /// Shows a source's quotes again, measured against today's reference, once its day has turned:
    /// a market that is quiet at the turn has no price to republish them with.
    fn turn_days(&mut self, now: i64) {
        let mut turned: HashSet<DataSource> = HashSet::new();
        for key in self.known.keys() {
            let Some(source) = self.source_of(key) else {
                continue;
            };
            let Some(grid) = DailyChange::day_grid(source) else {
                continue;
            };
            let day = day_of(grid, now);
            if self.day_seen.get(&source) != Some(&day) {
                turned.insert(source);
            }
        }
        for source in &turned {
            if let Some(grid) = DailyChange::day_grid(*source) {
                self.day_seen.insert(*source, day_of(grid, now));
            }
        }
        if turned.is_empty() {
            return;
        }
        let quotes: HashMap<String, WatchlistQuote> = self
            .known
            .iter()
            .filter(|(key, _)| {
                self.source_of(key)
                    .is_some_and(|source| turned.contains(&source))
            })
            .map(|(key, quote)| (key.clone(), quote.clone()))
            .collect();
        self.publish_batch(self.measured(quotes, now));
    }

    /// Whether to poll `instrument` now.
    fn is_polled(&self, key: &str, instrument: &InstrumentId, now: i64) -> bool {
        if self.rejected.get(key).is_some_and(|until| *until > now) {
            return false;
        }
        match self.supply_for(instrument) {
            Supply::None => false,
            // Ticks don't stand in for these sources' quotes
            // ([`DataSource::polls_beside_its_stream`]).
            Supply::Streamed if instrument.source.polls_beside_its_stream() => true,
            Supply::Streamed => {
                // The socket supplies prices; REST fills a product it has not answered, and
                // refreshes one it has gone quiet on, so a thin market's price never ages.
                if let Some(last) = self.received.get(key) {
                    return now - last >= self.config.stream_refresh_ms;
                }
                self.stream_subscribed_at
                    .get(key)
                    .is_some_and(|since| now - since >= self.config.stream_fallback_delay_ms)
            }
            Supply::Pools => self.chains.contains_key(key),
            Supply::Polled => true,
        }
    }

    /// Whether `listing` may be asked now: not while it backs off from a failure.
    fn is_allowed(&self, listing: Listing, now: i64) -> bool {
        self.sources
            .get(&listing)
            .is_none_or(|state| now >= state.next_allowed_ms)
    }

    fn is_due(&self, listing: Listing, now: i64) -> bool {
        if !self.is_allowed(listing, now) {
            return false;
        }
        let state = self.sources.get(&listing).cloned().unwrap_or_default();
        // A second of slack: rounds drift a little late.
        now - state.last_poll_ms >= refresh_interval_secs(listing.source) as i64 * 1_000 - 1_000
    }

    /// The formulas that are due, handed out in up to two batches: the caller asks each in the
    /// background with [`fetch_claimed`], as their markets' providers may keep a request waiting
    /// for seconds, and no other price waits with it. Those with a market whose host spaces its
    /// requests are apart from the rest.
    pub fn claim_formulas(&mut self, now: i64) -> Vec<Planned> {
        let wanted = self.with_samples(Some(now));
        let interval = refresh_interval_secs(DataSource::Formula) as i64 * 1_000 - 1_000;
        let mut batches: BTreeMap<bool, Planned> = BTreeMap::new();
        for (key, instrument) in &wanted {
            if instrument.source != DataSource::Formula || !self.is_polled(key, instrument, now) {
                continue;
            }
            let turn = self.formulas.entry(key.clone()).or_default();
            let out = turn.running || turn.asked_ms.is_some_and(|at| now - at < FORMULA_CLAIM_MS);
            if out || now < turn.next_ms {
                continue;
            }
            turn.asked_ms = Some(now);
            turn.next_ms = now + interval;
            let request = QuoteRequest {
                symbol: instrument.venue_symbol(),
                chain: None,
            };
            let paced = crate::service::work_queue::is_paced_formula(&instrument.symbol);
            batches
                .entry(paced)
                .or_insert_with(|| Planned {
                    listing: instrument.listing(),
                    claimed_ms: now,
                    requests: Vec::new(),
                })
                .requests
                .push((key.clone(), request));
        }
        batches.into_values().collect()
    }

    /// One round: every due listing but the formulas' gets one batched request.
    pub fn plan(&mut self, now: i64) -> Vec<Planned> {
        let wanted = self.wanted();
        self.prune(&wanted, now);
        self.age_quotes(now);
        self.turn_days(now);
        self.rotate_pages(&wanted, now);
        let mut by_listing: BTreeMap<(u8, bool), Planned> = BTreeMap::new();
        // Samples use the quote endpoint even when a visible row would stream.
        // Append them after live owners so a partial batch serves those first.
        let samples = self
            .samples_at(Some(now))
            .filter(|(key, _)| !wanted.contains_key(*key));
        for (key, instrument) in wanted.iter().chain(samples) {
            if instrument.source == DataSource::Formula {
                continue;
            }
            if wanted.contains_key(key) {
                if !self.is_polled(key, instrument, now) {
                    continue;
                }
            } else if self.supply_for(instrument) == Supply::Pools && !self.chains.contains_key(key)
            {
                continue;
            }
            let listing = instrument.listing();
            let request = QuoteRequest {
                symbol: instrument.venue_symbol(),
                chain: self.chains.get(key).cloned(),
            };
            by_listing
                .entry(listing_order(listing))
                .or_insert_with(|| Planned {
                    listing,
                    claimed_ms: now,
                    requests: Vec::new(),
                })
                .requests
                .push((key.clone(), request));
        }
        let mut plan = Vec::new();
        let focused = self.focus_keys();
        for mut planned in by_listing.into_values() {
            if self.poll_pending(planned.listing, now) {
                continue;
            }
            // Prioritize focused/active chart symbols ahead of sidebar-only watchlist rows so
            // bounded IBKR quote batches serve visible charts first.
            if planned.listing.source == DataSource::Ibkr {
                // After a partial answer, give the still waiting rows the next turn.
                // Off-page samples stay behind all live owners, including alerts.
                planned.requests.sort_by_key(|(key, _)| {
                    (
                        !wanted.contains_key(key),
                        !focused.contains(key),
                        self.received.get(key).copied(),
                    )
                });
            }
            if self.is_due(planned.listing, now) {
                self.sources
                    .entry(planned.listing)
                    .or_default()
                    .last_poll_ms = now;
                plan.push(planned);
                continue;
            }
            // A market nobody has asked about yet is asked at once, alone, rather than after
            // its source's interval (a minute for the crypto market caps); the source's own
            // rounds keep their time.
            planned
                .requests
                .retain(|(key, _)| !self.known.contains_key(key));
            if !planned.requests.is_empty() && self.is_allowed(planned.listing, now) {
                plan.push(planned);
            }
        }
        plan
    }

    /// Plan and reserve in one lock. A queued job may wake after its reservation has
    /// already expired and been replaced by a more recent one.
    pub fn claim_quotes(&mut self, now: i64) -> Vec<Planned> {
        let due = self.plan(now);
        for batch in &due {
            self.in_flight.insert(
                batch.listing,
                PollClaim {
                    issued_ms: batch.claimed_ms,
                    running: false,
                },
            );
        }
        due
    }

    fn still_claimed(&self, batch: &mut Planned) -> bool {
        if batch.listing.source == DataSource::Formula {
            batch.requests.retain(|(key, _)| {
                self.formulas.get(key).and_then(|turn| turn.asked_ms) == Some(batch.claimed_ms)
            });
            !batch.requests.is_empty()
        } else {
            self.in_flight
                .get(&batch.listing)
                .is_some_and(|claim| claim.issued_ms == batch.claimed_ms)
        }
    }

    /// Recheck demand after waiting for a worker slot. A chart switch or a sidebar
    /// closing can leave a queued batch with fewer symbols, or none at all.
    fn begin_claimed(&mut self, batch: &mut Planned) -> bool {
        if !self.still_claimed(batch) {
            return false;
        }
        if let Some(claim) = self.in_flight.get_mut(&batch.listing) {
            if claim.running {
                return false;
            }
            claim.running = true;
        }
        batch.requests.retain(|(key, _)| {
            let wanted = self.is_wanted(key, Some(batch.claimed_ms));
            if batch.listing.source == DataSource::Formula
                && let Some(turn) = self.formulas.get_mut(key)
            {
                if turn.running {
                    return false;
                }
                if wanted {
                    turn.running = true;
                } else {
                    turn.asked_ms = None;
                    turn.next_ms = 0;
                }
            }
            wanted
        });
        if batch.requests.is_empty() {
            self.in_flight.remove(&batch.listing);
            return false;
        }
        true
    }

    fn apply_claimed(&mut self, mut batch: Planned, outcome: &Outcome, now: i64) {
        if !self.still_claimed(&mut batch) {
            return;
        }
        self.in_flight.remove(&batch.listing);
        self.apply(&batch, outcome, now);
    }

    // MARK: Applying results

    /// Takes in a formula batch: each formula that failed waits by its own count.
    fn schedule_formulas(
        &mut self,
        planned: &Planned,
        failed: &HashMap<&str, &ProviderError>,
        now: i64,
    ) {
        for (key, request) in &planned.requests {
            let Some(turn) = self.formulas.get_mut(key) else {
                continue;
            };
            turn.asked_ms = None;
            turn.running = false;
            let Some(failure) = failed.get(request.symbol.as_str()) else {
                turn.backoff_secs = 0.0;
                continue;
            };
            // Never sooner than a formula that answered.
            if failure.kind == ErrorKind::MissingKey {
                turn.next_ms = turn.next_ms.max(now + 60_000);
                continue;
            }
            let (low, high) = if failure.is_rate_limited() {
                self.config.rate_limit_backoff
            } else {
                self.config.failure_backoff
            };
            turn.backoff_secs = (turn.backoff_secs * 2.0).max(low).min(high);
            turn.next_ms = turn.next_ms.max(now + (turn.backoff_secs * 1_000.0) as i64);
        }
    }

    fn apply(&mut self, planned: &Planned, outcome: &Outcome, now: i64) {
        let source = planned.listing.source;
        if let Some(failure) = outcome.worst_failure() {
            crate::service::diagnostics::record_provider(
                source,
                "watchlist quotes",
                &format!("{:?}", failure.kind),
                &quote_message(failure),
            );
        } else if !outcome.rejected.is_empty() {
            crate::service::diagnostics::record_provider(
                source,
                "watchlist quotes",
                "rejected",
                &format!("{} symbol(s) rejected", outcome.rejected.len()),
            );
        }
        let mut state = self
            .sources
            .get(&planned.listing)
            .cloned()
            .unwrap_or_default();
        let mut updates: HashMap<String, WatchlistQuote> = HashMap::new();

        // Why each failed symbol failed; the first reason wins.
        let mut failed: HashMap<&str, &ProviderError> = HashMap::new();
        for (symbols, failure) in &outcome.failed {
            for symbol in symbols {
                failed.entry(symbol.as_str()).or_insert(failure);
            }
        }
        let source_answered = !outcome.quotes.is_empty() || outcome.complete;
        if source == DataSource::Formula {
            self.schedule_formulas(planned, &failed, now);
        }
        match outcome.worst_failure() {
            // One formula's failing market says nothing of the others', which ask other hosts:
            // it waits by its own turn.
            Some(failure) if source == DataSource::Formula => {
                state.last_error = Some(quote_message(failure));
            }
            Some(failure) if failure.kind == ErrorKind::MissingKey => {
                state.next_allowed_ms = now + 60_000;
                state.last_error = Some(quote_message(failure));
            }
            Some(failure) => {
                let (low, high) = if failure.is_rate_limited() {
                    self.config.rate_limit_backoff
                } else {
                    self.config.failure_backoff
                };
                state.backoff_secs = (state.backoff_secs * 2.0).max(low).min(high);
                state.next_allowed_ms = now + (state.backoff_secs * 1_000.0) as i64;
                state.last_error = Some(quote_message(failure));
            }
            None => {
                state.backoff_secs = 0.0;
                state.next_allowed_ms = i64::MIN;
                // A symbol is only called bad when its neighbours answered; if nothing did,
                // the source is down.
                state.last_error =
                    (!source_answered).then(|| tr!("The provider returned no quote").to_owned());
            }
        }
        if !outcome.quotes.is_empty() {
            state.last_successful_quote_ms = Some(now);
        }

        for (key, request) in &planned.requests {
            // A tick may only take the state this round answers.
            self.polled_states.remove(key);
            if let Some(quote) = outcome.quotes.get(request.symbol.as_str()) {
                let mut quote =
                    self.with_stream_reference(planned.listing, key, quote.clone(), now);
                // Alpaca's snapshot and socket are concurrent. A snapshot sent
                // before the latest tick can still fill in today's volume and
                // reference, but its older trade must not move the price back.
                if source == DataSource::Alpaca
                    && !quote.trade_time_unknown
                    && !quote.previous_close_only
                    && !quote.delayed
                    && !quote.market_closed
                    && quote.extended.is_none()
                    && let Some(polled) = quote.timestamp_ms
                    && let Some(shown) = self.known.get(key)
                    && let Some((traded, price)) = newer_alpaca_trade(shown, polled, now)
                {
                    if session::local_day(polled) != session::local_day(traded) {
                        continue;
                    }
                    quote.price = price;
                    quote.timestamp_ms = Some(traded);
                }
                let mut row =
                    WatchlistQuote::from_source((request.symbol.as_str(), source), &quote, now);
                // Only these ticker endpoints timestamp the answer and have a
                // corresponding trade stream. An untimed stock snapshot must stay untimed.
                if matches!(source, DataSource::Bitstamp | DataSource::KuCoin)
                    && quote.trade_time_unknown
                    && !quote.previous_close_only
                    && !quote.delayed
                {
                    row.timestamp_ms = self.traded_by(key, &quote);
                }
                updates.insert(key.clone(), row);
                if source.polls_beside_its_stream() {
                    self.polls.insert(key.clone(), (quote.clone(), now));
                }
                self.received.insert(key.clone(), now);
                self.unconfirmed.remove(key);
                self.rejected.remove(key);
                if source.ticks_lack_market_state() {
                    self.polled_states
                        .insert(key.clone(), (quote.market_closed, now));
                }
            } else if let Some(failure) = failed.get(request.symbol.as_str()) {
                updates.insert(
                    key.clone(),
                    match failure.kind {
                        ErrorKind::MissingKey => {
                            WatchlistQuote::unsupported(Some(quote_message(failure)))
                        }
                        _ => WatchlistQuote {
                            waiting_for_line: source == DataSource::Ibkr
                                && failure.is_rate_limited(),
                            ..self.fallback(key, Some(quote_message(failure)))
                        },
                    },
                );
            } else if source_answered && outcome.rejected.contains(request.symbol.as_str()) {
                self.rejected
                    .insert(key.clone(), now + self.config.rejected_retry_ms);
                updates.insert(
                    key.clone(),
                    WatchlistQuote {
                        freshness: Freshness::Unavailable,
                        note: Some(tr!("The provider doesn't know this market").to_owned()),
                        ..WatchlistQuote::default()
                    },
                );
            } else {
                updates.insert(
                    key.clone(),
                    // The account can run out of lines halfway through a batch. A market the
                    // provider merely has no price for is not waiting for one.
                    WatchlistQuote {
                        waiting_for_line: outcome.waiting.contains(request.symbol.as_str()),
                        ..self.fallback(key, Some(tr!("The provider returned no quote").to_owned()))
                    },
                );
            }
        }
        self.sources.insert(planned.listing, state);
        for (key, quote) in &updates {
            self.known.insert(key.clone(), quote.clone());
        }
        self.publish_batch(self.measured(updates, now));
    }

    /// A time by which `polled`'s price had traded, for an answer that does not give one: that of
    /// the same price already shown, else the poll before it where the price has moved since.
    fn traded_by(&self, key: &str, polled: &SourceQuote) -> Option<i64> {
        let shown = self
            .known
            .get(key)
            .filter(|shown| shown.last == Some(polled.price))
            .and_then(|shown| shown.timestamp_ms);
        shown.or_else(|| {
            let (before, _) = self.polls.get(key)?;
            before.timestamp_ms.filter(|_| before.price != polled.price)
        })
    }

    /// A tick set against the last poll of its market; `None` for one the poll already saw,
    /// which was queued while it ran and would roll the row back.
    fn since_poll(
        &self,
        source: DataSource,
        key: &str,
        mut tick: SourceQuote,
        now: i64,
    ) -> Option<SourceQuote> {
        let Some((poll, answered)) = self.polls.get(key) else {
            return Some(tick);
        };
        if let (Some(traded), Some(polled)) = (tick.timestamp_ms, poll.timestamp_ms)
            && traded < polled
        {
            return None;
        }
        if source.ticks_are_bare_trades() && now - answered <= self.config.stream_reference_ms {
            tick.previous_day_price = poll.previous_day_price;
            tick.volume_24h = poll.volume_24h;
            tick.volume_kind = poll.volume_kind;
            // A trade is no word on the extended hours: keep the poll's price for them, or the
            // row would drop the price it was showing after hours — but only while it still
            // holds. The first regular trade of a new session must drop yesterday's, or the row
            // would keep showing yesterday's close as its own after the open.
            tick.extended = poll.extended.filter(|extended| extended.holds_at(now));
        }
        Some(tick)
    }

    /// `quote` of a streamed market with the price a day ago its last tick gave, when REST gives
    /// none and that tick is recent enough to still say what a day ago was.
    fn with_stream_reference(
        &self,
        listing: Listing,
        key: &str,
        quote: SourceQuote,
        now: i64,
    ) -> SourceQuote {
        if quote.previous_day_price.is_some()
            || self.supply(listing) != Supply::Streamed
            // Its ticks only repeat what its polls read, and may be a day older.
            || listing.source.polls_beside_its_stream()
        {
            return quote;
        }
        let reference = self
            .stream_references
            .get(key)
            .filter(|(_, taken)| now - taken <= self.config.stream_reference_ms)
            .map(|(price, _)| *price);
        SourceQuote {
            previous_day_price: reference,
            ..quote
        }
    }

    /// The last known price, marked stale; or an unavailable quote if there never was one.
    fn fallback(&self, key: &str, note: Option<String>) -> WatchlistQuote {
        match self.known.get(key) {
            Some(last) if last.last.is_some() => last.with_freshness(Freshness::Stale),
            _ => WatchlistQuote {
                freshness: Freshness::Unavailable,
                note,
                ..WatchlistQuote::default()
            },
        }
    }

    fn publish_batch(&self, updates: HashMap<String, WatchlistQuote>) {
        self.book
            .apply_for(updates, |key| !self.status_only.contains(key));
    }

    fn publish(&mut self, key: &str, quote: WatchlistQuote) {
        self.known.insert(key.to_owned(), quote.clone());
        self.publish_batch(HashMap::from([(key.to_owned(), quote)]));
    }

    /// Downgrades prices whose window has passed since they were stamped.
    pub fn age_quotes(&mut self, now: i64) {
        let mut updates = HashMap::new();
        for (key, quote) in &self.known {
            if !quote.freshness.is_current() {
                continue;
            }
            let (Some(confirmed), Some(source)) = (self.received.get(key), self.source_of(key))
            else {
                continue;
            };
            let confirmed = confirmed_ms(source, quote.timestamp_ms, *confirmed);
            let symbol = key.split_once(':').map_or("", |(_, symbol)| symbol);
            if evaluate_freshness((symbol, source), confirmed, now) == Freshness::Stale {
                updates.insert(key.clone(), quote.with_freshness(Freshness::Stale));
            }
        }
        if updates.is_empty() {
            return;
        }
        for (key, quote) in &updates {
            self.known.insert(key.clone(), quote.clone());
        }
        self.publish_batch(self.measured(updates, now));
    }

    /// The source behind an instrument key (`SLUG:SYMBOL`).
    fn source_of(&self, key: &str) -> Option<DataSource> {
        let slug = key.split(':').next()?;
        DataSource::ALL
            .into_iter()
            .find(|source| source.watchlist_slug() == slug)
    }

    // MARK: Ticks

    /// Publishes the latest tick of each product; the coordinator drains its channel on a
    /// short interval, so a busy feed becomes a few updates a second.
    pub fn receive_ticks(&mut self, ticks: Vec<StreamTick>, now: i64) {
        let mut latest: HashMap<String, WatchlistQuote> = HashMap::new();
        let mut heard: HashSet<Listing> = HashSet::new();
        for tick in ticks {
            let Some((key, listing)) =
                self.stream_products.get(&tick.source).and_then(|products| {
                    products.get(&VenueSymbol::new(tick.source, &tick.product_id))
                })
            else {
                continue;
            };
            let Some(mut quote) = self.since_poll(tick.source, key, tick.quote, now) else {
                continue;
            };
            if tick.source == DataSource::Alpaca
                && let Some(at) = quote.timestamp_ms
                && let Some(shown) = latest.get(key).or_else(|| self.known.get(key))
                && newer_alpaca_trade(shown, at, now).is_some()
            {
                continue;
            }
            if tick.source.ticks_lack_market_state() {
                // Until a recent poll says how the market stands, a tick is not shown: a price
                // taken for an open market's may fill a paper order.
                let Some((shut, _)) = self
                    .polled_states
                    .get(key)
                    .filter(|(_, at)| now - at <= self.config.stream_refresh_ms)
                else {
                    continue;
                };
                quote.market_closed = *shut;
            }
            if let Some(reference) = quote.previous_day_price {
                self.stream_references.insert(key.clone(), (reference, now));
            }
            // The final price can equal the old price after a spike. In
            // that case the book publishes no change at all.
            let trade = WatchlistQuote::from_source((&tick.product_id, tick.source), &quote, now);
            self.book.alerts().send(key, &trade);
            latest.insert(key.clone(), trade);
            heard.insert(*listing);
        }
        if latest.is_empty() {
            return;
        }
        for (key, quote) in &latest {
            // A tick is an answer of now, and may be the only one: a market its socket keeps
            // fresh is not polled.
            self.unconfirmed.remove(key);
            self.received.insert(key.clone(), now);
            self.known.insert(key.clone(), quote.clone());
        }
        for listing in heard {
            // Polls say how a source polled beside its socket fares: a tick is no answer to
            // them, and ends no backoff.
            if listing.source.polls_beside_its_stream() {
                continue;
            }
            let state = self.sources.entry(listing).or_default();
            state.last_successful_quote_ms = Some(now);
            state.last_error = None;
            state.next_allowed_ms = i64::MIN;
        }
        self.publish_batch(self.measured(latest, now));
    }
}

/// Compare actual trade times, never the time a snapshot was received. A
/// missing trade clock or stale feed cannot supply a replacement price.
fn newer_alpaca_trade(shown: &WatchlistQuote, at: i64, now: i64) -> Option<(i64, f64)> {
    let traded = shown.timestamp_ms?;
    (traded > at && shown.extended.is_none() && shown.verified_live(DataSource::Alpaca, now))
        .then_some((traded, shown.last?))
}

/// A stable order for listings: by source, a spot market before its perpetuals.
fn listing_order(listing: Listing) -> (u8, bool) {
    (
        source_order(listing.source),
        listing.market == Market::Perpetual,
    )
}

/// A stable order for sources, so rounds are deterministic.
fn source_order(source: DataSource) -> u8 {
    DataSource::ALL
        .iter()
        .position(|candidate| *candidate == source)
        .unwrap_or(usize::MAX) as u8
}

// MARK: Fetching

/// The most requests one source may spend in a round looking for the symbols a provider
/// refuses: enough for several delisted markets in a full batch, far below one request per
/// symbol. What it cannot isolate is reported as failed, not retried.
const ISOLATION_BUDGET: usize = 64;

/// Fetches a batch in provider-sized pages. When the provider rejects a page outright,
/// halves it until the bad symbols are found, so one delisted market does not blank the
/// list. A rate limit or an account failure stops the round's remaining requests.
pub fn fetch(provider: &dyn QuoteProvider, listing: Listing, requests: &[QuoteRequest]) -> Outcome {
    let mut budget = ISOLATION_BUDGET;
    let mut merged = Outcome::default();
    let mut stopped: Option<ProviderError> = None;
    for page in requests.chunks(provider.batch_size(listing).max(1)) {
        if let Some(failure) = &stopped {
            merged.absorb(Outcome::failing(symbols(page), failure.clone()));
            continue;
        }
        let part = fetch_page(provider, listing, page, &mut budget);
        stopped = stop_reason(listing, page.len(), &part).cloned();
        merged.absorb(part);
    }
    merged
}

/// A rate limit always holds. For other errors, a partial answer or another venue's
/// failure (such as a formula leg) says nothing about the remaining markets.
fn stop_reason(listing: Listing, asked: usize, outcome: &Outcome) -> Option<&ProviderError> {
    let failure = outcome.worst_failure()?;
    if failure.is_rate_limited() {
        return Some(failure);
    }
    if failure.venue != listing || failure.via.is_some() || !failure.stops_quote_round() {
        return None;
    }
    let mut failed = 0;
    for (symbols, error) in &outcome.failed {
        if error != failure {
            return None;
        }
        failed += symbols.len();
    }
    (failed == asked).then_some(failure)
}

fn symbols(requests: &[QuoteRequest]) -> Vec<String> {
    requests
        .iter()
        .map(|request| request.symbol.as_str().to_owned())
        .collect()
}

/// One page: asks the provider; on a rejection, isolates the refused symbols.
fn fetch_page(
    provider: &dyn QuoteProvider,
    listing: Listing,
    requests: &[QuoteRequest],
    budget: &mut usize,
) -> Outcome {
    let outcome = bisect(provider, listing, requests, budget);
    // Every symbol of a page refused one by one is the page's fault, not theirs: a request
    // the provider will not take (a revoked key, a region, a changed endpoint) must back
    // the source off, not mark a whole library as unknown markets. Refusals that are the
    // provider's own word (`Outcome::complete`) stand.
    if requests.len() > 1
        && !outcome.complete
        && outcome.quotes.is_empty()
        && outcome.failed.is_empty()
        && outcome.rejected.len() == requests.len()
    {
        return Outcome::failing(
            symbols(requests),
            ProviderError::new(listing, ErrorKind::Unisolated),
        );
    }
    outcome
}

fn bisect(
    provider: &dyn QuoteProvider,
    listing: Listing,
    requests: &[QuoteRequest],
    budget: &mut usize,
) -> Outcome {
    match provider.quotes(listing, requests) {
        Ok(outcome) => outcome,
        Err(failure) if failure.kind.scope() == Scope::Symbol => {
            if requests.len() <= 1 {
                return Outcome {
                    rejected: requests
                        .iter()
                        .map(|request| request.symbol.as_str().to_owned())
                        .collect(),
                    ..Outcome::default()
                };
            }
            if *budget < 2 {
                return Outcome::failing(
                    symbols(requests),
                    ProviderError::new(listing, ErrorKind::Unisolated),
                );
            }
            *budget -= 2;
            let (first, second) = requests.split_at(requests.len() / 2);
            let mut merged = bisect(provider, listing, first, budget);
            if let Some(failure) = stop_reason(listing, first.len(), &merged) {
                merged.absorb(Outcome::failing(symbols(second), failure.clone()));
            } else {
                merged.absorb(bisect(provider, listing, second, budget));
            }
            merged
        }
        Err(failure) => Outcome::failing(symbols(requests), failure),
    }
}

/// Skip a superseded batch both before a queued job runs and when its reply arrives. The engine lock
/// is not held across the requests.
pub fn fetch_claimed(
    engine: &Mutex<Engine>,
    provider: &dyn QuoteProvider,
    mut planned: Planned,
    now: &dyn Fn() -> i64,
) {
    if !lock(engine).begin_claimed(&mut planned) {
        return;
    }
    let requests: Vec<QuoteRequest> = planned
        .requests
        .iter()
        .map(|(_, request)| request.clone())
        .collect();
    // Preserve the worker lane and release the claim even when an adapter is interrupted.
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        fetch(provider, planned.listing, &requests)
    }))
    .unwrap_or_else(|_| {
        Outcome::failing(
            symbols(&requests),
            ProviderError::interrupted(planned.listing),
        )
    });
    lock(engine).apply_claimed(planned, &outcome, now());
}

/// One full round against a shared engine: look up missing DEX networks, plan, fetch every
/// due source in parallel, apply. The engine lock is never held across network calls.
#[cfg(test)]
pub fn poll(engine: &Mutex<Engine>, provider: &dyn QuoteProvider, now: &dyn Fn() -> i64) {
    let asked_at = now();
    let missing = lock(engine).claim_chains(asked_at);
    for instrument in missing {
        look_up_chain(engine, provider, &instrument, asked_at);
    }

    fetch_round(engine, provider, now);
}

/// The prices of every source that is due, fetched in parallel and applied.
#[cfg(test)]
fn fetch_round(engine: &Mutex<Engine>, provider: &dyn QuoteProvider, now: &dyn Fn() -> i64) {
    let plan = lock(engine).claim_quotes(now());
    if plan.is_empty() {
        return;
    }
    let outcomes: Vec<Outcome> = std::thread::scope(|scope| {
        let handles: Vec<_> = plan
            .iter()
            .map(|planned| {
                let requests: Vec<QuoteRequest> = planned
                    .requests
                    .iter()
                    .map(|(_, request)| request.clone())
                    .collect();
                scope.spawn(move || fetch(provider, planned.listing, &requests))
            })
            .collect();
        handles
            .into_iter()
            .zip(&plan)
            .map(|(handle, planned)| {
                handle.join().unwrap_or_else(|_| {
                    Outcome::failing(
                        planned
                            .requests
                            .iter()
                            .map(|(_, request)| request.symbol.as_str().to_owned())
                            .collect(),
                        ProviderError::interrupted(planned.listing),
                    )
                })
            })
            .collect()
    });

    let received_at = now();
    let mut guard = lock(engine);
    for (planned, outcome) in plan.into_iter().zip(&outcomes) {
        guard.apply_claimed(planned, outcome, received_at);
    }
}

/// The pair's network may still be queued after the user has hidden the row.
/// Like a quote poll, recheck demand and the reservation before doing any I/O.
pub fn look_up_chain(
    engine: &Mutex<Engine>,
    provider: &dyn QuoteProvider,
    instrument: &InstrumentId,
    asked_at: i64,
) {
    {
        let key = instrument.key();
        let mut guard = lock(engine);
        if guard.chain_pending.get(&key) != Some(&asked_at) {
            return;
        }
        if !guard.is_wanted(&key, None) {
            guard.chain_pending.remove(&key);
            return;
        }
    }
    let chain = provider.resolve_chain(instrument.source, &instrument.symbol);
    lock(engine).set_chain(instrument, chain, asked_at);
}

/// One look-up of a market's previous daily close, as the coordinator runs it on the source's own
/// lane: the candles are read with no lock held, so a slow endpoint holds nothing else back. A
/// look-up that fails is recorded as none and asked again after `Config::reference_retry_ms`.
pub fn look_up_reference(
    engine: &Mutex<Engine>,
    provider: &dyn QuoteProvider,
    instrument: &InstrumentId,
    asked_at: i64,
) {
    {
        let key = instrument.key();
        let mut guard = lock(engine);
        if guard.reference_pending.get(&key) != Some(&asked_at) {
            return;
        }
        if guard.daily_change != DailyChange::PreviousClose || !guard.is_wanted(&key, None) {
            guard.reference_pending.remove(&key);
            return;
        }
    }
    let price = provider.day_reference(instrument, asked_at).ok().flatten();
    lock(engine).set_reference(instrument, price, asked_at);
}

#[cfg(test)]
mod tests {
    use super::super::provider::LiveProvider;
    use super::*;
    use crate::model::watchlist::quote::{ChangeBasis, Freshness};
    use local_charts_market::ports::fakes::Rig;
    use local_charts_market::ports::http;
    use local_charts_market::venues::Venues;
    use local_charts_market_core::calendar::parse_iso8601;
    use local_charts_market_core::market::quote::{ExtendedQuote, ExtendedSession};
    use std::sync::Arc;

    /// Answers from a table and records every call. What a source can do, and how many markets
    /// its calls carry, are those of the real venues built on fake ports.
    struct FakeProvider {
        venues: Venues,
        prices: Mutex<HashMap<String, f64>>,
        reject: Mutex<HashSet<String>>,
        failure: Mutex<Option<ProviderError>>,
        /// A request holding any of these symbols fails as a page, not as a symbol.
        page_fails: Mutex<HashSet<String>>,
        /// These symbols fail while their page's others answer, as a formula's do.
        symbol_fails: Mutex<HashSet<String>>,
        /// Every request is refused as if it named an unknown symbol.
        reject_all: Mutex<bool>,
        /// From this many requests on, the provider answers with a rate limit.
        limit_after: Mutex<Option<usize>>,
        calls: Mutex<Vec<(DataSource, Vec<String>)>>,
        chains: Mutex<HashMap<String, String>>,
        /// Answers carry no price a day ago, as Kraken's REST ticker does not.
        without_reference: Mutex<bool>,
        /// How many markets one call carries; the real venue's own when not set.
        batch: Mutex<Option<usize>>,
        /// The time a price is of, for a provider whose answers say (a kept reading's).
        stamps: Mutex<HashMap<String, i64>>,
        /// The previous UTC day's close of each market that has one.
        references: Mutex<HashMap<String, f64>>,
        /// The markets asked for a reference, in order.
        reference_calls: Mutex<Vec<String>>,
        /// The markets the provider had no market data line for.
        waiting: Mutex<HashSet<String>>,
    }

    impl FakeProvider {
        fn new() -> Self {
            Self::over(&Rig::new())
        }

        /// A provider whose venues run on `rig`: what the rig holds (Alpaca's keys, for one)
        /// decides how each source is priced, and may change under it afterwards.
        fn over(rig: &Rig) -> Self {
            Self {
                venues: Venues::new(&rig.context()),
                prices: Mutex::default(),
                reject: Mutex::default(),
                failure: Mutex::default(),
                page_fails: Mutex::default(),
                symbol_fails: Mutex::default(),
                reject_all: Mutex::default(),
                limit_after: Mutex::default(),
                calls: Mutex::default(),
                chains: Mutex::default(),
                without_reference: Mutex::default(),
                batch: Mutex::default(),
                stamps: Mutex::default(),
                references: Mutex::default(),
                reference_calls: Mutex::default(),
                waiting: Mutex::default(),
            }
        }

        fn price(&self, symbol: &str, price: f64) {
            self.prices.lock().unwrap().insert(symbol.to_owned(), price);
        }
        /// The price of `symbol` is the market's of `time_ms`, whenever it is asked for.
        fn stamp(&self, symbol: &str, time_ms: i64) {
            self.stamps
                .lock()
                .unwrap()
                .insert(symbol.to_owned(), time_ms);
        }
        fn calls(&self) -> Vec<(DataSource, Vec<String>)> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl QuoteProvider for FakeProvider {
        fn supply(&self, listing: Listing) -> Supply {
            Supply::of(self.venues.venue(listing.source), listing.market)
        }

        fn named_only(&self, source: DataSource) -> bool {
            self.venues
                .venue(source)
                .quote_stream()
                .is_some_and(|stream| stream.named_only())
        }

        fn quotes(
            &self,
            listing: Listing,
            requests: &[QuoteRequest],
        ) -> Result<Outcome, ProviderError> {
            let mut symbols: Vec<String> = requests
                .iter()
                .map(|r| r.symbol.as_str().to_owned())
                .collect();
            symbols.sort();
            let made = {
                let mut calls = self.calls.lock().unwrap();
                calls.push((listing.source, symbols));
                calls.len()
            };
            if let Some(failure) = self.failure.lock().unwrap().clone() {
                return Err(failure);
            }
            if self
                .limit_after
                .lock()
                .unwrap()
                .is_some_and(|after| made > after)
            {
                return Err(ProviderError::new(listing, ErrorKind::RateLimited));
            }
            if self
                .page_fails
                .lock()
                .unwrap()
                .iter()
                .any(|symbol| requests.iter().any(|r| r.symbol.as_str() == symbol))
            {
                return Err(ProviderError::refused(listing, "page failed"));
            }
            if *self.reject_all.lock().unwrap() {
                return Err(ProviderError::new(listing, ErrorKind::UnknownSymbol));
            }
            let rejects = self.reject.lock().unwrap();
            if requests.iter().any(|r| rejects.contains(r.symbol.as_str())) {
                return Err(ProviderError::new(listing, ErrorKind::UnknownSymbol));
            }
            let prices = self.prices.lock().unwrap();
            let failing: Vec<String> = requests
                .iter()
                .map(|r| r.symbol.as_str().to_owned())
                .filter(|symbol| self.symbol_fails.lock().unwrap().contains(symbol))
                .collect();
            let mut outcome = Outcome::from_quotes(
                requests
                    .iter()
                    .filter_map(|r| {
                        prices.get(r.symbol.as_str()).map(|price| {
                            (
                                r.symbol.as_str().to_owned(),
                                SourceQuote {
                                    price: *price,
                                    previous_day_price: (!*self.without_reference.lock().unwrap())
                                        .then_some(*price / 2.0),
                                    timestamp_ms: self
                                        .stamps
                                        .lock()
                                        .unwrap()
                                        .get(r.symbol.as_str())
                                        .copied(),
                                    ..SourceQuote::default()
                                },
                            )
                        })
                    })
                    .collect(),
            );
            if !failing.is_empty() {
                outcome.quotes.retain(|symbol, _| !failing.contains(symbol));
                outcome
                    .failed
                    .push((failing, ProviderError::refused(listing, "no answer")));
            }
            outcome.waiting = self.waiting.lock().unwrap().clone();
            Ok(outcome)
        }

        fn batch_size(&self, listing: Listing) -> usize {
            self.batch.lock().unwrap().unwrap_or_else(|| {
                self.venues
                    .venue(listing.source)
                    .quotes()
                    .map_or(0, |venue| venue.batch_size(listing.market))
            })
        }

        fn resolve_chain(&self, _: DataSource, address: &str) -> Option<String> {
            self.chains.lock().unwrap().get(address).cloned()
        }

        fn day_reference(
            &self,
            instrument: &InstrumentId,
            _: i64,
        ) -> Result<Option<f64>, ProviderError> {
            self.reference_calls
                .lock()
                .unwrap()
                .push(instrument.symbol.clone());
            Ok(self
                .references
                .lock()
                .unwrap()
                .get(&instrument.symbol)
                .copied())
        }
    }

    fn tick(product_id: &str, price: f64, open_24h: Option<f64>) -> StreamTick {
        StreamTick {
            source: DataSource::Coinbase,
            product_id: product_id.to_owned(),
            quote: SourceQuote {
                price,
                previous_day_price: open_24h,
                ..SourceQuote::default()
            },
        }
    }

    fn id(source: DataSource, symbol: &str) -> InstrumentId {
        InstrumentId::new(source, symbol)
    }

    fn setup() -> (Arc<Mutex<Engine>>, WatchlistQuoteBook, Arc<FakeProvider>) {
        let book = WatchlistQuoteBook::default();
        let provider = Arc::new(FakeProvider::new());
        let engine = Arc::new(Mutex::new(Engine::new(
            book.clone(),
            Config::default(),
            provider.as_ref(),
        )));
        (engine, book, provider)
    }

    #[test]
    fn bottom_bar_ticks_are_silent_until_another_consumer_needs_the_price() {
        let (engine, book, _) = setup();
        let mut engine = lock(&engine);
        let instrument = id(DataSource::Binance, "BTCUSDT");
        let key = instrument.key();
        engine.update_status(1, vec![instrument.clone()], T0);
        let before = book.repaint_revision();
        let quote = |price| WatchlistQuote {
            last: Some(price),
            ..Default::default()
        };
        engine.publish(&key, quote(51.));
        assert_eq!(book.get(&instrument).unwrap().last, Some(51.));
        assert_eq!(book.repaint_revision(), before);
        assert!(!engine.lease_aging(T0 + SIDEBAR_LEASE_MS / 2 + 1));
        engine.update_leased(2, vec![instrument.clone()], true, T0);
        assert_eq!(engine.wanted().len(), 1);
        engine.publish(&key, quote(52.));
        assert!(book.repaint_revision() > before);
        engine.release(2, T0);
        let shared = book.repaint_revision();
        engine.publish(&key, quote(53.));
        assert_eq!(book.repaint_revision(), shared);
        assert!(engine.expire_leases(T0 + SIDEBAR_LEASE_MS + 1));
        assert!(engine.wanted().is_empty());
    }

    /// Like [`setup`], with Alpaca's keys saved: its socket is then usable, and the watchlist
    /// streams only the row each sidebar has selected.
    fn keyed_setup() -> (Arc<Mutex<Engine>>, WatchlistQuoteBook, Arc<FakeProvider>) {
        let rig = Rig::new();
        rig.credentials.save_alpaca("key-id", "secret");
        let book = WatchlistQuoteBook::default();
        let provider = Arc::new(FakeProvider::over(&rig));
        let engine = Arc::new(Mutex::new(Engine::new(
            book.clone(),
            Config::default(),
            provider.as_ref(),
        )));
        (engine, book, provider)
    }

    fn round(engine: &Mutex<Engine>, provider: &FakeProvider, now: i64) {
        poll(engine, provider, &|| now);
    }

    fn last(book: &WatchlistQuoteBook, instrument: &InstrumentId) -> Option<f64> {
        book.get(instrument).and_then(|quote| quote.last)
    }

    const T0: i64 = 1_700_000_000_000;

    #[test]
    fn formulas_are_asked_outside_the_round_and_fail_alone() {
        let (engine, book, provider) = setup();
        let fine = id(DataSource::Formula, "BINANCE:ETHUSDT/BINANCE:BTCUSDT");
        let broken = id(DataSource::Formula, "OANDA:EUR_USD*2");
        let slow = id(DataSource::Formula, "KRAKEN:BTC/USD/2");
        provider.price(&fine.symbol, 0.5);
        provider.price(&slow.symbol, 9.0);
        provider
            .symbol_fails
            .lock()
            .unwrap()
            .insert(broken.symbol.clone());
        provider.price("BTCUSDT", 100.0);
        let plain = id(DataSource::Binance, "BTCUSDT");
        let all = vec![plain.clone(), fine.clone(), broken.clone(), slow.clone()];
        lock(&engine).update(1, all, true, T0);

        // The round that everything else waits on asks for no formula.
        round(&engine, &provider, T0);
        assert_eq!(provider.calls().len(), 1);

        let batches = lock(&engine).claim_formulas(T0);
        assert_eq!(batches.len(), 2, "the paced one apart: {batches:?}");
        assert!(lock(&engine).claim_formulas(T0).is_empty(), "already out");
        for planned in batches {
            fetch_claimed(&engine, provider.as_ref(), planned, &|| T0);
        }
        assert_eq!(last(&book, &fine), Some(0.5));
        assert_eq!(last(&book, &slow), Some(9.0));

        // The good ones keep their pace while the failing one waits longer each time.
        let mut asked = Vec::new();
        for turn in 1..=8 {
            let now = T0 + turn * 10_000;
            lock(&engine).update(1, vec![fine.clone(), broken.clone()], true, now);
            let batches = lock(&engine).claim_formulas(now);
            for planned in batches {
                asked.extend(
                    planned
                        .requests
                        .iter()
                        .map(|(_, r)| r.symbol.as_str().to_owned()),
                );
                fetch_claimed(&engine, provider.as_ref(), planned, &|| now);
            }
        }
        let times = |symbol: &str| asked.iter().filter(|asked| *asked == symbol).count();
        assert_eq!(times(&fine.symbol), 8);
        assert!(times(&broken.symbol) < 5, "{}", times(&broken.symbol));
    }

    #[test]
    fn one_batched_request_per_source_merging_every_window_and_list() {
        let (engine, book, provider) = setup();
        provider.price("BTCUSDT", 100.0);
        provider.price("ETHUSDT", 50.0);
        provider.price("bitcoin", 7.0);
        let btc = id(DataSource::Binance, "BTCUSDT");
        let eth = id(DataSource::Binance, "ETHUSDT");
        let gecko = id(DataSource::CoinGecko, "bitcoin");
        // Two windows both show BTC; one also shows ETH and a CoinGecko coin.
        lock(&engine).update(1, vec![btc.clone(), eth.clone()], true, T0);
        lock(&engine).update(
            2,
            vec![id(DataSource::Binance, "btcusdt"), gecko.clone()],
            true,
            T0,
        );

        round(&engine, &provider, T0);
        // Sources are fetched in parallel, so the order they reach the provider is not fixed.
        let mut calls = provider.calls();
        calls.sort_by_key(|(source, _)| source_order(*source));
        assert_eq!(calls.len(), 2, "one request per source: {calls:?}");
        assert_eq!(
            calls[0],
            (
                DataSource::Binance,
                vec!["BTCUSDT".into(), "ETHUSDT".into()]
            )
        );
        assert_eq!(calls[1], (DataSource::CoinGecko, vec!["bitcoin".into()]));
        assert_eq!(last(&book, &btc), Some(100.0));
        assert_eq!(last(&book, &gecko), Some(7.0));
        assert_eq!(lock(&engine).subscriber_count(&btc), 2);
        let quote = book.get(&btc).unwrap();
        assert_eq!(quote.freshness, Freshness::Live);
        assert_eq!(
            quote.change_percent,
            Some(100.0),
            "price/previous-1 with previous = price/2"
        );
    }

    /// The real venues on the fake ports, asked as the engine's provider.
    struct Venue(Rig);

    impl Venue {
        fn answering(fragment: &str, body: &str) -> Self {
            let rig = Rig::new();
            rig.http.on(fragment, body);
            Self(rig)
        }

        fn failing(fragment: &str, error: http::Error) -> Self {
            let rig = Rig::new();
            rig.http.fail(fragment, error);
            Self(rig)
        }

        /// One round of the engine against the venues.
        fn round(&self, engine: &Mutex<Engine>, now: i64) {
            let venues = Venues::new(&self.0.context());
            poll(engine, &LiveProvider::over(&venues, |_, _| {}), &|| now);
        }
    }

    const FUTURES_LIST: &str = "/ticker/24hr";

    #[test]
    fn a_delisted_perpetual_asked_by_name_is_unknown_and_does_not_back_its_market_off() {
        let (engine, book, _) = setup();
        let gone = id(DataSource::Binance, "OMGUSDT.P");
        lock(&engine).update(1, vec![gone.clone()], true, T0);
        // What the futures API answers, with HTTP 200, for a contract that has settled.
        Venue::answering(FUTURES_LIST, "{}").round(&engine, T0);
        assert_eq!(book.get(&gone).unwrap().freshness, Freshness::Unavailable);
        assert_eq!(lock(&engine).provider_health()[0].last_error, None);
    }

    #[test]
    fn perpetuals_the_whole_list_lacks_are_unknown_even_when_none_asked_is_listed() {
        let (engine, book, _) = setup();
        let gone = [
            id(DataSource::Binance, "OMGUSDT.P"),
            id(DataSource::Binance, "WAVESUSDT.P"),
        ];
        lock(&engine).update(1, gone.to_vec(), true, T0);

        Venue::answering(FUTURES_LIST, r#"[{"symbol":"BTCUSDT","lastPrice":"1"}]"#)
            .round(&engine, T0);

        for instrument in &gone {
            let quote = book.get(instrument).unwrap();
            assert_eq!(quote.freshness, Freshness::Unavailable);
            assert_eq!(
                quote.note.as_deref(),
                Some("The provider doesn't know this market")
            );
        }
        assert_eq!(lock(&engine).provider_health()[0].last_error, None);
    }

    #[test]
    fn an_empty_futures_list_is_a_failure_and_names_no_market_unknown() {
        let (engine, book, _) = setup();
        let held = [
            id(DataSource::Binance, "BTCUSDT.P"),
            id(DataSource::Binance, "ETHUSDT.P"),
        ];
        lock(&engine).update(1, held.to_vec(), true, T0);

        Venue::answering(FUTURES_LIST, "[]").round(&engine, T0);

        assert_eq!(
            lock(&engine).provider_health()[0].last_error.as_deref(),
            Some("Binance perp sent an answer Local Charts could not read")
        );
        assert_ne!(
            book.get(&held[0]).and_then(|quote| quote.note).as_deref(),
            Some("The provider doesn't know this market")
        );
    }

    #[test]
    fn a_perpetual_refused_by_name_is_unknown_and_does_not_back_its_market_off() {
        let (engine, book, _) = setup();
        let gone = id(DataSource::Binance, "GONEUSDT.P");
        lock(&engine).update(1, vec![gone.clone()], true, T0);
        Venue::failing(FUTURES_LIST, http::Error::Status(400)).round(&engine, T0);
        assert_eq!(book.get(&gone).unwrap().freshness, Freshness::Unavailable);
        assert_eq!(lock(&engine).provider_health()[0].last_error, None);
    }

    #[test]
    fn a_perpetual_missing_from_the_complete_list_is_unknown_even_when_asked_alone() {
        let (engine, book, _) = setup();
        let gone = id(DataSource::Binance, "GONEUSDT.P");
        lock(&engine).update(1, vec![gone.clone()], true, T0);
        Venue::answering(FUTURES_LIST, r#"[{"symbol":"BTCUSDT","lastPrice":"1"}]"#)
            .round(&engine, T0);
        assert_eq!(book.get(&gone).unwrap().freshness, Freshness::Unavailable);
        assert_eq!(lock(&engine).provider_health()[0].last_error, None);
    }

    #[test]
    fn a_perpetual_is_asked_for_apart_from_spot_and_fails_alone() {
        let book = WatchlistQuoteBook::default();
        let config = Config {
            failure_backoff: (600.0, 600.0),
            ..Config::default()
        };
        let provider = Arc::new(FakeProvider::new());
        let engine = Arc::new(Mutex::new(Engine::new(
            book.clone(),
            config,
            provider.as_ref(),
        )));
        provider.price("BTCUSDT", 100.0);
        provider.price("BTCUSDT.P", 101.0);
        provider
            .page_fails
            .lock()
            .unwrap()
            .insert("BTCUSDT.P".to_owned());
        let spot = id(DataSource::Binance, "BTCUSDT");
        let perp = id(DataSource::Binance, "BTCUSDT.P");
        lock(&engine).update(1, vec![spot.clone(), perp.clone()], true, T0);

        round(&engine, &provider, T0);
        let mut calls = provider.calls();
        calls.sort_by_key(|(_, symbols)| symbols.clone());
        assert_eq!(
            calls,
            [
                (DataSource::Binance, vec!["BTCUSDT".into()]),
                (DataSource::Binance, vec!["BTCUSDT.P".into()]),
            ]
        );
        assert_eq!(last(&book, &spot), Some(100.0));
        assert_eq!(last(&book, &perp), None);

        // Health is per listing, so the failing API is named and spot reads as healthy.
        let health: Vec<(Market, bool)> = lock(&engine)
            .provider_health()
            .into_iter()
            .map(|health| (health.market, health.last_error.is_some()))
            .collect();
        assert_eq!(health, [(Market::Spot, false), (Market::Perpetual, true)]);

        // Only the perpetual's API backs off: spot is asked again at its own interval.
        let again = T0 + refresh_interval_secs(DataSource::Binance) as i64 * 1_000;
        let planned = lock(&engine).plan(again);
        let listings: Vec<Listing> = planned.iter().map(|planned| planned.listing).collect();
        assert_eq!(listings, [Listing::from(DataSource::Binance)]);
    }

    #[test]
    fn nothing_is_requested_while_no_sidebar_is_visible() {
        let (engine, book, provider) = setup();
        provider.price("BTCUSDT", 100.0);
        let btc = id(DataSource::Binance, "BTCUSDT");
        lock(&engine).update(1, vec![btc.clone()], false, T0);
        round(&engine, &provider, T0);
        assert!(provider.calls().is_empty());
        assert!(!lock(&engine).has_subscriptions());

        // Becoming visible starts polling; hiding again keeps the last prices in the book.
        lock(&engine).update(1, vec![btc.clone()], true, T0);
        round(&engine, &provider, T0);
        assert_eq!(provider.calls().len(), 1);
        lock(&engine).update(1, vec![btc.clone()], false, T0 + 1_000);
        round(&engine, &provider, T0 + 60_000);
        assert_eq!(provider.calls().len(), 1);
        assert_eq!(last(&book, &btc), Some(100.0));

        lock(&engine).release(1, T0 + 2_000);
        assert!(lock(&engine).wanted().is_empty());
    }

    #[test]
    fn a_price_from_before_a_pause_is_unconfirmed_until_the_provider_answers() {
        let (engine, _, provider) = setup();
        provider.price("BTCUSDT", 100.0);
        let btc = id(DataSource::Binance, "BTCUSDT");
        let ask = |on, at| lock(&engine).update(1, vec![btc.clone()], on, at);
        ask(true, T0);
        round(&engine, &provider, T0);
        assert!(lock(&engine).unconfirmed().is_empty());
        ask(false, T0 + 5_000);
        ask(true, T0 + 15_000);
        assert_eq!(lock(&engine).unconfirmed(), HashSet::from([btc.key()]));
        // The same price again is an answer too.
        round(&engine, &provider, T0 + 60_000);
        assert!(lock(&engine).unconfirmed().is_empty());
    }

    #[test]
    fn a_tick_confirms_the_price_of_a_market_only_its_socket_feeds() {
        let (engine, _, provider) = setup();
        let btc = id(DataSource::Coinbase, "BTC-USD");
        let ask = |on, at| lock(&engine).update(1, vec![btc.clone()], on, at);
        ask(true, T0);
        lock(&engine).receive_ticks(vec![tick("btc-usd", 105.0, Some(100.0))], T0 + 1_000);
        ask(false, T0 + 2_000);
        ask(true, T0 + 10_000);
        assert_eq!(lock(&engine).unconfirmed(), HashSet::from([btc.key()]));
        lock(&engine).receive_ticks(vec![tick("btc-usd", 106.0, Some(100.0))], T0 + 11_000);
        assert!(lock(&engine).unconfirmed().is_empty());
        assert!(provider.calls().is_empty());
    }

    #[test]
    fn a_sidebar_that_stops_drawing_lapses_and_wakes_when_it_draws_again() {
        let (engine, book, provider) = setup();
        provider.price("BTCUSDT", 100.0);
        let btc = id(DataSource::Binance, "BTCUSDT");
        lock(&engine).update_leased(1, vec![btc.clone()], true, T0);
        round(&engine, &provider, T0);
        assert_eq!(provider.calls().len(), 1);

        // Drawing every frame renews the lease however long it goes on.
        for step in 1..=10 {
            let at = T0 + step * 1_000;
            lock(&engine).update_leased(1, vec![btc.clone()], true, at);
            assert!(!lock(&engine).expire_leases(at));
        }
        assert!(lock(&engine).has_subscriptions());

        // Half way to lapsing the loop asks the UI to draw; a covered window will not.
        let last_draw = T0 + 10_000;
        assert!(!lock(&engine).lease_aging(last_draw + 1_000));
        assert!(lock(&engine).lease_aging(last_draw + SIDEBAR_LEASE_MS / 2 + 1));
        assert!(lock(&engine).expire_leases(last_draw + SIDEBAR_LEASE_MS + 1));
        assert!(!lock(&engine).has_subscriptions());
        assert!(!lock(&engine).lease_aging(last_draw + SIDEBAR_LEASE_MS + 2));
        let calls = provider.calls().len();
        round(&engine, &provider, last_draw + 60_000);
        assert_eq!(
            provider.calls().len(),
            calls,
            "a lapsed sidebar polls nothing"
        );
        assert_eq!(
            last(&book, &btc),
            Some(100.0),
            "its prices stay in the book"
        );

        // Drawing again wakes it.
        lock(&engine).update_leased(1, vec![btc.clone()], true, last_draw + 61_000);
        assert!(lock(&engine).has_subscriptions());
        round(&engine, &provider, last_draw + 61_000);
        assert_eq!(provider.calls().len(), calls + 1);
    }

    #[test]
    fn demand_that_is_not_leased_never_lapses() {
        let (engine, _book, _provider) = setup();
        let btc = id(DataSource::Binance, "BTCUSDT");
        lock(&engine).update(1, vec![btc], true, T0);
        assert!(!lock(&engine).expire_leases(T0 + 10 * SIDEBAR_LEASE_MS));
        assert!(lock(&engine).has_subscriptions());
    }

    #[test]
    fn each_source_refreshes_at_its_own_interval() {
        let (engine, _book, provider) = setup();
        provider.price("BTCUSDT", 1.0);
        provider.price("bitcoin", 1.0);
        lock(&engine).update(
            1,
            vec![
                id(DataSource::Binance, "BTCUSDT"),
                id(DataSource::CoinGecko, "bitcoin"),
            ],
            true,
            T0,
        );
        round(&engine, &provider, T0);
        assert_eq!(provider.calls().len(), 2);
        // 5 s later Binance is due again (5 s source), CoinGecko (30 s) is not.
        round(&engine, &provider, T0 + 5_000);
        let calls = provider.calls();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[2].0, DataSource::Binance);
        round(&engine, &provider, T0 + 30_000);
        assert!(
            provider
                .calls()
                .iter()
                .any(|(s, _)| *s == DataSource::CoinGecko)
        );
        assert_eq!(
            provider
                .calls()
                .iter()
                .filter(|(s, _)| *s == DataSource::CoinGecko)
                .count(),
            2
        );
    }

    #[test]
    fn a_market_added_between_rounds_is_asked_at_once_and_alone() {
        let (engine, book, provider) = setup();
        provider.price("bitcoin", 1.0);
        provider.price("ethereum", 2.0);
        let bitcoin = id(DataSource::CoinGecko, "bitcoin");
        let ethereum = id(DataSource::CoinGecko, "ethereum");
        lock(&engine).update(1, vec![bitcoin.clone()], true, T0);
        round(&engine, &provider, T0);
        lock(&engine).update(1, vec![bitcoin, ethereum.clone()], true, T0 + 5_000);
        round(&engine, &provider, T0 + 5_000);
        let calls = provider.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[1],
            (DataSource::CoinGecko, vec!["ethereum".to_owned()])
        );
        assert_eq!(last(&book, &ethereum), Some(2.0));
        // Once asked, it waits for the source's own round, which kept its time.
        round(&engine, &provider, T0 + 10_000);
        assert_eq!(provider.calls().len(), 2);
        round(&engine, &provider, T0 + 30_000);
        let calls = provider.calls();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[2].1.len(), 2);
    }

    #[test]
    fn a_market_added_while_its_source_backs_off_waits_for_it() {
        let (engine, _book, provider) = setup();
        provider.price("ethereum", 2.0);
        *provider.failure.lock().unwrap() = Some(ProviderError::new(
            DataSource::CoinGecko,
            ErrorKind::RateLimited,
        ));
        lock(&engine).update(1, vec![id(DataSource::CoinGecko, "bitcoin")], true, T0);
        round(&engine, &provider, T0);
        assert_eq!(provider.calls().len(), 1);
        *provider.failure.lock().unwrap() = None;
        lock(&engine).update(
            1,
            vec![
                id(DataSource::CoinGecko, "bitcoin"),
                id(DataSource::CoinGecko, "ethereum"),
            ],
            true,
            T0 + 1_000,
        );
        round(&engine, &provider, T0 + 1_000);
        assert_eq!(provider.calls().len(), 1);
    }

    /// `count` Binance markets `S000USDT`.., all priced, subscribed by window 1.
    fn many_binance(
        engine: &Arc<Mutex<Engine>>,
        provider: &FakeProvider,
        count: usize,
    ) -> Vec<InstrumentId> {
        let markets: Vec<InstrumentId> = (0..count)
            .map(|index| id(DataSource::Binance, &format!("S{index:03}USDT")))
            .collect();
        for market in &markets {
            provider.price(&market.symbol, 10.0);
        }
        lock(engine).update(1, markets.clone(), true, T0);
        markets
    }

    #[test]
    fn a_page_is_as_big_as_the_provider_says_a_call_carries() {
        let (engine, book, provider) = setup();
        *provider.batch.lock().unwrap() = Some(3);
        let markets = many_binance(&engine, &provider, 7);
        round(&engine, &provider, T0);
        let mut pages: Vec<usize> = provider
            .calls()
            .into_iter()
            .map(|(_, symbols)| symbols.len())
            .collect();
        pages.sort_unstable();
        assert_eq!(pages, [1, 3, 3]);
        assert!(
            markets
                .iter()
                .all(|market| last(&book, market) == Some(10.0))
        );
    }

    #[test]
    fn only_a_source_whose_markets_are_pools_has_networks_to_look_up() {
        let (engine, _, _) = setup();
        let pool = id(DataSource::DexScreener, "0xabc");
        let pairs = [
            id(DataSource::Binance, "BTCUSDT"),
            id(DataSource::Kraken, "XBT/USD"),
            pool.clone(),
        ];
        lock(&engine).update(1, pairs.to_vec(), true, T0);
        assert_eq!(lock(&engine).claim_chains(T0), [pool.clone()]);
        assert!(lock(&engine).claim_chains(T0 + 1_000).is_empty());
        let retried = T0 + REFERENCE_CLAIM_MS;
        assert_eq!(lock(&engine).claim_chains(retried), [pool.clone()]);
        lock(&engine).set_chain(&pool, None, T0);
        assert!(!lock(&engine).unresolved_chains.contains(&pool.key()));
        lock(&engine).set_chain(&pool, Some("ethereum".into()), retried);
        assert_eq!(lock(&engine).chains[&pool.key()], "ethereum");
        // Even an answer without a quote must expire with the hidden row.
        let hidden = retried + 10_000;
        lock(&engine).release(1, hidden);
        lock(&engine).expire_leases(hidden + Config::default().idle_grace_ms + 1);
        assert_eq!(lock(&engine).remembered_markets(), 0);
    }

    #[test]
    fn queued_lookups_and_formulas_recheck_demand_and_expire_without_a_price() {
        let (engine, book, provider) = previous_close();
        let pair = id(DataSource::DexScreener, "0xabc");
        let btc = id(DataSource::Binance, "BTCUSDT");
        let formula = id(DataSource::Formula, "BINANCE:ETHUSDT/BINANCE:BTCUSDT");
        let pending = {
            let mut guard = lock(&engine);
            guard.update(1, vec![pair.clone(), btc.clone(), formula], true, T0);
            assert_eq!(guard.claim_chains(T0), [pair.clone()]);
            assert!(guard.claim_references(T0).contains(&btc));
            let pending = guard.claim_formulas(T0).remove(0);
            guard.release(1, T0 + 10_000);
            pending
        };
        look_up_chain(&engine, provider.as_ref(), &pair, T0);
        look_up_reference(&engine, provider.as_ref(), &btc, T0);
        fetch_claimed(&engine, provider.as_ref(), pending, &|| T0 + 11_000);
        assert!(book.get(&pair).is_none());
        assert!(provider.reference_calls.lock().unwrap().is_empty());
        assert!(provider.calls().is_empty());
        let mut guard = lock(&engine);
        assert!(guard.chain_pending.is_empty());
        assert!(!guard.reference_pending.contains_key(&btc.key()));
        guard.expire_leases(T0 + 10_000 + Config::default().idle_grace_ms + 1);
        assert_eq!(guard.remembered_markets(), 0);
    }

    #[test]
    fn a_failed_page_keeps_the_prices_of_the_pages_that_answered() {
        let (engine, book, provider) = setup();
        let markets = many_binance(&engine, &provider, 250);
        // Three pages of 100/100/50; the middle one fails.
        provider
            .page_fails
            .lock()
            .unwrap()
            .insert("S150USDT".into());
        round(&engine, &provider, T0);
        assert_eq!(provider.calls().len(), 3, "every page is asked");
        assert_eq!(book.get(&markets[0]).unwrap().freshness, Freshness::Live);
        assert_eq!(book.get(&markets[249]).unwrap().freshness, Freshness::Live);
        let failed = book.get(&markets[150]).unwrap();
        assert_eq!(failed.freshness, Freshness::Unavailable);
        assert_eq!(failed.note.as_deref(), Some("Binance error: page failed"));
        let health = lock(&engine).provider_health();
        let binance = health
            .iter()
            .find(|health| health.source == DataSource::Binance)
            .unwrap();
        assert_eq!(
            binance.last_error.as_deref(),
            Some("Binance error: page failed")
        );
        assert_eq!(
            binance.last_successful_quote_ms,
            Some(T0),
            "a page answered"
        );
        assert!(binance.retry_at_ms.is_some(), "the source still backs off");
    }

    #[test]
    fn a_rate_limit_stops_the_rest_of_the_round() {
        let (engine, book, provider) = setup();
        let markets = many_binance(&engine, &provider, 250);
        *provider.limit_after.lock().unwrap() = Some(1);
        round(&engine, &provider, T0);
        assert_eq!(provider.calls().len(), 2, "no request after the 429");
        assert_eq!(book.get(&markets[0]).unwrap().freshness, Freshness::Live);
        assert_eq!(
            book.get(&markets[249]).unwrap().note.as_deref(),
            Some("Rate limited by the provider")
        );
        let health = lock(&engine).provider_health();
        let binance = health
            .iter()
            .find(|health| health.source == DataSource::Binance)
            .unwrap();
        assert_eq!(binance.retry_at_ms, Some(T0 + 15_000), "rate-limit backoff");
    }

    #[test]
    fn a_refused_massive_key_stops_paging_until_the_next_round() {
        let (engine, book, _) = setup();
        let source = DataSource::Massive;
        let rows: Vec<_> = (0..500).map(|i| id(source, &format!("T{i:04}"))).collect();
        lock(&engine).update(1, rows.clone(), true, T0);
        let rig = Rig::new();
        rig.credentials.save_equity_token(source, "fixture");
        let venues = Venues::new(&rig.context());
        let provider = LiveProvider::over(&venues, |_, _| {});
        let refresh = |now| {
            let batch = lock(&engine).claim_quotes(now).remove(0);
            fetch_claimed(&engine, &provider, batch, &|| now);
        };

        // Ten pages share a five-request minute. A rejected key must cost just one slot.
        rig.http.fail("tickers=", http::Error::Status(401));
        refresh(T0);
        assert_eq!(rig.http.urls().len(), 1);
        let note = quote_message(&ProviderError::new(source, ErrorKind::Unauthorized));
        for row in &rows {
            let quote = book.get(row).unwrap();
            assert_eq!(quote.note.as_ref(), Some(&note));
            assert_eq!(quote.freshness, Freshness::Unavailable);
        }
        assert!(lock(&engine).claim_quotes(T0 + 1_000).is_empty());

        // No skipped row was marked unknown. The last page is asked on the first retry.
        rig.credentials.save_equity_token(source, "replacement");
        for _ in 0..9 {
            rig.http.on("tickers=", r#"{"tickers":[]}"#);
        }
        rig.http.on(
            "tickers=T0450",
            r#"{"tickers":[{"ticker":"T0499","day":{"c":12}}]}"#,
        );
        refresh(T0 + 60_000);
        assert_eq!(rig.http.urls().len(), 11);
        assert_eq!(last(&book, &rows[499]), Some(12.0));
    }

    #[test]
    fn an_account_failure_during_symbol_isolation_also_stops_the_other_half() {
        let rig = Rig::new();
        let source = DataSource::Massive;
        rig.credentials.save_equity_token(source, "fixture");
        rig.http.fail("tickers=", http::Error::Status(404));
        rig.http.fail("tickers=", http::Error::Status(401));
        let venues = Venues::new(&rig.context());
        let provider = LiveProvider::over(&venues, |_, _| {});
        let requests = ["AAA", "BBB"].map(|name| QuoteRequest::plain(source, name));
        let outcome = fetch(&provider, source.into(), &requests);
        assert_eq!(rig.http.urls().len(), 2);
        assert!(outcome.rejected.is_empty());
        assert_eq!(outcome.failed.len(), 2);
        assert!(
            outcome
                .failed
                .iter()
                .all(|(_, err)| err.kind == ErrorKind::Unauthorized)
        );
    }

    #[test]
    fn only_a_failure_shared_by_the_whole_page_can_stop_the_next_one() {
        for (source, kind, stops) in [
            (DataSource::Ibkr, ErrorKind::SignedOut, true),
            (DataSource::Ibkr, ErrorKind::NotListening, true),
            (DataSource::MetaTrader, ErrorKind::TerminalClosed, true),
            (DataSource::DxFeed, ErrorKind::TerminalClosed, false),
            (DataSource::Schwab, ErrorKind::Unauthorized, false),
        ] {
            let failure = ProviderError::new(source, kind);
            let part = Outcome::failing(vec!["AAA".into()], failure);
            assert_eq!(stop_reason(source.into(), 1, &part).is_some(), stops);
            assert!(stop_reason(source.into(), 2, &part).is_none());
            assert!(stop_reason(DataSource::Formula.into(), 1, &part).is_none());
        }
    }

    /// Run alone so this process starts with Massive's full five-request budget.
    #[test]
    #[ignore = "offline timing with the real minute-long request budget"]
    fn measure_refused_massive_watchlist() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::{Duration, Instant};

        #[derive(Default)]
        struct Refused(AtomicUsize);

        impl http::Http for Refused {
            fn get(&self, request: &http::Request<'_>) -> Result<String, http::Error> {
                assert_eq!(request.pace, Some(http::Pace::Massive));
                crate::service::net::rate_limit::massive().wait_for_slots(1);
                self.0.fetch_add(1, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(25));
                Err(http::Error::Status(401))
            }
            fn get_raw(&self, _: &http::Request<'_>) -> Result<http::Answer, http::Error> {
                unreachable!()
            }
            fn post_json(
                &self,
                _: &http::Request<'_>,
                _: &str,
            ) -> Result<http::Answer, http::Error> {
                unreachable!()
            }
        }

        let rig = Rig::new();
        let source = DataSource::Massive;
        rig.credentials.save_equity_token(source, "fixture");
        let mut context = rig.context();
        let refused = Arc::new(Refused::default());
        context.http = refused.clone();
        let venues = Venues::new(&context);
        let provider = LiveProvider::over(&venues, |_, _| {});
        let requests: Vec<_> = (0..500)
            .map(|i| QuoteRequest::plain(source, &format!("T{i:04}")))
            .collect();
        let start = Instant::now();
        let outcome = fetch(&provider, source.into(), &requests);
        let elapsed = start.elapsed();
        let calls = refused.0.load(Ordering::Relaxed);
        let failed: usize = outcome.failed.iter().map(|(rows, _)| rows.len()).sum();
        assert_eq!(failed, requests.len());
        eprintln!("{failed} rows, {calls} requests, {elapsed:?}");
    }

    #[test]
    fn a_batch_the_provider_refuses_whole_is_a_source_failure_not_a_search() {
        let (engine, book, provider) = setup();
        let markets = many_binance(&engine, &provider, 100);
        *provider.reject_all.lock().unwrap() = true;
        round(&engine, &provider, T0);
        assert!(
            provider.calls().len() <= ISOLATION_BUDGET + 1,
            "{} requests for one batch",
            provider.calls().len()
        );
        let health = lock(&engine).provider_health();
        let binance = health
            .iter()
            .find(|health| health.source == DataSource::Binance)
            .unwrap();
        assert_eq!(
            binance.last_error.as_deref(),
            Some("Binance refused the request, and the markets at fault could not be singled out")
        );
        assert!(
            binance.retry_at_ms.is_some(),
            "backed off, not retried at once"
        );
        assert!(
            !book.get(&markets[0]).unwrap().freshness.is_current(),
            "nothing reads live"
        );
        let before = provider.calls().len();
        round(&engine, &provider, T0 + 1_000);
        assert_eq!(provider.calls().len(), before, "the backoff holds");
    }

    #[test]
    fn only_an_unknown_symbol_is_searched_for_every_other_failure_backs_the_source_off() {
        use local_charts_market::ports::http;
        for (kind, calls) in [
            (ErrorKind::Unauthorized, 1),
            (ErrorKind::Blocked, 1),
            (ErrorKind::MissingKey, 1),
            (ErrorKind::NotInPlan, 3),
            (
                ErrorKind::Transport(http::Error::Network("reset".into())),
                3,
            ),
            (ErrorKind::Transport(http::Error::Status(500)), 3),
            (ErrorKind::Malformed("expected a ticker list".to_owned()), 3),
            (ErrorKind::Refused(Some("System is busy".to_owned())), 3),
        ] {
            let (engine, book, provider) = setup();
            let failure = ProviderError::new(DataSource::Binance, kind.clone());
            *provider.failure.lock().unwrap() = Some(failure.clone());
            let markets = many_binance(&engine, &provider, 250);
            round(&engine, &provider, T0);
            assert_eq!(provider.calls().len(), calls, "{kind:?}: no halving");
            let health = lock(&engine).provider_health();
            let binance = health
                .iter()
                .find(|health| health.source == DataSource::Binance)
                .unwrap();
            assert_eq!(
                binance.last_error,
                Some(quote_message(&failure)),
                "{kind:?}"
            );
            assert!(binance.retry_at_ms.is_some(), "{kind:?}: backed off");
            assert_eq!(book.get(&markets[0]).unwrap().last, None);
        }
    }

    fn thirty_three_mexc_markets(engine: &Mutex<Engine>) -> Vec<InstrumentId> {
        let markets: Vec<InstrumentId> = (0..33)
            .map(|index| id(DataSource::Mexc, &format!("S{index:02}USDT")))
            .collect();
        lock(engine).update(1, markets.clone(), true, T0);
        markets
    }

    #[test]
    fn a_400_to_a_request_for_the_whole_list_is_one_request_and_a_backoff() {
        // MEXC's `/ticker/24hr` (like Gate.io's `/tickers`: see the venues' tests) names no
        // market, so its 400 names none either: halving the rows would ask for the same list
        // over and over. (Gate.io is quoted from its socket first, so it makes no request here.)
        let (engine, book, _) = setup();
        let venue = Venue::failing(FUTURES_LIST, http::Error::Status(400));
        let markets = thirty_three_mexc_markets(&engine);
        venue.round(&engine, T0);
        assert_eq!(venue.0.http.urls().len(), 1, "no halving");
        let failure = ProviderError::new(
            DataSource::Mexc,
            ErrorKind::Transport(http::Error::Status(400)),
        );
        let health = lock(&engine).provider_health();
        let state = health
            .iter()
            .find(|health| health.source == DataSource::Mexc)
            .unwrap();
        assert_eq!(state.last_error, Some(quote_message(&failure)));
        assert!(state.retry_at_ms.is_some(), "backed off");
        assert_eq!(book.get(&markets[0]).unwrap().last, None);
        venue.round(&engine, T0 + 1_000);
        assert_eq!(venue.0.http.urls().len(), 1, "the backoff holds");
    }

    #[test]
    fn an_unknown_symbol_code_in_the_answer_to_the_whole_list_is_one_request_and_a_backoff() {
        // MEXC's whole ticker names no symbol, so "invalid symbol" there is not about any of the
        // rows: the engine must not halve them looking for it.
        let (engine, book, _) = setup();
        let venue = Venue::answering(FUTURES_LIST, r#"{"code":-1121,"msg":"Invalid symbol."}"#);
        let markets = thirty_three_mexc_markets(&engine);
        venue.round(&engine, T0);
        assert_eq!(venue.0.http.urls().len(), 1, "no halving");
        assert!(lock(&engine).provider_health()[0].retry_at_ms.is_some());
        assert_eq!(book.get(&markets[0]).unwrap().last, None);
    }

    #[test]
    fn a_few_bad_symbols_in_a_full_batch_are_found_within_the_budget() {
        let (engine, book, provider) = setup();
        let markets = many_binance(&engine, &provider, 100);
        for bad in [3, 47, 90] {
            provider
                .reject
                .lock()
                .unwrap()
                .insert(markets[bad].symbol.clone());
        }
        round(&engine, &provider, T0);
        assert!(provider.calls().len() <= ISOLATION_BUDGET + 1);
        for (index, market) in markets.iter().enumerate() {
            let quote = book.get(market).unwrap();
            if [3, 47, 90].contains(&index) {
                assert_eq!(quote.freshness, Freshness::Unavailable, "{index}");
            } else {
                assert_eq!(quote.freshness, Freshness::Live, "{index}");
            }
        }
    }

    #[test]
    fn markets_nobody_asks_for_are_forgotten_after_the_grace_period() {
        let (engine, book, provider) = setup();
        let grace = Config::default().idle_grace_ms;
        provider.price("BTCUSDT", 100.0);
        let btc = id(DataSource::Binance, "BTCUSDT");
        lock(&engine).update(1, vec![btc.clone()], true, T0);
        round(&engine, &provider, T0);
        assert_eq!(last(&book, &btc), Some(100.0));

        // Dropped from every sidebar: kept through the grace period, then forgotten.
        lock(&engine).update(1, Vec::new(), true, T0 + 10_000);
        round(&engine, &provider, T0 + 20_000);
        assert_eq!(last(&book, &btc), Some(100.0), "still remembered");
        lock(&engine).expire_leases(T0 + 10_000 + grace + 1);
        assert!(book.get(&btc).is_none());
        assert_eq!(lock(&engine).remembered_markets(), 0);

        // It comes back with no old price to show.
        lock(&engine).update(1, vec![btc.clone()], true, T0 + 2 * grace);
        assert!(book.get(&btc).is_none(), "nothing live until it is fetched");
    }

    #[test]
    fn a_market_asked_for_again_inside_the_grace_period_keeps_its_price() {
        let (engine, book, provider) = setup();
        provider.price("BTCUSDT", 100.0);
        let btc = id(DataSource::Binance, "BTCUSDT");
        lock(&engine).update(1, vec![btc.clone()], true, T0);
        round(&engine, &provider, T0);
        lock(&engine).update(1, Vec::new(), true, T0 + 10_000);
        lock(&engine).update(1, vec![btc.clone()], true, T0 + 60_000);
        lock(&engine).update(1, Vec::new(), true, T0 + 70_000);
        // The idle clock restarted at +70 s, so +10 min after the first drop is too soon.
        lock(&engine).expire_leases(T0 + 10_000 + 600_001);
        assert_eq!(last(&book, &btc), Some(100.0));
        lock(&engine).expire_leases(T0 + 70_000 + 600_001);
        assert!(book.get(&btc).is_none());
    }

    #[test]
    fn churning_through_many_markets_keeps_the_engine_bounded() {
        let (engine, book, provider) = setup();
        let grace = Config::default().idle_grace_ms;
        let mut now = T0;
        for batch in 0..20 {
            let markets: Vec<InstrumentId> = (0..50)
                .map(|index| id(DataSource::Binance, &format!("B{batch:02}M{index:02}USDT")))
                .collect();
            for market in &markets {
                provider.price(&market.symbol, 1.0);
            }
            lock(&engine).update(1, markets, true, now);
            round(&engine, &provider, now);
            now += grace / 2;
        }
        // 1,000 markets passed through; only those of the last grace period remain.
        let remembered = lock(&engine).remembered_markets();
        assert!(
            remembered < 4 * 150,
            "{remembered} entries retained for 1,000 markets"
        );
        lock(&engine).update(1, Vec::new(), true, now);
        lock(&engine).expire_leases(now + 2 * grace);
        assert_eq!(lock(&engine).remembered_markets(), 0);
        assert!(
            book.get(&id(DataSource::Binance, "B00M00USDT")).is_none(),
            "the book is pruned too"
        );
    }

    #[test]
    fn a_failing_source_backs_off_alone_keeping_its_last_price_stale() {
        let (engine, book, provider) = setup();
        provider.price("BTCUSDT", 100.0);
        provider.price("bitcoin", 7.0);
        let btc = id(DataSource::Binance, "BTCUSDT");
        let gecko = id(DataSource::CoinGecko, "bitcoin");
        lock(&engine).update(1, vec![btc.clone(), gecko.clone()], true, T0);
        round(&engine, &provider, T0);

        *provider.failure.lock().unwrap() =
            Some(ProviderError::refused(DataSource::Binance, "boom"));
        round(&engine, &provider, T0 + 5_000);
        let quote = book.get(&btc).unwrap();
        assert_eq!(quote.last, Some(100.0), "last price kept");
        assert_eq!(quote.freshness, Freshness::Stale);
        let health = lock(&engine).provider_health();
        let binance = health
            .iter()
            .find(|health| health.source == DataSource::Binance)
            .unwrap();
        assert_eq!(binance.last_error.as_deref(), Some("Binance error: boom"));
        assert_eq!(binance.last_successful_quote_ms, Some(T0));
        assert!(binance.retry_at_ms.is_some());
        assert!(binance.has_data_gap);
        let before = provider.calls().len();

        // Backoff 5 s: not due at +7 s (5 + 5 = 10), due at +10 s.
        round(&engine, &provider, T0 + 7_000);
        assert_eq!(provider.calls().len(), before);
        round(&engine, &provider, T0 + 10_000);
        assert_eq!(provider.calls().len(), before + 1);
        // The second failure doubles to 10 s.
        round(&engine, &provider, T0 + 15_000);
        assert_eq!(provider.calls().len(), before + 1);
        round(&engine, &provider, T0 + 20_000);
        assert_eq!(provider.calls().len(), before + 2);

        // Recovery resets everything.
        *provider.failure.lock().unwrap() = None;
        round(&engine, &provider, T0 + 40_000);
        let quote = book.get(&btc).unwrap();
        assert_eq!(quote.freshness, Freshness::Live);
        assert_eq!(quote.note, None);
        let health = lock(&engine).provider_health();
        let binance = health
            .iter()
            .find(|health| health.source == DataSource::Binance)
            .unwrap();
        assert_eq!(binance.last_error, None);
        assert_eq!(binance.last_successful_quote_ms, Some(T0 + 40_000));
    }

    #[test]
    fn a_failure_with_no_history_says_why_instead_of_a_bare_dash() {
        let (engine, book, provider) = setup();
        *provider.failure.lock().unwrap() = Some(ProviderError::new(
            DataSource::Binance,
            ErrorKind::RateLimited,
        ));
        let btc = id(DataSource::Binance, "BTCUSDT");
        lock(&engine).update(1, vec![btc.clone()], true, T0);
        round(&engine, &provider, T0);
        let quote = book.get(&btc).unwrap();
        assert_eq!(quote.last, None);
        assert_eq!(quote.freshness, Freshness::Unavailable);
        assert_eq!(quote.note.as_deref(), Some("Rate limited by the provider"));
    }

    #[test]
    fn a_rate_limit_backs_off_further_than_a_plain_failure() {
        let (engine, _book, provider) = setup();
        *provider.failure.lock().unwrap() = Some(ProviderError::new(
            DataSource::Binance,
            ErrorKind::RateLimited,
        ));
        lock(&engine).update(1, vec![id(DataSource::Binance, "BTCUSDT")], true, T0);
        round(&engine, &provider, T0);
        round(&engine, &provider, T0 + 14_000);
        assert_eq!(provider.calls().len(), 1, "15 s minimum");
        round(&engine, &provider, T0 + 15_000);
        assert_eq!(provider.calls().len(), 2);
    }

    #[test]
    fn a_bad_symbol_is_found_by_halving_and_left_out_for_ten_minutes() {
        let (engine, book, provider) = setup();
        for symbol in ["AAAUSDT", "BBBUSDT", "CCCUSDT", "DDDUSDT"] {
            provider.price(symbol, 10.0);
        }
        provider.reject.lock().unwrap().insert("CCCUSDT".to_owned());
        let instruments: Vec<InstrumentId> = ["AAAUSDT", "BBBUSDT", "CCCUSDT", "DDDUSDT"]
            .iter()
            .map(|s| id(DataSource::Binance, s))
            .collect();
        lock(&engine).update(1, instruments.clone(), true, T0);
        round(&engine, &provider, T0);

        assert_eq!(last(&book, &instruments[0]), Some(10.0));
        assert_eq!(last(&book, &instruments[1]), Some(10.0));
        assert_eq!(last(&book, &instruments[3]), Some(10.0));
        let bad = book.get(&instruments[2]).unwrap();
        assert_eq!(bad.last, None);
        assert_eq!(
            bad.note.as_deref(),
            Some("The provider doesn't know this market")
        );

        // The next rounds skip the bad one: every call after the first omits it.
        let first_round_calls = provider.calls().len();
        round(&engine, &provider, T0 + 5_000);
        for (_, symbols) in &provider.calls()[first_round_calls..] {
            assert!(!symbols.contains(&"CCCUSDT".to_owned()), "{symbols:?}");
        }
        // After ten minutes it is tried again.
        let before = provider.calls().len();
        round(&engine, &provider, T0 + 601_000);
        assert!(
            provider.calls()[before..]
                .iter()
                .any(|(_, symbols)| symbols.contains(&"CCCUSDT".to_owned()))
        );
    }

    #[test]
    fn if_every_symbol_is_rejected_the_source_is_treated_as_down_not_the_symbols() {
        let (engine, book, provider) = setup();
        provider.reject.lock().unwrap().insert("AAAUSDT".to_owned());
        let only = id(DataSource::Binance, "AAAUSDT");
        lock(&engine).update(1, vec![only.clone()], true, T0);
        round(&engine, &provider, T0);
        assert_eq!(
            book.get(&only).unwrap().note.as_deref(),
            Some("The provider returned no quote"),
            "no neighbour answered, so the symbol is not blamed"
        );
        round(&engine, &provider, T0 + 5_000);
        assert_eq!(
            provider.calls().len(),
            2,
            "and it is retried at the normal pace"
        );
    }

    #[test]
    fn missing_credentials_mark_stocks_unsupported_and_retry_after_a_minute() {
        let (engine, book, provider) = setup();
        *provider.failure.lock().unwrap() = Some(ProviderError::new(
            DataSource::Alpaca,
            ErrorKind::MissingKey,
        ));
        let aapl = id(DataSource::Alpaca, "AAPL");
        lock(&engine).update(1, vec![aapl.clone()], true, T0);
        round(&engine, &provider, T0);
        let quote = book.get(&aapl).unwrap();
        assert_eq!(quote.freshness, Freshness::Unsupported);
        assert_eq!(
            quote.note.as_deref(),
            Some("Connect Alpaca in Settings to see stock quotes"),
            "a row says what the key is for, not what a chart needs"
        );
        assert_eq!(
            lock(&engine).provider_health()[0].last_error.as_deref(),
            Some("Connect Alpaca in Settings to see stock quotes")
        );
        round(&engine, &provider, T0 + 30_000);
        assert_eq!(provider.calls().len(), 1);
        round(&engine, &provider, T0 + 61_000);
        assert_eq!(provider.calls().len(), 2);
    }

    #[test]
    fn a_cap_the_venue_answers_from_a_kept_reading_goes_stale_as_the_reading_ages() {
        // Offline, a cap venue answers every round with the reading it kept: the round succeeds,
        // and the price is as old as the reading, not as new as the round.
        let (engine, book, provider) = setup();
        let total = id(DataSource::CryptoCap, "TOTAL");
        provider.price("TOTAL", 1.68e12);
        provider.stamp("TOTAL", T0 - 3 * 60_000);
        lock(&engine).update(1, vec![total.clone()], true, T0);
        round(&engine, &provider, T0);
        assert_eq!(book.get(&total).unwrap().freshness, Freshness::Live);
        // Ten minutes after the reading it is stale, though a round has just succeeded with it.
        round(&engine, &provider, T0 + 7 * 60_000 + 1_000);
        let quote = book.get(&total).unwrap();
        assert_eq!(quote.freshness, Freshness::Stale);
        assert_eq!(quote.last, Some(1.68e12), "dimmed, not dropped");
        // A binance price stamped as long ago is current: it is as old as the round that read it.
        let btc = id(DataSource::Binance, "BTCUSDT");
        provider.price("BTCUSDT", 100.0);
        provider.stamp("BTCUSDT", T0 - 3 * 60_000);
        lock(&engine).update(1, vec![total, btc.clone()], true, T0 + 8 * 60_000);
        round(&engine, &provider, T0 + 8 * 60_000);
        assert_eq!(book.get(&btc).unwrap().freshness, Freshness::Live);
    }

    #[test]
    fn prices_age_into_stale_when_nothing_refreshes_them() {
        let (engine, book, provider) = setup();
        provider.price("BTCUSDT", 100.0);
        let btc = id(DataSource::Binance, "BTCUSDT");
        lock(&engine).update(1, vec![btc.clone()], true, T0);
        round(&engine, &provider, T0);
        assert_eq!(book.get(&btc).unwrap().freshness, Freshness::Live);
        lock(&engine).age_quotes(T0 + 44_000);
        assert_eq!(book.get(&btc).unwrap().freshness, Freshness::Live);
        lock(&engine).age_quotes(T0 + 46_000);
        let quote = book.get(&btc).unwrap();
        assert_eq!(quote.freshness, Freshness::Stale);
        assert_eq!(quote.last, Some(100.0), "dimmed, not dropped");
        // Becoming visible again ages quotes that went unpolled meanwhile.
        lock(&engine).update(1, vec![btc.clone()], true, T0 + 100_000);
        assert_eq!(book.get(&btc).unwrap().freshness, Freshness::Stale);
    }

    #[test]
    fn coinbase_is_fed_by_the_socket_with_rest_as_a_fallback() {
        let (engine, book, provider) = setup();
        provider.price("BTC-USD", 100.0);
        let btc = id(DataSource::Coinbase, "BTC-USD");
        lock(&engine).update(1, vec![btc.clone()], true, T0);
        assert_eq!(
            lock(&engine).stream_products(DataSource::Coinbase),
            vec![VenueSymbol::new(DataSource::Coinbase, "BTC-USD")]
        );

        // The socket has not answered yet: REST waits out the fallback delay.
        round(&engine, &provider, T0 + 1_000);
        assert!(provider.calls().is_empty());
        round(&engine, &provider, T0 + 6_000);
        assert_eq!(
            provider.calls().len(),
            1,
            "REST fills a product the socket has not answered"
        );

        // A tick lands: the socket now owns the price and REST stays quiet...
        lock(&engine).receive_ticks(vec![tick("btc-usd", 105.0, Some(100.0))], T0 + 7_000);
        let quote = book.get(&btc).unwrap();
        assert_eq!(quote.last, Some(105.0));
        assert!((quote.change_percent.unwrap() - 5.0).abs() < 1e-9);
        round(&engine, &provider, T0 + 20_000);
        assert_eq!(provider.calls().len(), 1);
        // ...until it has been quiet for 30 s, when REST refreshes it.
        round(&engine, &provider, T0 + 37_000);
        assert_eq!(provider.calls().len(), 2);
    }

    #[test]
    fn a_source_that_answers_from_kept_prices_is_asked_however_often_its_socket_ticks() {
        let (engine, _book, _provider) = setup();
        let eurusd = id(DataSource::Tiingo, "eurusd");
        lock(&engine).update(1, vec![eurusd], true, T0);
        for second in [5, 10, 15] {
            let now = T0 + second * 1_000;
            let mut ticked = tick("eurusd", 1.1, None);
            ticked.source = DataSource::Tiingo;
            lock(&engine).receive_ticks(vec![ticked], now);
            let plan = lock(&engine).plan(now);
            assert_eq!(plan.len(), 1, "at {second} s");
        }
    }

    #[test]
    fn a_source_polled_beside_its_socket_keeps_its_backoff_when_a_tick_arrives() {
        let (engine, _book, _provider) = setup();
        let eurusd = id(DataSource::Biquote, "EURUSD");
        lock(&engine).update(1, vec![eurusd], true, T0);
        let mut planned = lock(&engine).plan(T0);
        let refused = ProviderError::new(DataSource::Biquote, ErrorKind::RateLimited);
        let outcome = Outcome::failing(vec!["EURUSD".to_owned()], refused);
        lock(&engine).apply(&planned.remove(0), &outcome, T0);

        let mut ticked = tick("EURUSD", 1.1, None);
        ticked.source = DataSource::Biquote;
        lock(&engine).receive_ticks(vec![ticked], T0 + 5_000);

        assert!(lock(&engine).plan(T0 + 5_000).is_empty());
        let health = lock(&engine).provider_health();
        assert!(
            health.iter().all(|health| health.last_error.is_some()),
            "{health:?}"
        );
    }

    #[test]
    fn a_poll_that_says_nothing_of_a_market_takes_its_state_from_the_ticks() {
        let refused = ProviderError::new(DataSource::Biquote, ErrorKind::RateLimited);
        let unanswered = Outcome {
            complete: true,
            ..Outcome::default()
        };
        let rejected = Outcome {
            complete: true,
            rejected: ["EURUSD".to_owned()].into(),
            ..Outcome::default()
        };
        let failed = Outcome::failing(vec!["EURUSD".to_owned()], refused);
        for silent in [failed, unanswered, rejected] {
            let (engine, book, _provider) = setup();
            let eurusd = id(DataSource::Biquote, "EURUSD");
            lock(&engine).update(1, vec![eurusd.clone()], true, T0);
            let planned = lock(&engine).plan(T0).remove(0);
            let quote = SourceQuote {
                price: 1.2,
                ..SourceQuote::default()
            };
            let open = Outcome::from_quotes([("EURUSD".to_owned(), quote)].into());
            lock(&engine).apply(&planned, &open, T0);
            lock(&engine).apply(&planned, &silent, T0 + 5_000);

            let before = book.get(&eurusd);
            let mut ticked = tick("EURUSD", 1.3, None);
            ticked.source = DataSource::Biquote;
            lock(&engine).receive_ticks(vec![ticked], T0 + 6_000);
            assert_eq!(book.get(&eurusd), before, "{silent:?}");
        }
    }

    #[test]
    fn a_tick_without_market_state_waits_for_a_poll_and_takes_what_it_said() {
        let (engine, book, _provider) = setup();
        let eurusd = id(DataSource::Biquote, "EURUSD");
        lock(&engine).update(1, vec![eurusd.clone()], true, T0);
        let ticked = |price, at| {
            let mut ticked = tick("EURUSD", price, None);
            ticked.source = DataSource::Biquote;
            lock(&engine).receive_ticks(vec![ticked], at);
            book.get(&eurusd).map(|quote| (quote.last, quote.freshness))
        };
        // The hub sends a shut market's last quote on subscribing, maybe before any poll.
        assert_eq!(ticked(1.1, T0), None);

        let poll = |shut, at| {
            let planned = lock(&engine).plan(at).remove(0);
            let quote = SourceQuote {
                price: 1.2,
                market_closed: shut,
                ..SourceQuote::default()
            };
            let outcome = Outcome::from_quotes([("EURUSD".to_owned(), quote)].into());
            lock(&engine).apply(&planned, &outcome, at);
        };
        poll(true, T0 + 5_000);
        assert_eq!(
            ticked(1.1, T0 + 5_100),
            Some((Some(1.1), Freshness::MarketClosed)),
            "a tick queued before the poll does not reopen the market"
        );
        poll(false, T0 + 10_000);
        assert_eq!(ticked(1.3, T0 + 10_100), Some((Some(1.3), Freshness::Live)));
        // A poll too long ago says nothing of now.
        assert_eq!(
            ticked(1.4, T0 + 60_000).and_then(|(last, _)| last),
            Some(1.3)
        );
    }

    /// Polls `engine`'s one Bitstamp market as its ticker answers: at `at`, with no trade's time.
    fn bitstamp_poll(engine: &Mutex<Engine>, price: f64, at: i64) {
        bitstamp_poll_holding(engine, price, at, None);
    }

    /// A round that also holds an extended-hours price beside the market's own, as a stock's poll
    /// does outside its regular session.
    fn bitstamp_poll_holding(
        engine: &Mutex<Engine>,
        price: f64,
        at: i64,
        extended: Option<ExtendedQuote>,
    ) {
        let planned = lock(engine).plan(at).remove(0);
        let quote = SourceQuote {
            price,
            previous_day_price: Some(100.0),
            volume_24h: Some(7.0),
            timestamp_ms: Some(at),
            trade_time_unknown: true,
            extended,
            ..SourceQuote::default()
        };
        let outcome = Outcome::from_quotes([("BTCUSD".to_owned(), quote)].into());
        lock(engine).apply(&planned, &outcome, at);
    }

    fn bitstamp_trade(engine: &Mutex<Engine>, price: f64, traded: i64, now: i64) {
        let mut ticked = tick("BTCUSD", price, None);
        ticked.source = DataSource::Bitstamp;
        ticked.quote.timestamp_ms = Some(traded);
        lock(engine).receive_ticks(vec![ticked], now);
    }

    #[test]
    fn a_price_is_dated_only_by_what_shows_when_it_traded() {
        let (engine, book, _provider) = setup();
        let btc = id(DataSource::Bitstamp, "BTCUSD");
        lock(&engine).update(1, vec![btc.clone()], true, T0);
        let row = || {
            let row = book.get(&btc).expect("a row");
            (row.last, row.timestamp_ms, row.freshness)
        };
        // A last price that may be days old is shown, and has no time a price alert could take.
        bitstamp_poll(&engine, 110.0, T0);
        assert_eq!(row(), (Some(110.0), None, Freshness::Live));
        bitstamp_poll(&engine, 110.0, T0 + 10_000);
        assert_eq!(row(), (Some(110.0), None, Freshness::Live));
        // It moved, so it traded after the answer that had the old price.
        bitstamp_poll(&engine, 111.0, T0 + 20_000);
        assert_eq!(row().1, Some(T0 + 10_000));
        // A trade gives its own time, which an answer repeating its price keeps.
        bitstamp_trade(&engine, 112.0, T0 + 24_000, T0 + 24_100);
        assert_eq!(row().1, Some(T0 + 24_000));
        bitstamp_poll(&engine, 112.0, T0 + 30_000);
        assert_eq!(row().1, Some(T0 + 24_000));
    }

    #[test]
    fn a_stock_snapshot_without_a_trade_time_never_inherits_the_previous_tick() {
        let open = parse_iso8601("2026-11-30T15:00:00Z").unwrap();
        for source in [DataSource::Alpaca, DataSource::Yahoo] {
            let (engine, book, _provider) = keyed_setup();
            let aapl = id(source, "AAPL");
            lock(&engine).update(1, vec![aapl.clone()], true, open);
            let apply = |at: i64, trade: Option<i64>| {
                let planned = lock(&engine).plan(at).remove(0);
                let quote = SourceQuote {
                    price: 200.0,
                    timestamp_ms: trade,
                    trade_time_unknown: trade.is_none(),
                    ..SourceQuote::default()
                };
                let outcome = Outcome::from_quotes([("AAPL".to_owned(), quote)].into());
                lock(&engine).apply(&planned, &outcome, at);
                book.get(&aapl).expect("row")
            };
            assert!(apply(open, Some(open)).verified_live(source, open));
            let later = open + 15_000;
            let untimed = apply(later, None);
            assert_eq!(untimed.last, Some(200.0));
            assert_eq!(untimed.timestamp_ms, None, "{source:?}");
            assert!(!untimed.verified_live(source, later));
        }
    }

    #[test]
    fn close_only_and_delayed_untimed_ibkr_quotes_never_inherit_a_fabricated_timestamp() {
        let (engine, book, _provider) = setup();
        let aapl = id(DataSource::Ibkr, "AAPL");
        // Wednesday 2026-12-16 15:31:30 UTC = 10:31:30 EST (US regular session open).
        let open = 1_797_435_090_000;
        lock(&engine).update(1, vec![aapl.clone()], true, open);
        let apply = |quote: SourceQuote, at: i64| {
            let planned = lock(&engine).plan(at).remove(0);
            let outcome = Outcome::from_quotes([("AAPL".to_owned(), quote)].into());
            lock(&engine).apply(&planned, &outcome, at);
            book.get(&aapl).expect("row")
        };

        let delivery = |received_at_ms| {
            Some(local_charts_market_core::market::quote::QuoteDelivery {
                kind: local_charts_market_core::market::quote::MarketDataKind::Realtime,
                received_at_ms,
            })
        };
        // Start with a genuine timed real-time trade at 200.0.
        let first = apply(
            SourceQuote {
                price: 200.0,
                previous_day_price: Some(198.0),
                timestamp_ms: Some(open),
                delivery: delivery(open),
                ..SourceQuote::default()
            },
            open,
        );
        assert_eq!(first.freshness, Freshness::Live);
        assert_eq!(first.timestamp_ms, Some(open));

        // A close-only quote at the exact same price must NOT reuse the prior trade timestamp.
        let close_only = apply(
            SourceQuote {
                price: 200.0,
                timestamp_ms: None,
                trade_time_unknown: true,
                previous_close_only: true,
                ..SourceQuote::default()
            },
            open + 15_000,
        );
        assert_eq!(close_only.freshness, Freshness::PreviousClose);
        assert_eq!(close_only.timestamp_ms, None);

        // Re-seed timed live quote, then receive a delayed untimed quote at the same price.
        let _ = apply(
            SourceQuote {
                price: 200.0,
                previous_day_price: Some(198.0),
                timestamp_ms: Some(open + 30_000),
                delivery: delivery(open + 30_000),
                ..SourceQuote::default()
            },
            open + 30_000,
        );
        let untimed = apply(
            SourceQuote {
                price: 200.0,
                delivery: delivery(open + 45_000),
                trade_time_unknown: true,
                ..SourceQuote::default()
            },
            open + 45_000,
        );
        assert_eq!(untimed.freshness, Freshness::Unverified);
        assert_eq!(untimed.timestamp_ms, None);
        let delayed_untimed = apply(
            SourceQuote {
                price: 200.0,
                previous_day_price: Some(198.0),
                timestamp_ms: None,
                trade_time_unknown: true,
                delayed: true,
                ..SourceQuote::default()
            },
            open + 60_000,
        );
        assert_eq!(delayed_untimed.freshness, Freshness::Delayed);
        assert_eq!(delayed_untimed.timestamp_ms, None);
    }

    #[test]
    fn a_slow_alpaca_snapshot_supplies_the_days_figures_without_rolling_back_a_newer_trade() {
        let (engine, book, _provider) = keyed_setup();
        let aapl = id(DataSource::Alpaca, "AAPL");
        let open = parse_iso8601("2026-11-30T15:00:00Z").unwrap();
        let mut engine = lock(&engine);
        engine.update(1, vec![aapl.clone()], true, open);
        engine.set_focus(1, Some(aapl.clone()), open);
        let mut batch = engine.claim_quotes(open).remove(0);
        assert!(engine.begin_claimed(&mut batch));
        let trade = |price, at| {
            let mut trade = tick("AAPL", price, None);
            trade.source = DataSource::Alpaca;
            trade.quote.timestamp_ms = Some(at);
            trade
        };
        engine.receive_ticks(
            vec![trade(203.0, open + 2_000), trade(202.0, open + 1_000)],
            open + 2_100,
        );
        assert_eq!(last(&book, &aapl), Some(203.0));
        let delayed = SourceQuote {
            price: 201.0,
            previous_day_price: Some(200.0),
            volume_24h: Some(152.0),
            timestamp_ms: Some(open),
            ..Default::default()
        };
        let outcome = Outcome::from_quotes([("AAPL".to_owned(), delayed)].into());
        engine.apply_claimed(batch, &outcome, open + 3_000);
        let row = book.get(&aapl).unwrap();
        assert_eq!(row.timestamp_ms, Some(open + 2_000));
        assert_eq!(
            (row.last, row.volume, row.change),
            (Some(203.0), Some(152.0), Some(3.0))
        );
        engine.receive_ticks(vec![trade(204.0, open + 4_000)], open + 4_100);
        let row = book.get(&aapl).unwrap();
        assert_eq!((row.last, row.change), (Some(204.0), Some(4.0)));
    }

    #[test]
    fn a_trade_queued_while_a_poll_ran_does_not_roll_the_row_back() {
        let (engine, book, _provider) = setup();
        let btc = id(DataSource::Bitstamp, "BTCUSD");
        lock(&engine).update(1, vec![btc.clone()], true, T0);
        bitstamp_poll(&engine, 110.0, T0 + 10_000);
        let polled = book.get(&btc);
        bitstamp_trade(&engine, 90.0, T0 + 9_900, T0 + 10_100);
        assert_eq!(book.get(&btc), polled, "the answer already saw that trade");

        bitstamp_trade(&engine, 120.0, T0 + 10_200, T0 + 10_300);
        let row = book.get(&btc).expect("a row");
        assert_eq!(
            (row.last, row.change, row.volume),
            (Some(120.0), Some(20.0), Some(7.0))
        );

        let long_after = T0 + 10_000 + Config::default().stream_reference_ms + 1;
        bitstamp_trade(&engine, 130.0, long_after, long_after);
        let row = book.get(&btc).expect("a row");
        assert_eq!(
            (row.last, row.change, row.volume),
            (Some(130.0), None, None)
        );
    }

    /// The extended price beside a row belongs to the session it was quoted in: a trade of the
    /// next session must drop it, or the row would keep showing yesterday's close as its own
    /// after the open.
    #[test]
    fn a_tick_keeps_the_extended_price_only_while_it_still_holds() {
        let (engine, book, _provider) = setup();
        let btc = id(DataSource::Bitstamp, "BTCUSD");
        lock(&engine).update(1, vec![btc.clone()], true, T0);

        // Tuesday 14 November 2023's close in New York, the Wednesday's open, and its close.
        let yesterday_close = parse_iso8601("2023-11-14T21:00:00Z").unwrap();
        let open = parse_iso8601("2023-11-15T14:30:00Z").unwrap();
        let today_close = parse_iso8601("2023-11-15T21:00:00Z").unwrap();
        let pre = ExtendedQuote {
            session: ExtendedSession::Pre,
            price: 352.455,
            timestamp_ms: open - 30 * 60_000,
            regular_close: 354.0,
            previous_close: Some(358.54),
            regular_close_ms: yesterday_close,
        };
        let post = ExtendedQuote {
            session: ExtendedSession::Post,
            price: 352.9,
            timestamp_ms: today_close + 5 * 60_000,
            regular_close: 354.0,
            previous_close: Some(358.54),
            regular_close_ms: today_close,
        };

        // Before the open the pre-market price is still the session's own.
        bitstamp_poll_holding(&engine, 354.0, open - 60_000, Some(pre));
        bitstamp_trade(&engine, 354.5, open - 59_000, open - 58_000);
        assert_eq!(book.get(&btc).and_then(|row| row.extended), Some(pre));

        // At the open it no longer holds: the first regular trade of the day drops it, so the row
        // shows its own price instead of yesterday's close beside a price it has moved past.
        bitstamp_poll_holding(&engine, 354.0, open - 5_000, Some(pre));
        bitstamp_trade(&engine, 355.0, open + 100, open + 50);
        let row = book.get(&btc).expect("a row");
        assert_eq!(row.last, Some(355.0));
        assert_eq!(row.extended, None, "the session has opened");

        // After the close a late regular trade keeps the post price the poll held: it still holds
        // until the next open.
        let poll_at = today_close + 5 * 60_000;
        bitstamp_poll_holding(&engine, 354.0, poll_at, Some(post));
        bitstamp_trade(&engine, 353.5, poll_at + 1_000, poll_at + 2_000);
        assert_eq!(book.get(&btc).and_then(|row| row.extended), Some(post));
    }

    #[test]
    fn ticks_for_unwatched_products_are_ignored_and_hiding_closes_the_socket_set() {
        let (engine, book, _provider) = setup();
        let btc = id(DataSource::Coinbase, "BTC-USD");
        lock(&engine).update(1, vec![btc.clone()], true, T0);
        lock(&engine).receive_ticks(vec![tick("DOGE-USD", 1.0, None)], T0);
        assert!(
            book.get(&InstrumentId::new(DataSource::Coinbase, "DOGE-USD"))
                .is_none()
        );
        lock(&engine).update(1, vec![btc], false, T0 + 1);
        assert!(
            lock(&engine)
                .stream_products(DataSource::Coinbase)
                .is_empty()
        );
    }

    #[test]
    fn a_tick_is_matched_to_its_market_through_the_venues_grammar() {
        let (engine, book, _provider) = setup();
        let btc = id(DataSource::Coinbase, "BTC-USD");
        lock(&engine).update(1, vec![btc.clone()], true, T0);
        lock(&engine).receive_ticks(vec![tick("btc-usd", 42.0, None)], T0);
        assert_eq!(last(&book, &btc), Some(42.0));
    }

    const DAY: i64 = 86_400_000;
    /// 2023-11-14 22:13 UTC; `T0`'s day turns 1 h 47 min later.
    const MIDNIGHT: i64 = (T0 / DAY + 1) * DAY;

    /// A round of prices, then the look-ups of the previous closes it left to the background, run
    /// here one after the other as the lanes would.
    fn refresh(engine: &Arc<Mutex<Engine>>, provider: &FakeProvider, now: i64) {
        round(engine, provider, now);
        let due = lock(engine).claim_references(now);
        for instrument in &due {
            look_up_reference(engine, provider, instrument, now);
        }
    }

    #[test]
    fn a_round_of_prices_asks_for_no_candles() {
        let (engine, _book, provider) = previous_close();
        many_binance(&engine, &provider, 3);
        round(&engine, &provider, T0);
        assert!(provider.reference_calls.lock().unwrap().is_empty());
        assert_eq!(lock(&engine).claim_references(T0).len(), 3);
    }

    #[test]
    fn a_look_up_in_flight_is_not_handed_out_twice_and_a_lost_one_is_asked_again() {
        let (engine, _book, provider) = previous_close();
        many_binance(&engine, &provider, 2);
        let requests = lock(&engine).claim_references(T0);
        assert_eq!(requests.len(), 2);
        assert!(lock(&engine).claim_references(T0 + 1_000).is_empty());
        // Neither came back: after the claim has run out they are asked for again.
        assert_eq!(
            lock(&engine)
                .claim_references(T0 + REFERENCE_CLAIM_MS)
                .len(),
            2
        );
        let instrument = &requests[0];
        let retry = T0 + REFERENCE_CLAIM_MS;
        lock(&engine).set_reference(instrument, Some(100.0), retry);
        lock(&engine).set_reference(instrument, None, T0);
        assert_eq!(
            lock(&engine).day_references[&instrument.key()].price,
            Some(100.0)
        );
    }

    #[test]
    fn a_quiet_market_is_shown_again_when_its_day_turns() {
        let (engine, book, provider) = previous_close();
        provider.price("BTCUSDT", 100.0);
        provider
            .references
            .lock()
            .unwrap()
            .insert("BTCUSDT".into(), 80.0);
        let btc = id(DataSource::Binance, "BTCUSDT");
        lock(&engine).update(1, vec![btc.clone()], true, T0);
        refresh(&engine, &provider, T0);
        assert_eq!(
            book.get(&btc).unwrap().change_basis,
            Some(ChangeBasis::PreviousClose)
        );

        // No price arrives and no look-up has run, yet yesterday's measure is not left standing.
        lock(&engine).plan(MIDNIGHT + 1_000);
        let quote = book.get(&btc).unwrap();
        assert_eq!(quote.change_basis, Some(ChangeBasis::Rolling24h));
        assert!((quote.change_percent.unwrap() - 100.0).abs() < 1e-9);
    }

    fn previous_close() -> (Arc<Mutex<Engine>>, WatchlistQuoteBook, Arc<FakeProvider>) {
        let (engine, book, provider) = setup();
        lock(&engine).set_daily_change(DailyChange::PreviousClose, T0);
        (engine, book, provider)
    }

    #[test]
    fn the_rolling_24_hours_look_nothing_up() {
        let (engine, book, provider) = setup();
        provider.price("BTCUSDT", 100.0);
        provider
            .references
            .lock()
            .unwrap()
            .insert("BTCUSDT".into(), 80.0);
        let btc = id(DataSource::Binance, "BTCUSDT");
        lock(&engine).update(1, vec![btc.clone()], true, T0);
        refresh(&engine, &provider, T0);
        assert!(provider.reference_calls.lock().unwrap().is_empty());
        let quote = book.get(&btc).unwrap();
        assert_eq!(quote.change_basis, Some(ChangeBasis::Rolling24h));
        assert!((quote.change_percent.unwrap() - 100.0).abs() < 1e-9);
    }

    #[test]
    fn since_the_previous_close_a_crypto_market_is_measured_from_it() {
        let (engine, book, provider) = previous_close();
        provider.price("BTCUSDT", 100.0);
        provider
            .references
            .lock()
            .unwrap()
            .insert("BTCUSDT".into(), 80.0);
        let btc = id(DataSource::Binance, "BTCUSDT");
        lock(&engine).update(1, vec![btc.clone()], true, T0);

        // The first round shows the exchange's figure and looks the reference up behind it.
        refresh(&engine, &provider, T0);
        let quote = book.get(&btc).unwrap();
        assert_eq!(quote.change_basis, Some(ChangeBasis::PreviousClose));
        assert_eq!(quote.change, Some(20.0));
        assert!((quote.change_percent.unwrap() - 25.0).abs() < 1e-9);

        // Later prices keep the reference; it is asked for once.
        provider.price("BTCUSDT", 88.0);
        refresh(&engine, &provider, T0 + 10_000);
        let quote = book.get(&btc).unwrap();
        assert!((quote.change_percent.unwrap() - 10.0).abs() < 1e-9);
        assert_eq!(provider.reference_calls.lock().unwrap().len(), 1);

        // Back to the rolling 24 hours: the exchange's own figure again, without a new request.
        lock(&engine).set_daily_change(DailyChange::Rolling24h, T0 + 11_000);
        let quote = book.get(&btc).unwrap();
        assert_eq!(quote.change_basis, Some(ChangeBasis::Rolling24h));
        assert!((quote.change_percent.unwrap() - 100.0).abs() < 1e-9);
    }

    #[test]
    fn a_tick_is_measured_from_the_reference_too() {
        let (engine, book, provider) = previous_close();
        provider.price("BTC-USD", 110.0);
        provider
            .references
            .lock()
            .unwrap()
            .insert("BTC-USD".into(), 100.0);
        let btc = id(DataSource::Coinbase, "BTC-USD");
        lock(&engine).update(1, vec![btc.clone()], true, T0);
        refresh(&engine, &provider, T0);
        lock(&engine).receive_ticks(vec![tick("BTC-USD", 120.0, Some(60.0))], T0 + 7_000);
        let quote = book.get(&btc).unwrap();
        assert_eq!(quote.last, Some(120.0));
        assert!((quote.change_percent.unwrap() - 20.0).abs() < 1e-9);
    }

    #[test]
    fn markets_with_no_tradingview_day_are_left_alone() {
        let (engine, book, provider) = previous_close();
        provider.price("AAPL", 1.0);
        provider.price("bitcoin", 7.0);
        let wanted = vec![
            id(DataSource::Alpaca, "AAPL"),
            id(DataSource::CoinGecko, "bitcoin"),
        ];
        lock(&engine).update(1, wanted.clone(), true, T0);
        refresh(&engine, &provider, T0);
        assert!(provider.reference_calls.lock().unwrap().is_empty());
        for instrument in &wanted {
            assert_eq!(
                book.get(instrument).unwrap().change_basis,
                Some(ChangeBasis::for_source(instrument.source)),
                "{instrument:?}"
            );
        }
    }

    #[test]
    fn a_currency_pair_is_measured_from_the_close_of_its_trading_day() {
        let (engine, book, provider) = previous_close();
        provider.price("EUR_USD", 1.1);
        provider
            .references
            .lock()
            .unwrap()
            .insert("EUR_USD".into(), 1.0);
        let pair = id(DataSource::Oanda, "EUR_USD");
        lock(&engine).update(1, vec![pair.clone()], true, T0);
        refresh(&engine, &provider, T0);
        let quote = book.get(&pair).unwrap();
        assert_eq!(quote.change_basis, Some(ChangeBasis::PreviousClose));
        assert!((quote.change_percent.unwrap() - 10.0).abs() < 1e-9);

        // 17:00 New York on the next day (22:00 UTC in November) turns a pair's day, not 00:00 UTC;
        // `T0` is 22:13 UTC, already past the day's own turn.
        let rollover = (T0 / DAY + 1) * DAY + 22 * 3_600_000;
        provider.references.lock().unwrap().clear();
        refresh(&engine, &provider, rollover - 10_000);
        assert_eq!(provider.reference_calls.lock().unwrap().len(), 1);
        refresh(&engine, &provider, rollover + 10_000);
        assert_eq!(provider.reference_calls.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_new_utc_day_drops_yesterdays_reference_until_todays_is_found() {
        let (engine, book, provider) = previous_close();
        provider.price("BTCUSDT", 100.0);
        provider
            .references
            .lock()
            .unwrap()
            .insert("BTCUSDT".into(), 80.0);
        let btc = id(DataSource::Binance, "BTCUSDT");
        lock(&engine).update(1, vec![btc.clone()], true, T0);
        refresh(&engine, &provider, T0);

        // Past midnight, before the new reference arrives, yesterday's must not be used.
        provider.references.lock().unwrap().clear();
        refresh(&engine, &provider, MIDNIGHT + 10_000);
        let quote = book.get(&btc).unwrap();
        assert_eq!(quote.change_basis, Some(ChangeBasis::Rolling24h));
        assert_eq!(provider.reference_calls.lock().unwrap().len(), 2);

        // A market that gave none is asked again only after the retry pause.
        refresh(&engine, &provider, MIDNIGHT + 20_000);
        assert_eq!(provider.reference_calls.lock().unwrap().len(), 2);
        provider
            .references
            .lock()
            .unwrap()
            .insert("BTCUSDT".into(), 90.0);
        let retry = Config::default().reference_retry_ms;
        refresh(&engine, &provider, MIDNIGHT + 10_000 + retry);
        let quote = book.get(&btc).unwrap();
        assert_eq!(quote.change_basis, Some(ChangeBasis::PreviousClose));
        assert!((quote.change_percent.unwrap() - (100.0 / 90.0 - 1.0) * 100.0).abs() < 1e-9);
    }

    #[test]
    fn only_a_few_references_are_looked_up_a_round() {
        let (engine, _book, provider) = previous_close();
        many_binance(&engine, &provider, 12);
        refresh(&engine, &provider, T0);
        assert_eq!(
            provider.reference_calls.lock().unwrap().len(),
            Config::default().reference_lookups_per_round
        );
        refresh(&engine, &provider, T0 + 5_000);
        assert_eq!(
            provider.reference_calls.lock().unwrap().len(),
            2 * Config::default().reference_lookups_per_round
        );
    }

    #[test]
    fn a_rest_refresh_of_a_streamed_market_keeps_the_sockets_reference_for_a_while() {
        let (engine, book, provider) = setup();
        *provider.without_reference.lock().unwrap() = true;
        provider.price("BTC-USD", 110.0);
        let btc = id(DataSource::Coinbase, "BTC-USD");
        lock(&engine).update(1, vec![btc.clone()], true, T0);
        lock(&engine).receive_ticks(vec![tick("BTC-USD", 105.0, Some(100.0))], T0 + 7_000);

        // The socket goes quiet; REST brings a new price and no price a day ago: the change is
        // still measured against the reference the socket gave.
        round(&engine, &provider, T0 + 37_000);
        let quote = book.get(&btc).unwrap();
        assert_eq!(quote.last, Some(110.0));
        assert!((quote.change_percent.unwrap() - 10.0).abs() < 1e-9);

        // Ten minutes on with no tick, the reference is too old to say what a day ago was.
        lock(&engine).update(1, vec![btc.clone()], true, T0 + 700_000);
        round(&engine, &provider, T0 + 700_000);
        let quote = book.get(&btc).unwrap();
        assert_eq!(quote.last, Some(110.0));
        assert_eq!(quote.change_percent, None);
    }

    #[test]
    fn a_streamed_market_the_socket_never_answered_has_no_change_from_rest() {
        let (engine, book, provider) = setup();
        *provider.without_reference.lock().unwrap() = true;
        provider.price("ETH-USD", 50.0);
        let eth = id(DataSource::Coinbase, "ETH-USD");
        lock(&engine).update(1, vec![eth.clone()], true, T0);
        round(&engine, &provider, T0 + 6_000);
        let quote = book.get(&eth).unwrap();
        assert_eq!(quote.last, Some(50.0));
        assert_eq!(quote.change, None);
    }

    #[test]
    fn a_reference_is_forgotten_with_its_market() {
        let (engine, _book, _provider) = setup();
        let btc = id(DataSource::Coinbase, "BTC-USD");
        lock(&engine).update(1, vec![btc], true, T0);
        lock(&engine).receive_ticks(vec![tick("BTC-USD", 105.0, Some(100.0))], T0 + 1_000);
        assert!(lock(&engine).remembered_markets() > 0);

        // Nobody asks for it any more: marked idle, then forgotten once the grace has passed.
        let grace = Config::default().idle_grace_ms;
        lock(&engine).update(1, Vec::new(), true, T0 + 10_000);
        lock(&engine).expire_leases(T0 + 10_000 + grace + 1);
        assert_eq!(lock(&engine).remembered_markets(), 0);
    }

    #[test]
    fn each_streamed_source_has_its_own_products_and_takes_only_its_own_ticks() {
        let (engine, book, provider) = setup();
        provider.price("BTC-USDT", 100.0);
        let okx = id(DataSource::Okx, "btc-usdt");
        let coinbase = id(DataSource::Coinbase, "BTC-USD");
        lock(&engine).update(1, vec![okx.clone(), coinbase.clone()], true, T0);
        assert_eq!(
            lock(&engine).stream_products(DataSource::Okx),
            vec![VenueSymbol::new(DataSource::Okx, "BTC-USDT")]
        );
        assert_eq!(
            lock(&engine).stream_products(DataSource::Coinbase),
            vec![VenueSymbol::new(DataSource::Coinbase, "BTC-USD")]
        );

        // A Coinbase tick under an OKX product's name does not reach the OKX market.
        let mut stray = tick("BTC-USDT", 1.0, None);
        stray.source = DataSource::Coinbase;
        let mut own = tick("BTC-USDT", 105.0, Some(100.0));
        own.source = DataSource::Okx;
        lock(&engine).receive_ticks(vec![stray], T0 + 1_000);
        assert!(book.get(&okx).is_none());
        lock(&engine).receive_ticks(vec![own], T0 + 2_000);
        assert_eq!(book.get(&okx).unwrap().last, Some(105.0));
        assert!(book.get(&coinbase).is_none());

        // The socket owns the OKX price: REST waits, and refreshes it after 30 quiet seconds.
        round(&engine, &provider, T0 + 20_000);
        assert!(
            provider
                .calls()
                .iter()
                .all(|call| call.0 != DataSource::Okx)
        );
        round(&engine, &provider, T0 + 33_000);
        assert!(
            provider
                .calls()
                .iter()
                .any(|call| call.0 == DataSource::Okx)
        );
    }

    #[test]
    fn bare_coinbase_symbols_subscribe_under_their_product_id() {
        let (engine, _book, _provider) = setup();
        lock(&engine).update(1, vec![id(DataSource::Coinbase, "eth")], true, T0);
        assert_eq!(
            lock(&engine).stream_products(DataSource::Coinbase),
            vec![VenueSymbol::new(DataSource::Coinbase, "ETH-USD")]
        );
    }

    #[test]
    fn a_socket_that_follows_the_focused_row_streams_that_one_market_and_nothing_without_it() {
        let (engine, _book, provider) = keyed_setup();
        let aapl = id(DataSource::Alpaca, "AAPL");
        let msft = id(DataSource::Alpaca, "MSFT");
        lock(&engine).update(1, vec![aapl.clone(), msft.clone()], true, T0);
        assert!(
            lock(&engine).stream_products(DataSource::Alpaca).is_empty(),
            "no row is selected, so no connection carries anything"
        );

        lock(&engine).set_focus(1, Some(aapl.clone()), T0 + 1);
        assert_eq!(
            lock(&engine).stream_products(DataSource::Alpaca),
            vec![VenueSymbol::new(DataSource::Alpaca, "AAPL")],
            "the selected row alone, not the visible one beside it"
        );
        lock(&engine).set_focus(1, Some(msft.clone()), T0 + 2);
        assert_eq!(
            lock(&engine).stream_products(DataSource::Alpaca),
            vec![VenueSymbol::new(DataSource::Alpaca, "MSFT")],
            "a new selection moves the one subscription"
        );
        lock(&engine).set_focus(1, None, T0 + 3);
        assert!(
            lock(&engine).stream_products(DataSource::Alpaca).is_empty(),
            "deselecting closes the socket's set"
        );

        // The 5s round still asks for every visible row of the source, as for every source polled
        // beside its socket: only the socket is focused.
        lock(&engine).set_focus(1, Some(aapl), T0 + 4);
        round(&engine, &provider, T0 + 4);
        assert!(
            provider
                .calls()
                .iter()
                .any(|(source, symbols)| *source == DataSource::Alpaca
                    && symbols.iter().any(|symbol| symbol == "AAPL")),
            "a tick is no previous close, volume or extended price: {:?}",
            provider.calls()
        );
    }

    #[test]
    fn a_focus_survives_a_republish_and_is_dropped_with_the_row_it_names() {
        let (engine, _book, _provider) = keyed_setup();
        let aapl = id(DataSource::Alpaca, "AAPL");
        let msft = id(DataSource::Alpaca, "MSFT");
        let tsla = id(DataSource::Alpaca, "TSLA");
        lock(&engine).update(1, vec![aapl.clone(), msft.clone()], true, T0);
        lock(&engine).set_focus(1, Some(aapl.clone()), T0 + 1);
        // A new row joins: the sidebar publishes its list again, and AAPL keeps the socket.
        lock(&engine).update(1, vec![aapl.clone(), msft.clone(), tsla], true, T0 + 2);
        assert_eq!(
            lock(&engine).stream_products(DataSource::Alpaca),
            vec![VenueSymbol::new(DataSource::Alpaca, "AAPL")]
        );
        // A filter hides the selected row: it is no focus of a list that does not show it.
        lock(&engine).update(1, vec![msft], true, T0 + 3);
        assert!(lock(&engine).stream_products(DataSource::Alpaca).is_empty());
    }

    #[test]
    fn an_option_contract_is_never_subscribed_to_the_stock_socket() {
        let (engine, _book, _provider) = keyed_setup();
        let contract = id(DataSource::Alpaca, "AAPL261218C00200000");
        lock(&engine).update(1, vec![contract.clone()], true, T0);
        lock(&engine).set_focus(1, Some(contract), T0 + 1);
        assert!(
            lock(&engine).stream_products(DataSource::Alpaca).is_empty(),
            "options are their own stream, which no stock socket carries"
        );
    }

    #[test]
    fn saving_the_alpaca_keys_starts_the_socket_without_a_restart() {
        let rig = Rig::new();
        let provider = FakeProvider::over(&rig);
        let engine = Mutex::new(Engine::new(
            WatchlistQuoteBook::default(),
            Config::default(),
            &provider,
        ));
        let aapl = id(DataSource::Alpaca, "AAPL");
        lock(&engine).update(1, vec![aapl.clone()], true, T0);
        lock(&engine).set_focus(1, Some(aapl), T0 + 1);
        assert!(
            lock(&engine).stream_products(DataSource::Alpaca).is_empty(),
            "no keys, no socket: the row is polled"
        );

        // The keys arrive while the app runs: the next look at the supplies opens the socket.
        rig.credentials.save_alpaca("key-id", "secret");
        lock(&engine).refresh_supplies(&provider, T0 + 2);
        assert_eq!(
            lock(&engine).stream_products(DataSource::Alpaca),
            vec![VenueSymbol::new(DataSource::Alpaca, "AAPL")]
        );
    }

    #[test]
    fn a_market_is_asked_for_by_its_id_whatever_it_was_typed_as() {
        let (engine, _book, provider) = setup();
        for (source, typed, named) in [
            (DataSource::Alpaca, "aapl", "AAPL"),
            (DataSource::Oanda, "eur_usd", "EUR_USD"),
            (DataSource::CoinGecko, "Bitcoin", "bitcoin"),
            (DataSource::Binance, "btc/usdt", "BTCUSDT"),
        ] {
            lock(&engine).update(1, vec![id(source, typed)], true, T0);
            round(&engine, &provider, T0);
            let asked: Vec<_> = provider
                .calls()
                .into_iter()
                .filter(|(asked, _)| *asked == source)
                .flat_map(|(_, symbols)| symbols)
                .collect();
            assert_eq!(asked, [named.to_owned()], "{source:?} {typed}");
        }
    }

    #[test]
    fn dex_pairs_wait_for_their_network_then_batch_by_it() {
        let (engine, book, provider) = setup();
        provider.price("0xabc", 3.0);
        provider
            .chains
            .lock()
            .unwrap()
            .insert("0xabc".to_owned(), "base".to_owned());
        let pair = id(DataSource::DexScreener, "0xabc");
        let lost = id(DataSource::DexScreener, "0xlost");
        lock(&engine).update(1, vec![pair.clone(), lost.clone()], true, T0);

        round(&engine, &provider, T0);
        assert_eq!(
            last(&book, &pair),
            Some(3.0),
            "chain resolved, then priced in the same round"
        );
        let calls = provider.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].1, vec!["0xabc".to_owned()]);
        let lost_quote = book.get(&lost).unwrap();
        assert_eq!(
            lost_quote.note.as_deref(),
            Some("Couldn't find this pair's network")
        );
        // Not asked again this session.
        assert!(lock(&engine).missing_chains().is_empty());
    }

    #[test]
    fn index_charts_are_unsupported_not_polled() {
        let (engine, book, provider) = setup();
        let cmc = id(DataSource::CoinMarketCap, "fear-greed");
        lock(&engine).update(1, vec![cmc.clone()], true, T0);
        round(&engine, &provider, T0);
        assert!(provider.calls().is_empty());
        assert_eq!(book.get(&cmc).unwrap().freshness, Freshness::Unsupported);
    }

    #[test]
    fn large_batches_are_split_to_the_providers_limit() {
        let (engine, _book, provider) = setup();
        let instruments: Vec<InstrumentId> = (0..45)
            .map(|index| id(DataSource::Coinbase, &format!("A{index}-USD")))
            .collect();
        for instrument in &instruments {
            provider.price(&instrument.canonical_symbol(), 1.0);
        }
        lock(&engine).update(1, instruments, true, T0);
        round(&engine, &provider, T0 + 10_000);
        let sizes: Vec<usize> = provider
            .calls()
            .iter()
            .map(|(_, symbols)| symbols.len())
            .collect();
        assert_eq!(sizes, vec![20, 20, 5]);
    }

    #[test]
    fn running_broker_work_is_never_reissued_and_queued_work_rechecks_demand() {
        let (engine, _, provider) = setup();
        let stock = id(DataSource::Ibkr, "NVDA");
        let removed = id(DataSource::Ibkr, "MSFT");
        let mut active = {
            let mut engine = lock(&engine);
            engine.update(1, vec![stock.clone(), removed], true, T0);
            engine.claim_quotes(T0).remove(0)
        };
        let mut guard = lock(&engine);
        guard.update(1, vec![stock.clone()], true, T0 + 1_000);
        assert!(guard.begin_claimed(&mut active));
        assert_eq!(active.requests.len(), 1);
        assert_eq!(active.requests[0].0, stock.key());
        assert!(!guard.begin_claimed(&mut active.clone()));
        let later = T0 + POLL_CLAIM_MS * 2;
        assert!(guard.claim_quotes(later).is_empty());
        guard.apply_claimed(active, &Outcome::from_quotes(HashMap::new()), later);
        let waiting = guard.claim_quotes(later + POLL_CLAIM_MS).remove(0);
        guard.release(1, later + POLL_CLAIM_MS + 1);
        drop(guard);
        fetch_claimed(&engine, provider.as_ref(), waiting, &|| {
            later + POLL_CLAIM_MS + 2
        });
        assert!(provider.calls().is_empty());
        assert!(lock(&engine).in_flight.is_empty());
    }

    #[test]
    fn an_expired_poll_cannot_overwrite_the_retry_or_issue_a_queued_request() {
        let (engine, book, provider) = setup();
        let stock = id(DataSource::Yahoo, "SPY");
        lock(&engine).update(1, vec![stock.clone()], true, T0);
        let old = lock(&engine).claim_quotes(T0).remove(0);
        let retry = T0 + POLL_CLAIM_MS;
        let active = lock(&engine).claim_quotes(retry).remove(0);
        // A job that was only queued when its claim expired never asks the provider.
        fetch_claimed(&engine, provider.as_ref(), old.clone(), &|| retry);
        assert!(provider.calls().is_empty());
        let outcome = |price| {
            Outcome::from_quotes(HashMap::from([(
                "SPY".to_owned(),
                SourceQuote {
                    price,
                    ..Default::default()
                },
            )]))
        };
        lock(&engine).apply_claimed(active, &outcome(105.0), retry + 1);
        lock(&engine).apply_claimed(old, &outcome(101.0), retry + 2);
        assert_eq!(last(&book, &stock), Some(105.0));
    }

    #[test]
    fn an_expired_formula_cannot_release_the_replacement_claim() {
        let (engine, book, provider) = setup();
        let formula = id(DataSource::Formula, "BINANCE:ETHUSDT/BINANCE:BTCUSDT");
        provider.price(&formula.symbol, 0.4);
        lock(&engine).update(1, vec![formula.clone()], true, T0);
        let old = lock(&engine).claim_formulas(T0).remove(0);
        let retry = T0 + FORMULA_CLAIM_MS;
        let active = lock(&engine).claim_formulas(retry).remove(0);
        fetch_claimed(&engine, provider.as_ref(), old, &|| retry);
        assert!(provider.calls().is_empty());
        fetch_claimed(&engine, provider.as_ref(), active, &|| retry + 1);
        assert_eq!(last(&book, &formula), Some(0.4));
    }

    #[test]
    fn ibkr_continuous_futures_neither_poll_nor_stream_but_a_dated_future_can() {
        let (engine, book, _) = setup();
        let history = id(DataSource::Ibkr, "ES@CME.USD.CONTFUT.12345");
        let dated = id(DataSource::Ibkr, "ES@CME.USD.FUT.12346");
        assert!(history.source.is_continuous_future(&history.symbol));
        let mut engine = lock(&engine);
        engine.update(1, vec![history.clone(), dated.clone()], true, T0);
        engine.set_focus(1, Some(history.clone()), T0);
        let row = book.get(&history).expect("reason in the watchlist");
        assert_eq!(row.freshness, Freshness::Unsupported);
        assert!(row.note.is_some() && row.last.is_none());
        let planned = engine.plan(T0);
        assert_eq!(planned.len(), 1);
        assert_eq!(planned[0].requests.len(), 1);
        assert_eq!(planned[0].requests[0].0, dated.key());
        // Exercise a socket supply as well as IBKR's normal polling path.
        engine.supplies.insert(history.listing(), Supply::Streamed);
        engine.named_only.insert(DataSource::Ibkr, false);
        engine.reconcile(T0 + 1_000);
        assert_eq!(
            engine.stream_products(DataSource::Ibkr),
            [dated.venue_symbol()]
        );
        assert!(!engine.stream_subscribed_at.contains_key(&history.key()));
        assert!(
            engine
                .plan(T0 + 120_000)
                .iter()
                .flat_map(|b| &b.requests)
                .all(|(key, _)| *key != history.key())
        );
    }

    #[test]
    fn pages_retain_quotes_without_streaming_and_leave_alerts_live() {
        let (engine, book, _provider) = setup();
        let a = id(DataSource::Coinbase, "BTC-USD");
        let b = id(DataSource::Coinbase, "ETH-USD");
        let mut e = lock(&engine);
        e.update_pages(
            1,
            vec![a.clone()],
            OtherPages::new(&[], std::slice::from_ref(&b)),
            T0,
        );
        e.publish(
            &b.key(),
            WatchlistQuote {
                last: Some(7.0),
                timestamp_ms: Some(T0),
                ..Default::default()
            },
        );
        e.config.idle_grace_ms = 1;
        for at in [T0 + 5000, T0 + 10000] {
            e.update_pages(
                1,
                vec![a.clone()],
                OtherPages::new(&[], std::slice::from_ref(&b)),
                at,
            );
            assert!(
                e.plan(at)
                    .iter()
                    .flat_map(|p| &p.requests)
                    .all(|(key, _)| key != &b.key())
            );
        }
        assert_eq!(book.get(&b).unwrap().timestamp_ms, Some(T0));
        assert_eq!(e.stream_products(DataSource::Coinbase), [a.venue_symbol()]);
        assert_eq!(e.subscriber_count(&b), 0);
        e.update(2, vec![b.clone()], true, T0 + 10000);
        e.update_pages(
            1,
            vec![a.clone()],
            OtherPages::new(std::slice::from_ref(&b), &[]),
            T0 + 10000,
        );
        assert_eq!(e.stream_products(DataSource::Coinbase).len(), 2);
        assert_eq!(e.subscriber_count(&b), 1);
        assert!(e.expire_leases(T0 + 14000));
        assert_eq!(e.stream_products(DataSource::Coinbase), [b.venue_symbol()]);
        e.release(2, T0 + 16000);
        e.expire_leases(T0 + 22000);
        assert!(book.get(&b).is_none());
    }

    #[test]
    fn live_sort_rotates_snapshots_after_live_demand_and_respects_backoff() {
        let (engine, book, provider) = setup();
        let shown = id(DataSource::Ibkr, "ZZZ");
        let other = [id(DataSource::Ibkr, "BBB"), id(DataSource::Ibkr, "AAA")];
        let ask = |at| {
            let mut e = lock(&engine);
            e.update_pages(1, vec![shown.clone()], OtherPages::new(&other, &[]), at);
            e.claim_quotes(at)
        };
        provider.price("AAA", 90.0);
        provider.price("BBB", 80.0);
        provider.price("ZZZ", 5.0);
        let first = ask(T0).pop().unwrap();
        assert_eq!(
            first
                .requests
                .iter()
                .map(|(key, _)| key.clone())
                .collect::<Vec<_>>(),
            [shown.key(), other[1].key(), other[0].key()]
        );
        fetch_claimed(&engine, provider.as_ref(), first, &|| T0);
        assert_eq!(last(&book, &other[1]), Some(90.0));
        assert_eq!(last(&book, &other[0]), Some(80.0));
        assert!(ask(T0 + 5000).is_empty());
        let second = ask(T0 + 15000).pop().unwrap();
        assert_eq!(second.requests[0].0, shown.key());
        *lock(&provider.limit_after) = Some(1);
        fetch_claimed(&engine, provider.as_ref(), second, &|| T0 + 15000);
        assert!(book.get(&shown).unwrap().waiting_for_line);
        assert_eq!(last(&book, &shown), Some(5.0));
        assert!(ask(T0 + 29000).is_empty());
        let third = ask(T0 + 30000).pop().unwrap();
        assert_eq!(third.requests[0].0, shown.key());
        // An old page waiting for its worker may no longer be on screen.
        lock(&engine).update_leased(1, vec![], false, T0 + 30001);
        fetch_claimed(&engine, provider.as_ref(), third, &|| T0 + 30001);
        assert_eq!(provider.calls().len(), 2);
    }

    /// A live sort is only right once every row has a price: a long list has to come round in a
    /// few turns, while no round asks a provider for more than it takes at once.
    #[test]
    fn a_long_list_is_sampled_whole_in_a_few_turns() {
        let (engine, book, provider) = setup();
        let rows: Vec<_> = (0..100)
            .map(|n| id(DataSource::Ibkr, &format!("T{n:03}")))
            .collect();
        for row in &rows {
            provider.price(row.symbol.as_str(), 1.0);
        }
        // One that never answers must not hold the others up.
        lock(&provider.prices).remove("T050");
        for turn in 0..5 {
            let at = T0 + turn * 15_000;
            lock(&engine).update_pages(
                1,
                rows[..10].to_vec(),
                OtherPages::new(&rows[10..], &[]),
                at,
            );
            round(&engine, &provider, at);
        }
        let without: Vec<_> = rows
            .iter()
            .filter(|row| last(&book, row).is_none())
            .map(|row| row.symbol.to_string())
            .collect();
        assert_eq!(without, ["T050"]);
        let most = provider.calls().iter().map(|call| call.1.len()).max();
        assert!(most <= Some(10 + 24), "{most:?}");
        assert!(lock(&engine).in_flight.is_empty());
    }

    /// "Waiting for a line" is what the provider said, not a guess from a missing answer.
    #[test]
    fn a_row_waits_for_a_line_only_when_the_provider_says_so() {
        let (engine, book, provider) = setup();
        let rows = ["AAA", "NONE", "LATE"].map(|symbol| id(DataSource::Ibkr, symbol));
        provider.price("AAA", 1.0);
        lock(&provider.waiting).insert("LATE".to_owned());
        lock(&engine).update(1, rows.to_vec(), true, T0);
        round(&engine, &provider, T0);
        let waits = |row: &InstrumentId| book.get(row).is_some_and(|q| q.waiting_for_line);
        assert_eq!(rows.each_ref().map(waits), [false, false, true]);
    }

    #[test]
    fn a_lost_sample_can_be_reclaimed_but_a_running_one_cannot() {
        let (engine, _, _) = setup();
        let hidden = [id(DataSource::Ibkr, "AAA")];
        let mut e = lock(&engine);
        let renew =
            |e: &mut Engine, at| e.update_pages(1, vec![], OtherPages::new(&hidden, &[]), at);
        renew(&mut e, T0);
        let mut lost = e.claim_quotes(T0).remove(0);
        let again = T0 + POLL_CLAIM_MS;
        renew(&mut e, again);
        let mut retry = e.claim_quotes(again).remove(0);
        assert!(!e.begin_claimed(&mut lost));
        assert!(e.begin_claimed(&mut retry));
        renew(&mut e, again + POLL_CLAIM_MS);
        assert!(e.claim_quotes(again + POLL_CLAIM_MS).is_empty());
    }

    #[test]
    fn a_streamed_market_is_sampled_without_subscribing_its_other_page() {
        let (engine, book, provider) = setup();
        let shown = id(DataSource::Coinbase, "BTC-USD");
        let hidden = id(DataSource::Coinbase, "ETH-USD");
        provider.price("ETH-USD", 27.0);
        lock(&engine).update_pages(
            1,
            vec![shown.clone()],
            OtherPages::new(std::slice::from_ref(&hidden), &[]),
            T0,
        );
        round(&engine, &provider, T0);
        assert_eq!(last(&book, &hidden), Some(27.0));
        assert_eq!(
            lock(&engine).stream_products(shown.source),
            [shown.venue_symbol()]
        );
        assert_eq!(lock(&engine).subscriber_count(&hidden), 0);
        // The stream can need a fallback at five seconds. Its off-page
        // neighbour still has to wait for the full sample interval.
        let mut e = lock(&engine);
        e.update_pages(
            1,
            vec![shown],
            OtherPages::new(std::slice::from_ref(&hidden), &[]),
            T0 + 5_000,
        );
        assert!(
            e.plan(T0 + 5_000)
                .iter()
                .flat_map(|p| &p.requests)
                .all(|(key, _)| key != &hidden.key())
        );
    }

    #[test]
    fn in_flight_prevents_duplicate_dispatch_and_ibkr_orders_focused_chart_first() {
        let (engine, _book, provider) = setup();
        let a = id(DataSource::Ibkr, "AAA");
        let b = id(DataSource::Ibkr, "ZZZ");
        let focus = id(DataSource::Ibkr, "MMM");
        for sym in ["AAA", "ZZZ", "MMM"] {
            provider.price(sym, 10.0);
        }
        {
            let mut e = lock(&engine);
            e.update(1, vec![a, b, focus.clone()], true, T0);
            e.set_focus(1, Some(focus.clone()), T0);
        }
        let first = lock(&engine).claim_quotes(T0);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].listing.source, DataSource::Ibkr);
        assert_eq!(first[0].requests[0].0, focus.key());
        // Duplicate plan while still in flight returns nothing.
        assert!(lock(&engine).plan(T0 + 1_000).is_empty());
        // Once the claim window expires, it can be dispatched again.
        let retried = lock(&engine).claim_quotes(T0 + POLL_CLAIM_MS);
        assert_eq!(retried.len(), 1);
        // Completing the batch clears in_flight immediately.
        let outcome = Outcome {
            quotes: HashMap::new(),
            failed: Vec::new(),
            rejected: HashSet::new(),
            complete: true,
            waiting: HashSet::new(),
        };
        // The old worker finishing after its timeout must leave the new worker in charge.
        lock(&engine).apply_claimed(first[0].clone(), &outcome, T0 + POLL_CLAIM_MS);
        assert!(
            lock(&engine)
                .claim_quotes(T0 + POLL_CLAIM_MS + 5_000)
                .is_empty()
        );
        lock(&engine).apply_claimed(retried[0].clone(), &outcome, T0 + POLL_CLAIM_MS);
        assert!(!lock(&engine).in_flight.contains_key(&retried[0].listing));
    }

    #[test]
    fn a_perpetual_tick_clears_only_the_perpetual_listings_error_and_backoff() {
        let (engine, _book, _provider) = setup();
        let spot = id(DataSource::Bitget, "BTCUSDT");
        let perp = id(DataSource::Bitget, "BTCUSDT.P");
        assert!(!DataSource::Bitget.polls_beside_its_stream());
        {
            let mut e = lock(&engine);
            e.update(1, vec![spot.clone(), perp.clone()], true, T0);
            for listing in [spot.listing(), perp.listing()] {
                e.sources.insert(
                    listing,
                    SourceState {
                        last_error: Some("rate limited".to_owned()),
                        next_allowed_ms: T0 + 60_000,
                        ..SourceState::default()
                    },
                );
            }
            e.receive_ticks(
                vec![StreamTick {
                    source: DataSource::Bitget,
                    product_id: "BTCUSDT.P".to_owned(),
                    quote: SourceQuote {
                        price: 100.0,
                        previous_day_price: Some(99.0),
                        ..SourceQuote::default()
                    },
                }],
                T0 + 1_000,
            );
        }
        let e = lock(&engine);
        let spot_state = &e.sources[&spot.listing()];
        let perp_state = &e.sources[&perp.listing()];
        assert_eq!(perp_state.last_error, None);
        assert_eq!(perp_state.next_allowed_ms, i64::MIN);
        assert_eq!(spot_state.last_error.as_deref(), Some("rate limited"));
        assert_eq!(spot_state.next_allowed_ms, T0 + 60_000);
    }
}
