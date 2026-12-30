//! Candle fetching behind the portfolio value chart: the daily history rebuild and the 1D
//! chart's intraday replay. The arithmetic is `model::portfolio::history`; this is the
//! blocking provider boundary and the worker bookkeeping around it.
//!
//! Both run on `service::work_queue` threads and report over `mpsc` channels the UI drains each
//! frame, like the quote feed.

use crate::model::portfolio::accounting::{holdings, unique_assets};
use crate::model::portfolio::gaps::{HistoryGap, KeyState, UnpricedHistory};
use crate::model::portfolio::history::{
    DAY_MS, IntradayBars, LOOKBACK_MS, RebuiltHistory, build_snapshots, intraday_snapshots,
    intraday_uses_only_currency, sum_intraday, transactions_fingerprint,
};
use crate::model::portfolio::{
    Portfolio, PortfolioAsset, PortfolioCurrency, PortfolioSnapshot, PortfolioTransaction,
};
use crate::service::keychain::key_standing;
use crate::service::notify::Notify;
use crate::service::portfolio::daily::{Daily, daily_candles};
use crate::service::portfolio::quotes::PortfolioFxRates;
use local_charts_market_core::Kline;
use local_charts_market_core::lock::lock;
use local_charts_market_core::{DataSource, Timeframe};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

/// Providers are asked about this many assets at once.
const PARALLEL_FETCHES: usize = 6;
/// A rebuild that could not be stored, or that found the ledger unreadable, waits this long
/// before the next attempt.
const RETRY_MS: i64 = 60_000;
/// Fresh enough that a 1D refresh reuses the candles it already has.
const INTRADAY_FRESH_MS: i64 = 5 * 60 * 1_000;

/// The last day of fine candles. Alpaca has no 15-minute timeframe, so it is sampled hourly.
pub(super) fn intraday_bars(asset: &PortfolioAsset) -> Option<IntradayBars> {
    let hourly = asset.source == DataSource::Alpaca;
    let (timeframe, limit, span_ms) = if hourly {
        (Timeframe::HOUR_1, 48, 3_600_000)
    } else {
        (Timeframe::MINUTE_15, 120, 900_000)
    };
    let mut bars =
        crate::service::fetch_current(asset.source, asset.market_symbol(), timeframe, limit)
            .ok()?;
    if bars.is_empty() {
        return None;
    }
    bars.sort_by_key(|bar| bar.open_time);
    Some(IntradayBars { bars, span_ms })
}

/// Runs `fetch` for every asset, a few at a time, collecting what came back.
pub(crate) fn fetch_all<T: Send>(
    assets: &[PortfolioAsset],
    fetch: impl Fn(&PortfolioAsset) -> Option<T> + Sync,
) -> HashMap<String, T> {
    let mut result = HashMap::new();
    for chunk in assets.chunks(PARALLEL_FETCHES) {
        std::thread::scope(|scope| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|asset| {
                    let fetch = &fetch;
                    (asset.key.clone(), scope.spawn(move || fetch(asset)))
                })
                .collect();
            for (key, handle) in handles {
                if let Some(value) = handle.join().ok().flatten() {
                    result.insert(key, value);
                }
            }
        });
    }
    result
}

// MARK: Daily rebuild

/// A finished rebuild. `history` is `None` only when the ledger could not be replayed, so the
/// caller keeps the history as it is and tries again later instead of storing a column of zeros. A
/// rebuild that could not price any asset says so in `history` (no snapshots, and why), and what it
/// could not price is in its gaps, which the ledger keeps so the stretch is asked for again when
/// that may help, after a restart too.
pub struct HistoryResult {
    pub portfolio_id: u64,
    pub history: Option<RebuiltHistory>,
    /// [`transactions_fingerprint`] of the transactions it was computed from: the result is
    /// stored only while the portfolio still has exactly these.
    pub basis: u64,
}

/// Rebuilds portfolios' daily history off the UI thread.
pub struct HistoryRebuilder {
    sender: Sender<HistoryResult>,
    receiver: Receiver<HistoryResult>,
    in_flight: HashSet<u64>,
    retry_after: HashMap<u64, i64>,
}

impl Default for HistoryRebuilder {
    fn default() -> Self {
        let (sender, receiver) = channel();
        Self {
            sender,
            receiver,
            in_flight: HashSet::new(),
            retry_after: HashMap::new(),
        }
    }
}

impl HistoryRebuilder {
    pub fn is_rebuilding(&self, portfolio_id: u64) -> bool {
        self.in_flight.contains(&portfolio_id)
    }

    /// Whether a rebuild may start for this portfolio now.
    pub fn can_start(&self, portfolio_id: u64, now_ms: i64) -> bool {
        !self.in_flight.contains(&portfolio_id)
            && self
                .retry_after
                .get(&portfolio_id)
                .is_none_or(|after| now_ms >= *after)
    }

    /// The moment after `now_ms` at which a rebuild of `portfolio_id` that is held back may start
    /// again.
    pub fn next_start(&self, portfolio_id: u64, now_ms: i64) -> Option<i64> {
        self.retry_after
            .get(&portfolio_id)
            .copied()
            .filter(|after| *after > now_ms)
    }

    /// Holds back the next rebuild of `portfolio_id` for a while, after its result could not be
    /// stored.
    pub fn defer(&mut self, portfolio_id: u64, now_ms: i64) {
        self.retry_after.insert(portfolio_id, now_ms + RETRY_MS);
    }

    /// Finished rebuilds, with their bookkeeping settled.
    pub fn poll(&mut self, now_ms: i64) -> Vec<HistoryResult> {
        let finished: Vec<HistoryResult> = self.receiver.try_iter().collect();
        for result in &finished {
            self.in_flight.remove(&result.portfolio_id);
            if result.history.is_none() {
                self.defer(result.portfolio_id, now_ms);
            } else {
                self.retry_after.remove(&result.portfolio_id);
            }
        }
        finished
    }

    /// Starts rebuilding `portfolio`'s history from `from`. `transactions` are its own, and
    /// `previous` is the mark its stored history has; `keys` says how the key a source needs
    /// stands.
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &mut self,
        notify: impl Into<Notify>,
        portfolio: &Portfolio,
        transactions: Vec<PortfolioTransaction>,
        previous: Option<UnpricedHistory>,
        from: i64,
        now_ms: i64,
        zone: fn(i64) -> i64,
        keys: fn(DataSource) -> Option<KeyState>,
        fx: Arc<dyn PortfolioFxRates>,
    ) {
        self.in_flight.insert(portfolio.id);
        let sender = self.sender.clone();
        let notify = notify.into();
        let portfolio_id = portfolio.id;
        let base = portfolio.base_currency;
        crate::service::work_queue::submit(move || {
            let result = rebuild(
                portfolio_id,
                base,
                &transactions,
                previous.as_ref(),
                from,
                now_ms,
                zone,
                keys,
                &*fx,
                &daily_candles,
            );
            let _ = sender.send(result);
            notify.notify();
        });
    }
}

/// An asset's daily candles from a start time through now, or why there are none.
type Candles<'a> = &'a (dyn Fn(&PortfolioAsset, i64, i64) -> Result<Daily, HistoryGap> + Sync);

/// Rebuilds one portfolio's daily history. `candles` fetches an asset's daily candles from
/// `from` (a function, so a test can serve its own). Candles quoted in another currency than
/// the portfolio's are converted at each day's rate, as the live valuation converts.
///
/// Asking again for the stretch `previous` describes, the day it was built, does not ask the venue
/// again about an asset it was found not to list (see [`UnpricedHistory::standing_unlisted`]): its
/// days are valued without it, as before. A new day asks. `keys` says how the key a source needs
/// stands, read before any candle is asked for so a key saved meanwhile is still found to be new.
#[allow(clippy::too_many_arguments)]
fn rebuild(
    portfolio_id: u64,
    base: PortfolioCurrency,
    transactions: &[PortfolioTransaction],
    previous: Option<&UnpricedHistory>,
    from: i64,
    now_ms: i64,
    zone: fn(i64) -> i64,
    keys: fn(DataSource) -> Option<KeyState>,
    fx: &dyn PortfolioFxRates,
    candles: Candles<'_>,
) -> HistoryResult {
    let basis = transactions_fingerprint(transactions);
    let nothing = HistoryResult {
        portfolio_id,
        history: None,
        basis,
    };
    // A ledger that cannot be replayed would come out as a column of zeros. Keep the history as
    // it is and look again later, once the transactions are fixed.
    let own_ids = HashSet::from([portfolio_id]);
    if holdings(transactions, &own_ids, None, &HashMap::new(), 0).is_err() {
        return nothing;
    }
    let Ok(held_at_start) = holdings(transactions, &own_ids, Some(from), &HashMap::new(), 0) else {
        return nothing;
    };
    // Only an asset held at some point of the stretch, at its start or bought within it, has days to
    // price: what was sold before it costs a request for nothing and says nothing about the
    // stretch if it cannot be had.
    let assets: Vec<PortfolioAsset> = unique_assets(transactions)
        .into_iter()
        .filter(|asset| {
            held_at_start.iter().any(|held| held.asset.key == asset.key)
                || transactions.iter().any(|tx| {
                    tx.asset.key == asset.key && tx.timestamp > from && tx.timestamp <= now_ms
                })
        })
        .collect();
    let standing = previous
        .map(|mark| mark.standing_unlisted(from, basis, now_ms, zone))
        .unwrap_or_default();
    let key_states: HashMap<DataSource, KeyState> = assets
        .iter()
        .filter_map(|asset| Some((asset.source, keys(asset.source)?)))
        .collect();
    let to_ask: Vec<PortfolioAsset> = assets
        .iter()
        .filter(|asset| !standing.contains(&asset.key))
        .cloned()
        .collect();
    let mut fetched = fetch_all(&to_ask, |asset| {
        Some(candles(asset, from, now_ms).and_then(|daily| in_base(daily, asset, base, fx)))
    });
    let first_held = |asset: &PortfolioAsset| {
        transactions
            .iter()
            .filter(|tx| tx.asset.key == asset.key)
            .map(|tx| tx.timestamp)
            .min()
    };
    let mut bars: HashMap<String, Vec<Kline>> = HashMap::new();
    let mut gaps: BTreeMap<String, HistoryGap> = BTreeMap::new();
    let mut priced_from: BTreeMap<String, i64> = BTreeMap::new();
    // An asset whose candles begin after the days it is needed leaves those days' values without
    // it: they are points flagged incomplete, and the gap says the day its candles begin.
    for asset in &assets {
        if standing.contains(&asset.key) {
            gaps.insert(asset.key.clone(), HistoryGap::NotListed);
            continue;
        }
        let outcome = fetched
            .remove(&asset.key)
            .unwrap_or(Err(HistoryGap::Unreachable));
        let daily = match outcome {
            Ok(daily) => daily,
            Err(gap) => {
                gaps.insert(asset.key.clone(), gap);
                continue;
            }
        };
        let first_bar = daily.bars.first().map(|bar| bar.open_time);
        let needed = first_held(asset).map(|held| held.max(from));
        if let (Some(first_bar), Some(needed)) = (first_bar, needed)
            && first_bar > needed + LOOKBACK_MS + DAY_MS
        {
            gaps.insert(
                asset.key.clone(),
                daily.shortened.unwrap_or(HistoryGap::StartsLate),
            );
            priced_from.insert(asset.key.clone(), first_bar);
        }
        bars.insert(asset.key.clone(), daily.bars);
    }
    let priced: BTreeSet<String> = bars.keys().cloned().collect();
    let waiting_for_keys = assets
        .iter()
        .filter(|asset| {
            gaps.get(&asset.key)
                .is_some_and(|gap| gap.retry().waits_for_keys())
        })
        .filter_map(|asset| Some((asset.source, *key_states.get(&asset.source)?)))
        .collect();
    // Nothing of what the stretch holds could be priced: the stored points stay, and the gaps are
    // all there is to say. With nothing held in it, the value really is zero.
    let snapshots = (assets.is_empty() || !bars.is_empty()).then(|| {
        build_snapshots(
            portfolio_id,
            transactions,
            &assets,
            &bars,
            from,
            now_ms,
            zone,
        )
    });
    HistoryResult {
        portfolio_id,
        history: Some(RebuiltHistory {
            portfolio_id,
            from,
            through: now_ms,
            run: key_standing::run(),
            snapshots,
            gaps,
            priced_from,
            priced,
            keys: waiting_for_keys,
        }),
        basis,
    }
}

/// `daily` priced in the portfolio's currency `base`, each candle at its own day's rate. Not one
/// day with a rate means the exchange rates could not be had, which may pass.
fn in_base(
    daily: Daily,
    asset: &PortfolioAsset,
    base: PortfolioCurrency,
    fx: &dyn PortfolioFxRates,
) -> Result<Daily, HistoryGap> {
    if asset.quote_currency == base {
        return Ok(daily);
    }
    let bars = in_currency(daily.bars, asset.quote_currency, base, fx);
    if bars.is_empty() {
        return Err(HistoryGap::Unreachable);
    }
    Ok(Daily { bars, ..daily })
}

/// `series` priced in `to` instead of `from_currency`, each candle at its own day's rate. A day
/// with no rate has no candle: the asset goes unpriced for it rather than at a wrong price.
fn in_currency(
    series: Vec<Kline>,
    from_currency: PortfolioCurrency,
    to: PortfolioCurrency,
    fx: &dyn PortfolioFxRates,
) -> Vec<Kline> {
    let dates: Vec<i64> = series.iter().map(|bar| bar.open_time).collect();
    let rates = fx.conversions(from_currency, to, &dates);
    series
        .into_iter()
        .filter_map(|bar| {
            let rate = rates.get(&bar.open_time)?.as_ref().ok()?.rate;
            Some(Kline {
                open: bar.open * rate,
                high: bar.high * rate,
                low: bar.low * rate,
                close: bar.close * rate,
                ..bar
            })
        })
        .collect()
}

// MARK: Intraday

/// The inputs an intraday series is computed from; a change in any of them recomputes it.
#[derive(Clone, Debug)]
pub struct IntradayRequest {
    /// Portfolios in scope with their base currency.
    pub portfolios: Vec<(u64, PortfolioCurrency)>,
    pub reporting_currency: PortfolioCurrency,
    /// The scope's transactions, already in the reporting currency.
    pub transactions: Arc<Vec<PortfolioTransaction>>,
}

impl IntradayRequest {
    /// Whether this is `other`. Transactions that say the same at another address take the place
    /// of the ones held, so the next frame does not read both again.
    fn is(&mut self, other: &Self) -> bool {
        if self.portfolios != other.portfolios
            || self.reporting_currency != other.reporting_currency
        {
            return false;
        }
        if Arc::ptr_eq(&self.transactions, &other.transactions) {
            return true;
        }
        let equal = self.transactions == other.transactions;
        if equal {
            self.transactions = Arc::clone(&other.transactions);
        }
        equal
    }

    /// Whether there is a series at all: the replay values dollar portfolios holding only
    /// dollar-quoted assets during the trailing 24-hour window.
    fn is_replayable(&self, now_ms: i64) -> bool {
        !self.portfolios.is_empty()
            && self.portfolios.iter().all(|(id, base)| {
                *base == PortfolioCurrency::Usd
                    && intraday_uses_only_currency(
                        &self.transactions,
                        *id,
                        PortfolioCurrency::Usd,
                        now_ms,
                    )
            })
    }

    /// The assets whose candles the series is made from.
    fn wanted(&self) -> Vec<PortfolioAsset> {
        unique_assets(&self.transactions)
            .into_iter()
            .filter(|asset| asset.quote_currency == PortfolioCurrency::Usd)
            .collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TxWindow {
    bucket: i64,
    prev_tx: Option<i64>,
    next_tx: Option<i64>,
}

impl TxWindow {
    fn of(request: &IntradayRequest, now_ms: i64, bucket: i64) -> Self {
        let mut prev_tx: Option<i64> = None;
        let mut next_tx: Option<i64> = None;
        for tx in request.transactions.iter() {
            let at = tx.timestamp;
            if at <= now_ms {
                prev_tx = Some(prev_tx.map_or(at, |prev| prev.max(at)));
            } else {
                next_tx = Some(next_tx.map_or(at, |next| next.min(at)));
            }
        }
        Self {
            bucket,
            prev_tx,
            next_tx,
        }
    }

    fn contains(self, now_ms: i64, bucket: i64) -> bool {
        self.bucket == bucket && self.contains_tx(now_ms)
    }

    fn contains_tx(self, now_ms: i64) -> bool {
        self.prev_tx.is_none_or(|t| now_ms >= t) && self.next_tx.is_none_or(|t| now_ms < t)
    }

    /// Whether points computed in `self` remain valid to display while refreshing for `(now_ms, bucket)`:
    /// never after a backward clock jump or after crossing any transaction boundary.
    fn allows_display(self, now_ms: i64, bucket: i64) -> bool {
        bucket >= self.bucket && self.contains_tx(now_ms)
    }
}

#[derive(Default)]
struct IntradayState {
    bars: HashMap<String, (i64, IntradayBars)>,
    in_flight: HashSet<String>,
    /// The series for `computed_for`, the transaction-bounded 30-minute window it was computed
    /// in, and whether that request is replayable (cached so repeated frames skip full-history
    /// replay under lock while still re-checking when `now_ms` crosses any trade forward or back).
    points: Arc<Vec<PortfolioSnapshot>>,
    computed_for: Option<(IntradayRequest, TxWindow, bool)>,
    /// Cached `is_replayable(now_ms)` result while background refresh is in flight.
    checked_replayable: Option<(IntradayRequest, TxWindow, bool)>,
    /// The keys of [`IntradayRequest::wanted`] of the transactions they were found for.
    wanted: Option<(Arc<Vec<PortfolioTransaction>>, Vec<String>)>,
    working: bool,
}

/// The last 24 hours of portfolio value at 30-minute spacing, for the 1D chart. Empty when the
/// selection can't be replayed (a non-USD portfolio, non-USD holdings in the window, or no candles
/// yet), so callers fall back to the daily history.
#[derive(Clone, Default)]
pub struct IntradayFeed {
    state: Arc<Mutex<IntradayState>>,
}

impl IntradayState {
    /// Whether an asset of `request` has no candles yet, or old ones, and nobody is fetching them.
    fn needs_bars(&mut self, request: &IntradayRequest, now_ms: i64) -> bool {
        let known = self
            .wanted
            .take()
            .filter(|(of, _)| Arc::ptr_eq(of, &request.transactions));
        let (_, keys) = self.wanted.insert(known.unwrap_or_else(|| {
            let keys = request.wanted().into_iter().map(|asset| asset.key);
            (Arc::clone(&request.transactions), keys.collect())
        }));
        keys.iter().any(|key| {
            !self.in_flight.contains(key)
                && self
                    .bars
                    .get(key)
                    .is_none_or(|(fetched, _)| now_ms - fetched >= INTRADAY_FRESH_MS)
        })
    }
}

impl IntradayFeed {
    #[cfg(test)]
    pub(crate) fn is_working(&self) -> bool {
        lock(&self.state).working
    }

    /// The current series, kicking off a fetch/recompute when it is stale. Call every frame
    /// while the 1D range is showing.
    pub fn points(
        &self,
        notify: impl Into<Notify>,
        request: &IntradayRequest,
        fx: &Arc<dyn PortfolioFxRates>,
        now_ms: i64,
    ) -> Arc<Vec<PortfolioSnapshot>> {
        let bucket = now_ms.div_euclid(crate::model::portfolio::history::INTRADAY_STEP_MS);
        let mut state = lock(&self.state);
        let (up_to_date, cached_replayable, can_display_cached) =
            if let Some((computed, window, replayable)) = &mut state.computed_for {
                let same = computed.is(request);
                if same && window.contains(now_ms, bucket) {
                    (true, Some(*replayable), true)
                } else {
                    (false, None, same && window.allows_display(now_ms, bucket))
                }
            } else {
                (false, None, false)
            };
        let replayable = match cached_replayable {
            Some(replayable) => replayable,
            None => {
                if let Some((checked, window, crep)) = &mut state.checked_replayable
                    && window.contains(now_ms, bucket)
                    && checked.is(request)
                {
                    *crep
                } else {
                    let value = request.is_replayable(now_ms);
                    state.checked_replayable = Some((
                        request.clone(),
                        TxWindow::of(request, now_ms, bucket),
                        value,
                    ));
                    value
                }
            }
        };
        // Candles nothing is made from are never fetched, so waiting for them would never end.
        let needs_bars = replayable && state.needs_bars(request, now_ms);
        if !state.working && (!up_to_date || needs_bars) {
            state.working = true;
            let shared = Arc::clone(&self.state);
            let request = request.clone();
            let fx = Arc::clone(fx);
            let notify = notify.into();
            crate::service::work_queue::submit(move || {
                refresh(&shared, &request, fx.as_ref(), now_ms, bucket);
                notify.notify();
            });
        }
        if replayable && can_display_cached {
            Arc::clone(&state.points)
        } else {
            Arc::default()
        }
    }
}

fn refresh(
    shared: &Mutex<IntradayState>,
    request: &IntradayRequest,
    fx: &dyn PortfolioFxRates,
    now_ms: i64,
    bucket: i64,
) {
    let window = TxWindow::of(request, now_ms, bucket);
    if !request.is_replayable(now_ms) {
        let mut state = lock(shared);
        state.points = Arc::default();
        state.computed_for = Some((request.clone(), window, false));
        state.checked_replayable = Some((request.clone(), window, false));
        state.working = false;
        return;
    }

    let wanted: Vec<PortfolioAsset> = request
        .wanted()
        .into_iter()
        .filter(|asset| {
            let state = lock(shared);
            !state.in_flight.contains(&asset.key)
                && state
                    .bars
                    .get(&asset.key)
                    .is_none_or(|(fetched, _)| now_ms - fetched >= INTRADAY_FRESH_MS)
        })
        .collect();
    lock(shared)
        .in_flight
        .extend(wanted.iter().map(|asset| asset.key.clone()));
    let fetched = fetch_all(&wanted, intraday_bars);
    {
        let mut state = lock(shared);
        for asset in &wanted {
            state.in_flight.remove(&asset.key);
        }
        // A failed fetch is remembered as no candles, so it is retried after the freshness
        // window rather than on every frame.
        for asset in &wanted {
            let bars = fetched.get(&asset.key).cloned().unwrap_or_default();
            state.bars.insert(asset.key.clone(), (now_ms, bars));
        }
    }

    let bars: HashMap<String, IntradayBars> = lock(shared)
        .bars
        .iter()
        .map(|(key, (_, bars))| (key.clone(), bars.clone()))
        .collect();
    let rate = if request.reporting_currency == PortfolioCurrency::Usd {
        Some(1.0)
    } else {
        fx.conversion(PortfolioCurrency::Usd, request.reporting_currency, None)
            .ok()
            .map(|conversion| conversion.rate)
    };
    let series: Vec<Vec<PortfolioSnapshot>> = match rate {
        Some(rate) => request
            .portfolios
            .iter()
            .map(|(id, _)| intraday_snapshots(&request.transactions, *id, &bars, rate, now_ms))
            .collect(),
        None => Vec::new(),
    };
    let points = match series.len() {
        0 => Vec::new(),
        1 => series.into_iter().next().unwrap_or_default(),
        _ => sum_intraday(&series),
    };
    let points = if points.iter().any(|point| !point.is_complete) {
        Vec::new()
    } else {
        points
    };
    let mut state = lock(shared);
    state.points = Arc::new(points);
    state.computed_for = Some((request.clone(), window, true));
    state.checked_replayable = Some((request.clone(), window, true));
    state.working = false;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::portfolio::gaps::{Doubt, RETRY_FIRST_MS};
    use crate::model::portfolio::history::rebuild_start_fresh;
    use crate::model::portfolio::ledger::PortfolioLedger;
    use crate::model::portfolio::{
        PortfolioLedgerSnapshot, PortfolioSource, PortfolioTransactionType,
    };
    use crate::service::fx::Conversion;
    use HistoryGap::{CutShort, NoKey, NotListed, StartsLate, Unreachable};
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Dollars are worth 0.9 euros, except on `no_rate_on`.
    struct Fx {
        no_rate_on: Option<i64>,
    }

    impl PortfolioFxRates for Fx {
        fn conversion(
            &self,
            _: PortfolioCurrency,
            _: PortfolioCurrency,
            _: Option<i64>,
        ) -> Result<Conversion, String> {
            unreachable!("history asks for dated rates")
        }

        fn conversions(
            &self,
            _: PortfolioCurrency,
            _: PortfolioCurrency,
            dates: &[i64],
        ) -> HashMap<i64, Result<Conversion, String>> {
            dates
                .iter()
                .map(|date| {
                    let answer = if Some(*date) == self.no_rate_on {
                        Err("no rate".to_owned())
                    } else {
                        Ok(Conversion {
                            rate: 0.9,
                            observation_ms: *date,
                            is_cached: false,
                        })
                    };
                    (*date, answer)
                })
                .collect()
        }
    }

    fn asset(key: &str, quote_currency: PortfolioCurrency) -> PortfolioAsset {
        PortfolioAsset {
            key: key.into(),
            symbol: key.into(),
            name: key.into(),
            source: DataSource::Binance,
            quote_currency,
            metadata: HashMap::new(),
        }
    }

    fn mixed_intraday_request(now: i64) -> (IntradayFeed, IntradayRequest) {
        use PortfolioCurrency::{Eur, Usd};
        let dollars = asset("usd", Usd);
        let euros = asset("eur", Eur);
        let request = IntradayRequest {
            portfolios: vec![(1, Usd)],
            reporting_currency: Usd,
            transactions: Arc::new(vec![buy(1, dollars.clone(), 0), buy(2, euros.clone(), 0)]),
        };
        let feed = IntradayFeed::default();
        let prices = IntradayBars {
            bars: flat(0, 1),
            span_ms: DAY_MS,
        };
        // Only the dollar holding has a price. Seed both entries to keep the test offline.
        lock(&feed.state).bars = HashMap::from([
            (dollars.key, (now, prices)),
            (euros.key, (now, IntradayBars::default())),
        ]);
        (feed, request)
    }

    #[test]
    fn lane_d4_rollback_across_a_usd_purchase_does_not_show_future_holdings() {
        use crate::model::portfolio::history::INTRADAY_STEP_MS;
        let boundary = 2 * DAY_MS;
        let (feed, mut request) = mixed_intraday_request(boundary);
        let txs = Arc::make_mut(&mut request.transactions);
        txs.pop();
        txs[0].timestamp = DAY_MS;
        let dollars = txs[0].asset.clone();
        txs.push(buy(2, dollars, boundary));
        let fx: Arc<dyn PortfolioFxRates> = Arc::new(Fx { no_rate_on: None });
        let after = boundary + 5_000;
        let corrected = boundary - 5_000;
        refresh(
            &feed.state,
            &request,
            fx.as_ref(),
            after,
            after / INTRADAY_STEP_MS,
        );
        let shown = feed.points(Notify::new(|| {}), &request, &fx, after);
        assert_eq!(shown.last().map(|p| p.value), Some(200.0));
        // While a refresh is in flight the corrected chart cannot keep the future purchase.
        lock(&feed.state).working = true;
        let pending = feed.points(Notify::new(|| {}), &request, &fx, corrected);
        refresh(
            &feed.state,
            &request,
            fx.as_ref(),
            corrected,
            corrected / INTRADAY_STEP_MS,
        );
        let finished = feed.points(Notify::new(|| {}), &request, &fx, corrected);
        assert_eq!(finished.last().map(|p| p.value), Some(100.0));
        assert!(
            pending
                .iter()
                .all(|p| p.timestamp <= corrected && p.value == 100.0),
            "before the purchase, the chart still includes {:?}",
            pending.last()
        );
    }

    #[test]
    fn lane_d3_chart_rechecks_foreign_holdings_after_a_clock_correction() {
        use crate::model::portfolio::history::INTRADAY_STEP_MS;
        let base = 2 * DAY_MS;
        let (feed, mut request) = mixed_intraday_request(base);
        let txs = Arc::make_mut(&mut request.transactions);
        txs[1].timestamp = base + 60_000;
        let eur = txs[1].asset.clone();
        txs.push(trade(
            3,
            eur,
            PortfolioTransactionType::Sell,
            1.0,
            base + 120_000,
        ));
        let fx: Arc<dyn PortfolioFxRates> = Arc::new(Fx { no_rate_on: None });
        let after = base + 125_000;
        let corrected = base + 115_000;
        assert!(request.is_replayable(after));
        assert!(!request.is_replayable(corrected));
        refresh(
            &feed.state,
            &request,
            fx.as_ref(),
            after,
            after / INTRADAY_STEP_MS,
        );
        assert!(
            !feed
                .points(Notify::new(|| {}), &request, &fx, after)
                .is_empty()
        );
        lock(&feed.state).working = true;
        let shown = feed.points(Notify::new(|| {}), &request, &fx, corrected);
        assert!(
            shown.is_empty(),
            "clock was corrected to before the foreign sale, points = {}",
            shown.len()
        );
    }

    #[test]
    fn lane_d2_intraday_revalidates_when_a_foreign_trade_falls_due_within_the_bucket() {
        use crate::model::portfolio::history::INTRADAY_STEP_MS;
        let now = 2 * DAY_MS;
        let (feed, mut request) = mixed_intraday_request(now);
        let later = now + 60_000;
        Arc::make_mut(&mut request.transactions)[1].timestamp = later;
        let fx: Arc<dyn PortfolioFxRates> = Arc::new(Fx { no_rate_on: None });
        refresh(
            &feed.state,
            &request,
            fx.as_ref(),
            now,
            now / INTRADAY_STEP_MS,
        );
        assert!(
            !feed
                .points(Notify::new(|| {}), &request, &fx, now)
                .is_empty()
        );
        assert!(!request.is_replayable(later));
        let stale = feed.points(Notify::new(|| {}), &request, &fx, later);
        assert!(
            stale.is_empty(),
            "stale intraday curve after the foreign purchase, last = {:?}",
            stale.last()
        );
    }

    #[test]
    fn lane_d2_intraday_never_reuses_the_previous_usd_scope_with_a_missing_holding() {
        use crate::model::portfolio::history::INTRADAY_STEP_MS;
        let now = 2 * DAY_MS;
        let (feed, mut request) = mixed_intraday_request(now);
        Arc::make_mut(&mut request.transactions)[1]
            .asset
            .quote_currency = PortfolioCurrency::Usd;
        let mut previous = request.clone();
        Arc::make_mut(&mut previous.transactions).pop();
        let fx: Arc<dyn PortfolioFxRates> = Arc::new(Fx { no_rate_on: None });
        refresh(
            &feed.state,
            &previous,
            fx.as_ref(),
            now,
            now / INTRADAY_STEP_MS,
        );
        assert!(
            !feed
                .points(Notify::new(|| {}), &previous, &fx, now)
                .is_empty()
        );
        lock(&feed.state).working = true;
        let first_frame = feed.points(Notify::new(|| {}), &request, &fx, now);
        refresh(
            &feed.state,
            &request,
            fx.as_ref(),
            now,
            now / INTRADAY_STEP_MS,
        );
        let finished = feed.points(Notify::new(|| {}), &request, &fx, now);
        assert!(
            first_frame.is_empty() && finished.is_empty(),
            "old USD series visible during replay, points before/after = {}/{}",
            first_frame.len(),
            finished.len()
        );
    }

    #[test]
    fn intraday_falls_back_instead_of_omitting_a_holding_from_the_day() {
        use crate::model::portfolio::history::INTRADAY_STEP_MS;
        let now = 2 * DAY_MS;
        let (feed, mut request) = mixed_intraday_request(now);
        let replay = |request: &IntradayRequest| {
            refresh(
                &feed.state,
                request,
                &Fx { no_rate_on: None },
                now,
                now / INTRADAY_STEP_MS,
            );
            Arc::clone(&lock(&feed.state).points)
        };
        let points = replay(&request);
        assert!(
            points.is_empty(),
            "expected daily history, got a partial intraday value of {}",
            points[0].value
        );
        // A foreign holding sold before the window no longer needs a price.
        let euros = request.transactions[1].asset.clone();
        Arc::make_mut(&mut request.transactions).push(trade(
            3,
            euros,
            PortfolioTransactionType::Sell,
            1.0,
            DAY_MS - 1,
        ));
        let points = replay(&request);
        assert!(!points.is_empty());
        assert!(points.iter().all(|p| p.is_complete && p.value == 100.0));
    }

    #[test]
    fn intraday_falls_back_when_a_usd_holding_lacks_intraday_bars() {
        use crate::model::portfolio::history::INTRADAY_STEP_MS;
        let now = 2 * DAY_MS;
        let first = asset("a", PortfolioCurrency::Usd);
        let second = asset("b", PortfolioCurrency::Usd);
        let request = IntradayRequest {
            portfolios: vec![(1, PortfolioCurrency::Usd)],
            reporting_currency: PortfolioCurrency::Usd,
            transactions: Arc::new(vec![buy(1, first.clone(), 0), buy(2, second.clone(), 0)]),
        };
        let feed = IntradayFeed::default();
        let prices = IntradayBars {
            bars: flat(0, 1),
            span_ms: DAY_MS,
        };
        lock(&feed.state).bars = HashMap::from([
            (first.key.clone(), (now, prices.clone())),
            (second.key.clone(), (now, IntradayBars::default())),
        ]);
        refresh(
            &feed.state,
            &request,
            &Fx { no_rate_on: None },
            now,
            now / INTRADAY_STEP_MS,
        );
        assert!(
            lock(&feed.state).points.is_empty(),
            "missing intraday bars for one USD holding must fall back to daily history"
        );
        lock(&feed.state).bars.insert(second.key, (now, prices));
        refresh(
            &feed.state,
            &request,
            &Fx { no_rate_on: None },
            now,
            now / INTRADAY_STEP_MS,
        );
        let points = Arc::clone(&lock(&feed.state).points);
        assert!(!points.is_empty());
        assert!(points.iter().all(|p| p.is_complete && p.value == 200.0));
    }

    #[test]
    fn intraday_falls_back_as_soon_as_a_foreign_holding_is_added() {
        use crate::model::portfolio::history::INTRADAY_STEP_MS;
        let now = 2 * DAY_MS;
        let (feed, request) = mixed_intraday_request(now);
        let fx: Arc<dyn PortfolioFxRates> = Arc::new(Fx { no_rate_on: None });
        let mut previous = request.clone();
        Arc::make_mut(&mut previous.transactions).pop();
        refresh(
            &feed.state,
            &previous,
            fx.as_ref(),
            now,
            now / INTRADAY_STEP_MS,
        );
        let points = |request| feed.points(Notify::new(|| {}), request, &fx, now);
        assert!(!points(&previous).is_empty());
        // While a worker is busy, the previous replay must not mask the daily history.
        lock(&feed.state).working = true;
        assert!(points(&request).is_empty());
    }

    #[test]
    fn a_selection_without_a_day_series_is_worked_out_once() {
        use std::sync::atomic::AtomicUsize;
        let woken = Arc::new(AtomicUsize::new(0));
        let feed = IntradayFeed::default();
        let fx: Arc<dyn PortfolioFxRates> = Arc::new(Fx { no_rate_on: None });
        let held = asset("CoinMarketCap:X", PortfolioCurrency::Usd);
        let request = IntradayRequest {
            portfolios: vec![(1, PortfolioCurrency::Eur)],
            reporting_currency: PortfolioCurrency::Eur,
            transactions: Arc::new(vec![trade(
                1,
                held,
                PortfolioTransactionType::Buy,
                1.0,
                1_000,
            )]),
        };
        for frame in 0..5 {
            let counter = Arc::clone(&woken);
            let notify = Notify::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            });
            assert!(feed.points(notify, &request, &fx, 2_000 + frame).is_empty());
            crate::service::work_queue::wait_until("the replay never ended", || {
                !feed.is_working() && woken.load(Ordering::SeqCst) > 0
            });
        }
        // Each wake-up draws a frame, and a frame that woke itself again would never stop.
        assert_eq!(woken.load(Ordering::SeqCst), 1);
    }

    fn trade(
        id: u64,
        asset: PortfolioAsset,
        kind: PortfolioTransactionType,
        quantity: f64,
        timestamp: i64,
    ) -> PortfolioTransaction {
        PortfolioTransaction {
            id,
            portfolio_id: 1,
            asset,
            kind,
            quantity,
            price: Some(100.0),
            price_currency: PortfolioCurrency::Usd,
            fee: 0.0,
            fee_currency: PortfolioCurrency::Usd,
            timestamp,
            notes: String::new(),
            source: PortfolioSource::Manual,
            external_transaction_id: None,
            created_at: timestamp,
            updated_at: timestamp,
        }
    }

    fn buy(id: u64, asset: PortfolioAsset, timestamp: i64) -> PortfolioTransaction {
        trade(id, asset, PortfolioTransactionType::Buy, 1.0, timestamp)
    }

    /// One candle a day at 100, from day `first` through day `last`.
    fn flat(first: i64, last: i64) -> Vec<Kline> {
        (first..=last)
            .map(|day| Kline {
                open_time: day * DAY_MS,
                close_time: (day + 1) * DAY_MS - 1,
                open: 100.0,
                high: 100.0,
                low: 100.0,
                close: 100.0,
                volume: 1.0,
            })
            .collect()
    }

    fn whole(first: i64, last: i64) -> Result<Daily, HistoryGap> {
        Ok(Daily::whole(flat(first, last)))
    }

    fn run(
        base: PortfolioCurrency,
        transactions: &[PortfolioTransaction],
        from: i64,
        now: i64,
        fx: &Fx,
        candles: Candles<'_>,
    ) -> HistoryResult {
        rebuild(
            1,
            base,
            transactions,
            None,
            from,
            now,
            |_| 0,
            no_keys,
            fx,
            candles,
        )
    }

    /// No source needs a key.
    fn no_keys(_: DataSource) -> Option<KeyState> {
        None
    }

    /// Rebuilds `transactions` in dollars from `from` through day 10 with `candles`.
    fn usd(
        transactions: &[PortfolioTransaction],
        from: i64,
        candles: Candles<'_>,
    ) -> HistoryResult {
        run(
            PortfolioCurrency::Usd,
            transactions,
            from,
            10 * DAY_MS,
            &Fx { no_rate_on: None },
            candles,
        )
    }

    /// A ledger holding `transactions`, and what storing `result` in it at `now` leaves.
    fn stored(
        ledger: &mut PortfolioLedger,
        result: HistoryResult,
        now: i64,
    ) -> Option<UnpricedHistory> {
        ledger.store_history(result.history.expect("a rebuilt history"), now, 0);
        ledger.snapshot().unpriced_history.get(&1).cloned()
    }

    fn ledger_of(transactions: &[PortfolioTransaction]) -> PortfolioLedger {
        PortfolioLedger::new(PortfolioLedgerSnapshot {
            transactions: transactions.to_vec(),
            ..Default::default()
        })
    }

    #[test]
    fn a_ledger_that_cannot_be_replayed_is_not_rebuilt_into_zeros() {
        let sale = trade(
            1,
            asset("btc", PortfolioCurrency::Usd),
            PortfolioTransactionType::Sell,
            1.0,
            1_000,
        );
        // Sells what was never bought: no snapshots to store, and a later retry.
        let result = usd(&[sale], 0, &|_, _, _| panic!("no candles are asked for"));
        assert!(result.history.is_none());
    }

    #[test]
    fn a_ledger_that_holds_nothing_in_the_stretch_is_worth_nothing_without_a_request() {
        // Everything was sold before the stretch: its value really is zero, and what it realized
        // stays. No candles are asked for, so a venue that delisted the market cannot matter.
        let btc = asset("btc", PortfolioCurrency::Usd);
        let sold = trade(
            2,
            btc.clone(),
            PortfolioTransactionType::Sell,
            1.0,
            3 * DAY_MS,
        );
        let result = usd(&[buy(1, btc, 2 * DAY_MS), sold], 5 * DAY_MS, &|_, _, _| {
            panic!("no candles are asked for")
        });
        let rebuilt = result.history.expect("a value, not a retry");
        assert!(rebuilt.gaps.is_empty());
        let points = rebuilt.snapshots.expect("points");
        assert_eq!(points.first().map(|p| p.timestamp), Some(5 * DAY_MS));
        assert!(points.iter().all(|p| p.value == 0.0 && p.is_complete));
    }

    #[test]
    fn a_portfolio_that_only_held_a_delisted_asset_asks_the_venue_once_and_not_in_a_loop() {
        let old = asset("old", PortfolioCurrency::Usd);
        let txs = [
            buy(1, old.clone(), 2 * DAY_MS),
            trade(2, old, PortfolioTransactionType::Sell, 1.0, 3 * DAY_MS),
        ];
        let mut ledger = ledger_of(&txs);
        // Held within the stretch, and unlisted since: nothing can be priced, which is recorded.
        let result = usd(&txs, 2 * DAY_MS, &|_, _, _| Err(NotListed));
        let rebuilt = result.history.as_ref().unwrap();
        assert_eq!(
            rebuilt.gaps,
            BTreeMap::from([("old".to_owned(), NotListed)])
        );
        let mark = stored(&mut ledger, result, 10 * DAY_MS).unwrap();
        // Not asked again during the day, however often the frame looks.
        for now in [10 * DAY_MS, 10 * DAY_MS + 60_000, 11 * DAY_MS - 1] {
            assert_eq!(
                rebuild_start_fresh(1, ledger.snapshot(), now, 0),
                None,
                "{now}"
            );
        }
        // The next day asks for the stretch again, as it may be priced on a new day, and asks the
        // venue about what it said the day before it does not list: a market that is listed again
        // is noticed. Once, since the day's answer is recorded.
        let next_day = 11 * DAY_MS;
        assert_eq!(
            rebuild_start_fresh(1, ledger.snapshot(), next_day, 0),
            Some(2 * DAY_MS)
        );
        let unlisted = |_: &PortfolioAsset| Err(NotListed);
        let (asked, again) = asked_again_to_hear(&mark, &txs, 2 * DAY_MS, next_day, unlisted);
        assert_eq!(asked, ["old"]);
        assert_eq!(again.history.as_ref().unwrap().gaps, mark.gaps);
        let mark = stored(&mut ledger, again, next_day).unwrap();
        assert_eq!(
            rebuild_start_fresh(1, ledger.snapshot(), next_day + 60_000, 0),
            None
        );
        // A retry the same day for another reason, as a clock's, does not ask again.
        let (asked, _) = asked_again(&mark, &txs, 2 * DAY_MS, next_day + 60_000);
        assert!(asked.is_empty(), "{asked:?}");
        // The venue lists it again: the new day finds it, and the mark goes.
        let (_, relisted) = asked_again(&mark, &txs, 2 * DAY_MS, 12 * DAY_MS);
        assert!(relisted.history.unwrap().gaps.is_empty());
    }

    #[test]
    fn an_asset_quoted_in_another_currency_is_converted_not_dropped() {
        let btc = asset("btc", PortfolioCurrency::Usd);
        let result = run(
            PortfolioCurrency::Eur,
            &[buy(1, btc, 2 * DAY_MS)],
            2 * DAY_MS,
            10 * DAY_MS,
            &Fx { no_rate_on: None },
            &|_, _, _| whole(0, 10),
        );
        let rebuilt = result.history.expect("snapshots");
        assert!(rebuilt.gaps.is_empty());
        let points = rebuilt.snapshots.unwrap();
        // 1 BTC at 100 dollars is 90 euros, from the day after the purchase.
        let held = points.iter().find(|p| p.timestamp == 4 * DAY_MS).unwrap();
        assert!((held.value - 90.0).abs() < 1e-9, "{}", held.value);
        assert!(held.is_complete);
    }

    #[test]
    fn a_day_without_a_rate_is_unpriced_not_priced_wrongly() {
        let btc = asset("btc", PortfolioCurrency::Usd);
        let result = run(
            PortfolioCurrency::Eur,
            &[buy(1, btc, 2 * DAY_MS)],
            2 * DAY_MS,
            10 * DAY_MS,
            &Fx {
                no_rate_on: Some(5 * DAY_MS),
            },
            &|_, _, _| whole(0, 10),
        );
        let points = result.history.unwrap().snapshots.unwrap();
        let at = |day: i64| points.iter().find(|p| p.timestamp == day * DAY_MS).unwrap();
        // The day-5 candle is gone, so day 6 falls back to the day-4 candle (inside the
        // look-back) rather than inventing a price.
        assert!((at(6).value - 90.0).abs() < 1e-9);
        assert!(at(6).is_complete);
    }

    /// No exchange rate for any day.
    struct NoRates;

    impl PortfolioFxRates for NoRates {
        fn conversion(
            &self,
            _: PortfolioCurrency,
            _: PortfolioCurrency,
            _: Option<i64>,
        ) -> Result<Conversion, String> {
            unreachable!("history asks for dated rates")
        }

        fn conversions(
            &self,
            _: PortfolioCurrency,
            _: PortfolioCurrency,
            _: &[i64],
        ) -> HashMap<i64, Result<Conversion, String>> {
            HashMap::new()
        }
    }

    #[test]
    fn no_rate_for_any_day_leaves_the_asset_unpriced_for_a_reason_that_may_pass() {
        let btc = asset("btc", PortfolioCurrency::Usd);
        let result = rebuild(
            1,
            PortfolioCurrency::Eur,
            &[buy(1, btc, 2 * DAY_MS)],
            None,
            2 * DAY_MS,
            10 * DAY_MS,
            |_| 0,
            no_keys,
            &NoRates,
            &|_, _, _| whole(0, 10),
        );
        let rebuilt = result.history.unwrap();
        assert_eq!(rebuilt.snapshots, None);
        assert_eq!(
            rebuilt.gaps,
            BTreeMap::from([("btc".to_owned(), Unreachable)])
        );
    }

    #[test]
    fn history_older_than_the_candles_is_flagged_until_they_begin_and_says_so() {
        let btc = asset("btc", PortfolioCurrency::Usd);
        // Bought on day 500, but the provider's newest 1,000 days begin on day 1000.
        let now = 2_000 * DAY_MS;
        let result = run(
            PortfolioCurrency::Usd,
            &[buy(1, btc, 500 * DAY_MS)],
            500 * DAY_MS,
            now,
            &Fx { no_rate_on: None },
            &|_, _, _| whole(1_000, 2_000),
        );
        let rebuilt = result.history.unwrap();
        assert_eq!(
            rebuilt.gaps,
            BTreeMap::from([("btc".to_owned(), StartsLate)]),
            "a source that never pages back: asking again cannot help"
        );
        let points = rebuilt.snapshots.unwrap();
        assert_eq!(
            points.first().map(|p| p.timestamp),
            Some(500 * DAY_MS),
            "from the first purchase"
        );
        let (unpriced, priced): (Vec<_>, Vec<_>) = points.iter().partition(|p| p.value == 0.0);
        assert!(
            unpriced
                .iter()
                .all(|p| !p.is_complete && p.timestamp <= 1_000 * DAY_MS),
            "the days before the first finished candle are flagged, not left out"
        );
        assert_eq!(priced.first().map(|p| p.timestamp), Some(1_001 * DAY_MS));
        assert!(priced.iter().all(|p| p.is_complete));
    }

    #[test]
    fn candles_that_cover_the_stretch_leave_no_gap_even_when_the_asset_is_old() {
        let btc = asset("btc", PortfolioCurrency::Usd);
        // Held for ages, but only the last day is rebuilt: its candles begin just before it.
        let now = 2_000 * DAY_MS;
        let result = run(
            PortfolioCurrency::Usd,
            &[buy(1, btc, 10 * DAY_MS)],
            1_999 * DAY_MS,
            now,
            &Fx { no_rate_on: None },
            &|_, _, _| whole(1_995, 2_000),
        );
        assert!(result.history.unwrap().gaps.is_empty());
    }

    #[test]
    fn a_range_that_failed_is_cut_short_and_asked_again_after_the_wait() {
        let btc = asset("btc", PortfolioCurrency::Usd);
        let ledger_txs = [buy(1, btc, 500 * DAY_MS)];
        let mut ledger = ledger_of(&ledger_txs);
        let now = 2_000 * DAY_MS;
        let newest = |_: &PortfolioAsset, _: i64, _: i64| {
            Ok(Daily {
                bars: flat(1_000, 2_000),
                shortened: Some(CutShort),
            })
        };
        let result = run(
            PortfolioCurrency::Usd,
            &ledger_txs,
            500 * DAY_MS,
            now,
            &Fx { no_rate_on: None },
            &newest,
        );
        let mark = stored(&mut ledger, result, now).expect("a mark");
        assert_eq!(mark.gaps, BTreeMap::from([("btc".to_owned(), CutShort)]));
        assert_eq!(mark.from, 500 * DAY_MS, "the whole range is asked again");
        assert_eq!(mark.retry_at, Some(now + RETRY_FIRST_MS));
        assert!(
            ledger
                .snapshot()
                .historical_snapshots
                .iter()
                .filter(|point| point.is_complete)
                .all(|point| point.timestamp >= 1_001 * DAY_MS),
            "the newest candles are priced meanwhile, the days before them are flagged"
        );
        let first = ledger.snapshot().historical_snapshots[0].clone();
        assert_eq!((first.timestamp, first.is_complete), (500 * DAY_MS, false));

        // Asked again and failing again: a longer wait; asked and answered: nothing is left.
        let again = run(
            PortfolioCurrency::Usd,
            &ledger_txs,
            500 * DAY_MS,
            now + RETRY_FIRST_MS,
            &Fx { no_rate_on: None },
            &newest,
        );
        let mark = stored(&mut ledger, again, now + RETRY_FIRST_MS).unwrap();
        assert_eq!(mark.attempts, 2);
        assert_eq!(
            mark.retry_at,
            Some(now + RETRY_FIRST_MS + 2 * RETRY_FIRST_MS)
        );
        let healed = run(
            PortfolioCurrency::Usd,
            &ledger_txs,
            500 * DAY_MS,
            now + 4 * RETRY_FIRST_MS,
            &Fx { no_rate_on: None },
            &|_, _, _| whole(500, 2_000),
        );
        assert_eq!(stored(&mut ledger, healed, now + 4 * RETRY_FIRST_MS), None);
        assert_eq!(
            ledger
                .snapshot()
                .historical_snapshots
                .first()
                .map(|point| point.timestamp),
            Some(500 * DAY_MS),
            "the history reaches back to the first purchase"
        );
    }

    #[test]
    fn a_passing_failure_is_marked_and_asked_again_with_growing_waits() {
        let btc = asset("btc", PortfolioCurrency::Usd);
        let eth = asset("eth", PortfolioCurrency::Usd);
        let txs = [buy(1, btc, 2 * DAY_MS), buy(2, eth, 2 * DAY_MS)];
        let mut ledger = ledger_of(&txs);
        let down = |asset: &PortfolioAsset, _: i64, _: i64| {
            if asset.key == "btc" {
                whole(0, 10)
            } else {
                Err(Unreachable)
            }
        };
        let mut now = 20 * DAY_MS;
        let mut waits = Vec::new();
        for _ in 0..3 {
            let result = usd(&txs, 2 * DAY_MS, &down);
            let rebuilt = result.history.as_ref().unwrap();
            assert_eq!(
                rebuilt.gaps,
                BTreeMap::from([("eth".to_owned(), Unreachable)])
            );
            let last = rebuilt.snapshots.as_ref().unwrap().last().unwrap();
            assert!((last.value - 100.0).abs() < 1e-9, "btc priced, eth not");
            assert!(!last.is_complete);
            let mark = stored(&mut ledger, result, now).unwrap();
            assert_eq!(mark.from, 2 * DAY_MS, "where to rebuild from to fill it in");
            waits.push(mark.retry_at.unwrap() - now);
            now = mark.retry_at.unwrap();
        }
        assert_eq!(
            waits,
            [RETRY_FIRST_MS, 2 * RETRY_FIRST_MS, 4 * RETRY_FIRST_MS]
        );

        // Once its candles come back, the same stretch prices both and the mark goes.
        let recovered = usd(&txs, 2 * DAY_MS, &|_, _, _| whole(0, 10));
        let rebuilt = recovered.history.as_ref().unwrap();
        let last = rebuilt.snapshots.as_ref().unwrap().last().unwrap();
        assert!((last.value - 200.0).abs() < 1e-9 && last.is_complete);
        assert_eq!(stored(&mut ledger, recovered, now), None);
    }

    #[test]
    fn a_failure_asking_cannot_mend_is_recorded_and_never_asked_again() {
        let btc = asset("btc", PortfolioCurrency::Usd);
        let eth = asset("eth", PortfolioCurrency::Usd);
        let txs = [buy(1, btc, 2 * DAY_MS), buy(2, eth, 2 * DAY_MS)];
        let mut ledger = ledger_of(&txs);
        let delisted = |asset: &PortfolioAsset, _: i64, _: i64| {
            if asset.key == "btc" {
                whole(0, 10)
            } else {
                Err(NotListed)
            }
        };
        let now = 20 * DAY_MS;
        let mark = stored(&mut ledger, usd(&txs, 2 * DAY_MS, &delisted), now).unwrap();
        assert_eq!(mark.gaps, BTreeMap::from([("eth".to_owned(), NotListed)]));
        assert_eq!((mark.retry_at, mark.attempts), (None, 0));
        // However late it is, the ledger asks for nothing more.
        let far = now + 365 * DAY_MS;
        assert_eq!(
            crate::model::portfolio::history::rebuild_start_fresh(1, ledger.snapshot(), far, 0)
                .map(|from| from > 2 * DAY_MS),
            Some(true),
            "only the days after the stored ones, never the gap's stretch"
        );
        // Still delisted on a later day's rebuild: the same mark, not a new schedule.
        let later = stored(&mut ledger, usd(&txs, 9 * DAY_MS, &delisted), now + DAY_MS).unwrap();
        assert_eq!(later, mark);
    }

    #[test]
    fn an_asset_without_a_key_is_named_so_and_waits_for_one() {
        let aapl = asset("aapl", PortfolioCurrency::Usd);
        let txs = [buy(1, aapl, 2 * DAY_MS)];
        let mut ledger = ledger_of(&txs);
        let result = usd(&txs, 2 * DAY_MS, &|_, _, _| Err(NoKey));
        let mark = stored(&mut ledger, result, 20 * DAY_MS).unwrap();
        assert_eq!(mark.gaps, BTreeMap::from([("aapl".to_owned(), NoKey)]));
        assert_eq!(mark.retry_at, None, "a saved key asks again, not the clock");
    }

    #[test]
    fn nothing_priced_is_reported_and_leaves_the_stored_history_alone() {
        let btc = asset("btc", PortfolioCurrency::Usd);
        let txs = [buy(1, btc, 2 * DAY_MS)];
        let mut ledger = ledger_of(&txs);
        let healthy = usd(&txs, 2 * DAY_MS, &|_, _, _| whole(0, 10));
        stored(&mut ledger, healthy, 10 * DAY_MS);
        let before = ledger.snapshot().historical_snapshots.clone();
        assert!(!before.is_empty());

        let now = 12 * DAY_MS;
        let outage = usd(&txs, 2 * DAY_MS, &|_, _, _| Err(Unreachable));
        let rebuilt = outage.history.as_ref().expect("said, not silent");
        assert_eq!(rebuilt.snapshots, None);
        assert_eq!(
            rebuilt.gaps,
            BTreeMap::from([("btc".to_owned(), Unreachable)])
        );
        let mark = stored(&mut ledger, outage, now).unwrap();
        assert_eq!(mark.retry_at, Some(now + RETRY_FIRST_MS));
        assert_eq!(ledger.snapshot().historical_snapshots, before);
    }

    #[test]
    fn nothing_priced_on_a_fresh_portfolio_still_says_why() {
        let btc = asset("btc", PortfolioCurrency::Usd);
        let txs = [buy(1, btc, 2 * DAY_MS)];
        let mut ledger = ledger_of(&txs);
        let mark = stored(
            &mut ledger,
            usd(&txs, 2 * DAY_MS, &|_, _, _| Err(NotListed)),
            12 * DAY_MS,
        )
        .unwrap();
        assert_eq!(mark.gaps, BTreeMap::from([("btc".to_owned(), NotListed)]));
        assert!(ledger.snapshot().historical_snapshots.is_empty());
    }

    #[test]
    fn an_asset_sold_before_the_stretch_is_not_asked_for_and_never_cuts_it() {
        let btc = asset("btc", PortfolioCurrency::Usd);
        let eth = asset("eth", PortfolioCurrency::Usd);
        let sold = trade(
            3,
            eth.clone(),
            PortfolioTransactionType::Sell,
            1.0,
            3 * DAY_MS,
        );
        let result = usd(
            &[buy(1, btc, 2 * DAY_MS), buy(2, eth, 2 * DAY_MS), sold],
            5 * DAY_MS,
            &|asset, _, _| match asset.key.as_str() {
                "btc" => whole(0, 10),
                // Its candles begin long after it was sold: nothing to say about the stretch.
                _ => panic!("{} is not held in the stretch", asset.key),
            },
        );
        let rebuilt = result.history.unwrap();
        assert!(rebuilt.gaps.is_empty(), "{:?}", rebuilt.gaps);
        let points = rebuilt.snapshots.unwrap();
        assert_eq!(points.first().map(|p| p.timestamp), Some(5 * DAY_MS));
        assert!(points.iter().all(|point| point.is_complete));
    }

    #[test]
    fn days_before_a_late_assets_candles_are_flagged_only_where_it_is_held() {
        let btc = asset("btc", PortfolioCurrency::Usd);
        let late = asset("late", PortfolioCurrency::Usd);
        // BTC since day 0 is priced throughout; the other, bought on day 500, has candles that
        // begin on day 600.
        let now = 700 * DAY_MS;
        let txs = [buy(1, btc, 0), buy(2, late, 500 * DAY_MS)];
        let result = run(
            PortfolioCurrency::Usd,
            &txs,
            0,
            now,
            &Fx { no_rate_on: None },
            &|asset, _, _| {
                if asset.key == "btc" {
                    whole(0, 700)
                } else {
                    whole(600, 700)
                }
            },
        );
        let rebuilt = result.history.unwrap();
        assert_eq!(
            rebuilt.gaps,
            BTreeMap::from([("late".to_owned(), StartsLate)])
        );
        assert_eq!(
            rebuilt.priced_from,
            BTreeMap::from([("late".to_owned(), 600 * DAY_MS)])
        );
        let points = rebuilt.snapshots.unwrap();
        let days: Vec<i64> = points
            .iter()
            .map(|point| point.timestamp / DAY_MS)
            .collect();
        assert_eq!(days, (0..=700).collect::<Vec<_>>(), "every day is a point");
        let flagged: Vec<i64> = points
            .iter()
            .filter(|point| !point.is_complete)
            .map(|point| point.timestamp / DAY_MS)
            .collect();
        let held_unpriced = std::iter::once(0).chain(500..=600).collect::<Vec<_>>();
        assert_eq!(
            flagged, held_unpriced,
            "held and unpriced: BTC on day 0, whose first candle has not finished, then the other from its purchase to its first candle"
        );
    }

    #[test]
    fn a_market_listed_within_the_last_day_is_flagged_and_not_rebuilt_in_a_loop() {
        let new = asset("new", PortfolioCurrency::Usd);
        let txs = [buy(1, new, 2 * DAY_MS)];
        let mut ledger = ledger_of(&txs);
        // The market's first candle is today's, still forming: no day of the stretch can be
        // priced, so each is a point worth nothing, flagged.
        let now = 10 * DAY_MS + 3_600_000;
        let result = run(
            PortfolioCurrency::Usd,
            &txs,
            2 * DAY_MS,
            now,
            &Fx { no_rate_on: None },
            &|_, _, _| whole(10, 10),
        );
        let rebuilt = result.history.as_ref().unwrap();
        let points = rebuilt.snapshots.clone().unwrap();
        assert_eq!(points.len(), 9, "days 2 through 10");
        assert!(points.iter().all(|p| p.value == 0.0 && !p.is_complete));
        stored(&mut ledger, result, now);
        assert_eq!(ledger.snapshot().historical_snapshots, points);
        for later in [now, now + 60_000, now + DAY_MS / 2] {
            assert_eq!(
                rebuild_start_fresh(1, ledger.snapshot(), later, 0),
                None,
                "{later}: the stretch was tried and cannot be priced yet"
            );
        }
    }

    /// Asks again for the stretch `previous` describes, for `transactions`, at `now`, and names the
    /// assets whose candles were asked for.
    fn asked_again(
        previous: &UnpricedHistory,
        transactions: &[PortfolioTransaction],
        from: i64,
        now: i64,
    ) -> (Vec<String>, HistoryResult) {
        asked_again_to_hear(previous, transactions, from, now, |_| whole(0, 10))
    }

    /// [`asked_again`], with the venue answering `answer` for each asset asked about.
    fn asked_again_to_hear(
        previous: &UnpricedHistory,
        transactions: &[PortfolioTransaction],
        from: i64,
        now: i64,
        answer: impl Fn(&PortfolioAsset) -> Result<Daily, HistoryGap> + Sync,
    ) -> (Vec<String>, HistoryResult) {
        let asked = Mutex::new(Vec::new());
        let result = rebuild(
            1,
            PortfolioCurrency::Usd,
            transactions,
            Some(previous),
            from,
            now,
            |_| 0,
            no_keys,
            &Fx { no_rate_on: None },
            &|asset, _, _| {
                lock(&asked).push(asset.key.clone());
                answer(asset)
            },
        );
        let mut asked = asked.into_inner().unwrap_or_default();
        asked.sort();
        (asked, result)
    }

    #[test]
    fn asking_again_for_a_stretch_does_not_ask_about_a_market_the_venue_does_not_list() {
        let (old, eth, btc) = (
            asset("old", PortfolioCurrency::Usd),
            asset("eth", PortfolioCurrency::Usd),
            asset("btc", PortfolioCurrency::Usd),
        );
        let txs = [
            buy(1, old, 2 * DAY_MS),
            buy(2, eth, 2 * DAY_MS),
            buy(3, btc, 2 * DAY_MS),
        ];
        let mut ledger = ledger_of(&txs);
        let first = usd(&txs, 2 * DAY_MS, &|asset, _, _| match asset.key.as_str() {
            "old" => Err(NotListed),
            "eth" => Err(Unreachable),
            _ => whole(0, 10),
        });
        let mark = stored(&mut ledger, first, 10 * DAY_MS).unwrap();

        // The clock's retry the same day is for ETH, which may be mended; BTC is priced again;
        // OLD's verdict of the day stands, and its days are valued without it as before.
        let (asked, retry) = asked_again(&mark, &txs, mark.from, 10 * DAY_MS);
        assert_eq!(asked, ["btc", "eth"]);
        let rebuilt = retry.history.unwrap();
        assert_eq!(
            rebuilt.gaps,
            BTreeMap::from([("old".to_owned(), NotListed)])
        );
        assert!(
            rebuilt
                .snapshots
                .unwrap()
                .iter()
                .all(|point| !point.is_complete),
            "valued without it, and said so"
        );

        // A later stretch asks about everything: that is how a market that is listed again is
        // noticed. So does a retry on another day, or for other transactions.
        assert_eq!(asked_again(&mark, &txs, mark.from, 11 * DAY_MS).0.len(), 3);
        assert_eq!(
            asked_again(&mark, &txs, mark.from + DAY_MS, 10 * DAY_MS)
                .0
                .len(),
            3
        );
        let mut edited = txs.to_vec();
        edited[2].quantity = 2.0;
        assert_eq!(
            asked_again(&mark, &edited, mark.from, 10 * DAY_MS).0.len(),
            3
        );
        // And one whose doubt is raised, so it is asked for the once.
        let mut doubted = mark.clone();
        doubted.doubts.insert("old".to_owned(), Doubt::Pending);
        assert_eq!(
            asked_again(&doubted, &txs, mark.from, 10 * DAY_MS).0.len(),
            3
        );
        doubted.doubts.insert("old".to_owned(), Doubt::Spent);
        assert_eq!(
            asked_again(&doubted, &txs, mark.from, 10 * DAY_MS).0,
            ["btc", "eth"]
        );
    }

    /// Whether the test below has asked for any candles: Alpaca's key is saved by then.
    static CANDLES_ASKED: AtomicBool = AtomicBool::new(false);

    /// Alpaca's key, which is not saved until the first candles are asked for, and never changed.
    fn alpaca_saved_meanwhile(source: DataSource) -> Option<KeyState> {
        (source == DataSource::Alpaca).then(|| KeyState {
            configured: CANDLES_ASKED.load(Ordering::SeqCst),
            run: 1,
            revision: 0,
        })
    }

    #[test]
    fn the_key_a_gap_waits_for_is_recorded_as_it_was_before_the_candles_were_asked_for() {
        let aapl = PortfolioAsset {
            source: DataSource::Alpaca,
            ..asset("aapl", PortfolioCurrency::Usd)
        };
        let btc = asset("btc", PortfolioCurrency::Usd);
        let txs = [buy(1, aapl, 2 * DAY_MS), buy(2, btc, 2 * DAY_MS)];
        let rebuilt = |candles: Candles<'_>| {
            rebuild(
                1,
                PortfolioCurrency::Usd,
                &txs,
                None,
                2 * DAY_MS,
                10 * DAY_MS,
                |_| 0,
                alpaca_saved_meanwhile,
                &Fx { no_rate_on: None },
                candles,
            )
            .history
            .unwrap()
        };
        // The key is saved while the candles are being asked for: the gap says why the venue
        // refused, so the wait it records is the key as it was when it did.
        CANDLES_ASKED.store(false, Ordering::SeqCst);
        let without = rebuilt(&|asset, _, _| {
            CANDLES_ASKED.store(true, Ordering::SeqCst);
            match asset.key.as_str() {
                "aapl" => Err(NoKey),
                _ => whole(0, 10),
            }
        });
        assert!(CANDLES_ASKED.load(Ordering::SeqCst));
        assert_eq!(
            without.keys,
            HashMap::from([(
                DataSource::Alpaca,
                KeyState {
                    configured: false,
                    run: 1,
                    revision: 0
                }
            )])
        );
        // A source whose gap is not about a key waits for none; nor does one that was priced.
        assert!(rebuilt(&|_, _, _| whole(0, 10)).keys.is_empty());
        let down = rebuilt(&|asset, _, _| match asset.key.as_str() {
            "aapl" => Err(Unreachable),
            _ => whole(0, 10),
        });
        assert!(down.keys.is_empty());
    }

    #[test]
    fn a_market_whose_first_candle_is_todays_is_flagged_until_the_next_day_by_a_portfolio_that_holds_only_it()
     {
        let new = asset("new", PortfolioCurrency::Usd);
        let txs = [buy(1, new, 2 * DAY_MS)];
        let mut ledger = ledger_of(&txs);
        let now = 10 * DAY_MS + 3_600_000;
        let candles = |_: &PortfolioAsset, _: i64, _: i64| whole(10, 11);
        let result = run(
            PortfolioCurrency::Usd,
            &txs,
            2 * DAY_MS,
            now,
            &Fx { no_rate_on: None },
            &candles,
        );
        stored(&mut ledger, result, now);
        let held = |ledger: &PortfolioLedger| -> Vec<(i64, bool)> {
            ledger
                .snapshot()
                .historical_snapshots
                .iter()
                .map(|point| (point.timestamp / DAY_MS, point.is_complete))
                .collect()
        };
        assert_eq!(
            held(&ledger),
            (2..=10).map(|day| (day, false)).collect::<Vec<_>>(),
            "worth nothing yet, and said so"
        );
        assert_eq!(
            rebuild_start_fresh(1, ledger.snapshot(), now + DAY_MS / 2, 0),
            None
        );

        // The market has a finished candle tomorrow: the next day is priced.
        let tomorrow = 11 * DAY_MS + 3_600_000;
        assert_eq!(
            rebuild_start_fresh(1, ledger.snapshot(), tomorrow, 0),
            Some(11 * DAY_MS)
        );
        let result = run(
            PortfolioCurrency::Usd,
            &txs,
            11 * DAY_MS,
            tomorrow,
            &Fx { no_rate_on: None },
            &candles,
        );
        stored(&mut ledger, result, tomorrow);
        assert_eq!(held(&ledger).last(), Some(&(11, true)));
        assert_eq!(rebuild_start_fresh(1, ledger.snapshot(), tomorrow, 0), None);
    }

    #[test]
    fn a_late_asset_first_priced_today_is_priced_the_next_day_beside_assets_that_were_not_late() {
        let btc = asset("btc", PortfolioCurrency::Usd);
        let new = asset("new", PortfolioCurrency::Usd);
        let txs = [buy(1, btc, 0), buy(2, new, 4 * DAY_MS + 1_000)];
        let mut ledger = ledger_of(&txs);
        let now = 10 * DAY_MS + 3_600_000;
        let candles = |asset: &PortfolioAsset, _: i64, _: i64| {
            if asset.key == "btc" {
                whole(0, 11)
            } else {
                whole(10, 11)
            }
        };
        let fx = Fx { no_rate_on: None };
        let result = run(PortfolioCurrency::Usd, &txs, 0, now, &fx, &candles);
        stored(&mut ledger, result, now);
        let held_days = |ledger: &PortfolioLedger| -> Vec<i64> {
            ledger
                .snapshot()
                .historical_snapshots
                .iter()
                .map(|point| point.timestamp / DAY_MS)
                .collect()
        };
        assert_eq!(
            held_days(&ledger),
            (0..=10).collect::<Vec<_>>(),
            "flagged while the late asset is held and has no finished candle"
        );
        assert_eq!(
            rebuild_start_fresh(1, ledger.snapshot(), now + 60_000, 0),
            None
        );

        let tomorrow = 11 * DAY_MS + 3_600_000;
        let from = rebuild_start_fresh(1, ledger.snapshot(), tomorrow, 0).expect("asked again");
        let result = run(PortfolioCurrency::Usd, &txs, from, tomorrow, &fx, &candles);
        stored(&mut ledger, result, tomorrow);
        assert_eq!(held_days(&ledger), (0..=11).collect::<Vec<_>>());
        let latest = ledger.snapshot().historical_snapshots.last().unwrap();
        assert!(latest.is_complete, "both are priced on that day");
        assert_eq!(rebuild_start_fresh(1, ledger.snapshot(), tomorrow, 0), None);
    }

    #[test]
    fn a_late_asset_that_was_sold_flags_only_the_days_it_was_held() {
        let btc = asset("btc", PortfolioCurrency::Usd);
        let late = asset("late", PortfolioCurrency::Usd);
        let txs = [
            buy(1, btc, 0),
            buy(2, late.clone(), 2 * DAY_MS + 1_000),
            trade(
                3,
                late,
                PortfolioTransactionType::Sell,
                1.0,
                4 * DAY_MS + 1_000,
            ),
        ];
        let result = run(
            PortfolioCurrency::Usd,
            &txs,
            0,
            10 * DAY_MS,
            &Fx { no_rate_on: None },
            &|asset, _, _| {
                if asset.key == "btc" {
                    whole(0, 10)
                } else {
                    whole(8, 10)
                }
            },
        );
        let rebuilt = result.history.unwrap();
        assert_eq!(
            rebuilt.gaps,
            BTreeMap::from([("late".to_owned(), StartsLate)])
        );
        let points = rebuilt.snapshots.unwrap();
        assert_eq!(points.len(), 11, "every day is a point");
        let flagged: Vec<i64> = points
            .iter()
            .filter(|point| !point.is_complete)
            .map(|point| point.timestamp / DAY_MS)
            .collect();
        // Day 0 has no finished candle yet. The other asset is held at the midnights of days 3 and
        // 4 and priced by nothing; before its purchase and after its sale the portfolio is whole.
        assert_eq!(flagged, [0, 3, 4]);
    }

    #[test]
    fn two_late_assets_each_say_when_their_candles_begin_and_flag_the_days_either_is_held() {
        let btc = asset("btc", PortfolioCurrency::Usd);
        let (one, two) = (
            asset("one", PortfolioCurrency::Usd),
            asset("two", PortfolioCurrency::Usd),
        );
        let txs = [
            buy(1, btc, 0),
            buy(2, one, 2 * DAY_MS + 1_000),
            buy(3, two, 3 * DAY_MS + 1_000),
        ];
        let result = run(
            PortfolioCurrency::Usd,
            &txs,
            0,
            14 * DAY_MS,
            &Fx { no_rate_on: None },
            &|asset, _, _| match asset.key.as_str() {
                "btc" => whole(0, 14),
                "one" => whole(8, 14),
                _ => whole(11, 14),
            },
        );
        let rebuilt = result.history.unwrap();
        assert_eq!(
            rebuilt.gaps,
            BTreeMap::from([
                ("one".to_owned(), StartsLate),
                ("two".to_owned(), StartsLate)
            ])
        );
        assert_eq!(
            rebuilt.priced_from,
            BTreeMap::from([
                ("one".to_owned(), 8 * DAY_MS),
                ("two".to_owned(), 11 * DAY_MS)
            ])
        );
        let points = rebuilt.snapshots.unwrap();
        assert_eq!(points.len(), 15, "every day is a point");
        let flagged: Vec<i64> = points
            .iter()
            .filter(|point| !point.is_complete)
            .map(|point| point.timestamp / DAY_MS)
            .collect();
        // Day 2 is whole (ONE is bought after its midnight). From day 3 an asset is held with no
        // candle; ONE's first finished one prices day 9, but TWO is still unpriced until day 12.
        assert_eq!(
            flagged,
            std::iter::once(0).chain(3..=11).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_portfolio_whose_transactions_are_all_to_come_is_rebuilt_from_today_and_then_left_alone() {
        let new = asset("new", PortfolioCurrency::Usd);
        // Dated on day 30, when it is day 20: nothing is held, or priced, yet.
        let txs = [buy(1, new, 30 * DAY_MS + 5_000)];
        let mut ledger = ledger_of(&txs);
        let now = 20 * DAY_MS + 3_600_000;
        let start = rebuild_start_fresh(1, ledger.snapshot(), now, 0);
        assert_eq!(start, Some(20 * DAY_MS), "not a day that has not come");
        let result = run(
            PortfolioCurrency::Usd,
            &txs,
            20 * DAY_MS,
            now,
            &Fx { no_rate_on: None },
            &|_, _, _| panic!("nothing is held in the stretch"),
        );
        assert_eq!(
            stored(&mut ledger, result, now),
            None,
            "nothing is left out"
        );
        let held: Vec<i64> = ledger
            .snapshot()
            .historical_snapshots
            .iter()
            .map(|point| point.timestamp / DAY_MS)
            .collect();
        assert_eq!(held, [20], "today, worth nothing");
        for later in [now, now + 60_000, now + DAY_MS / 2 - 3_600_000] {
            assert_eq!(
                rebuild_start_fresh(1, ledger.snapshot(), later, 0),
                None,
                "{later}: asked for today, and not again"
            );
        }
    }

    #[test]
    fn an_asset_that_cannot_be_priced_makes_the_same_days_whatever_the_reason() {
        let btc = asset("btc", PortfolioCurrency::Usd);
        let other = asset("other", PortfolioCurrency::Usd);
        let txs = [buy(1, btc, 0), buy(2, other, 2 * DAY_MS + 1_000)];
        let days_when = |other_answer: fn() -> Result<Daily, HistoryGap>| {
            let result = run(
                PortfolioCurrency::Usd,
                &txs,
                0,
                20 * DAY_MS,
                &Fx { no_rate_on: None },
                &|asset, _, _| {
                    if asset.key == "btc" {
                        whole(0, 20)
                    } else {
                        other_answer()
                    }
                },
            );
            let rebuilt = result.history.unwrap();
            let points = rebuilt.snapshots.unwrap();
            (rebuilt.gaps, points)
        };
        let (down_gaps, down) = days_when(|| Err(Unreachable));
        let (late_gaps, late) = days_when(|| whole(12, 20));
        assert_eq!(down_gaps["other"], Unreachable);
        assert_eq!(late_gaps["other"], StartsLate);
        let days = |points: &[PortfolioSnapshot]| -> Vec<i64> {
            points.iter().map(|point| point.timestamp).collect()
        };
        assert_eq!(days(&down), days(&late));
        assert_eq!(down.len(), 21);
        assert!(
            late.last().unwrap().is_complete && !down.last().unwrap().is_complete,
            "the asset that has candles is priced once they begin"
        );
    }

    fn finished(portfolio_id: u64, history: bool) -> HistoryResult {
        HistoryResult {
            portfolio_id,
            history: history.then(|| RebuiltHistory {
                portfolio_id,
                from: 5_000,
                snapshots: Some(Vec::new()),
                ..Default::default()
            }),
            basis: 0,
        }
    }

    #[test]
    fn a_rebuild_that_found_nothing_to_replay_waits_before_the_next_one() {
        let mut history = HistoryRebuilder::default();
        history.in_flight.insert(1);
        history.sender.send(finished(1, false)).unwrap();
        assert_eq!(history.poll(1_000).len(), 1);
        assert!(!history.is_rebuilding(1));
        assert!(!history.can_start(1, 1_000));
        assert!(history.can_start(1, 1_000 + RETRY_MS));
        // One that stored something may go again at once: the ledger says when it is due.
        history.sender.send(finished(1, true)).unwrap();
        history.poll(2_000);
        assert!(history.can_start(1, 2_000));
    }

    #[test]
    fn a_result_that_could_not_be_stored_waits_before_the_next_one() {
        let mut history = HistoryRebuilder::default();
        history.defer(1, 1_000);
        assert!(!history.can_start(1, 1_000 + RETRY_MS - 1));
        assert!(history.can_start(1, 1_000 + RETRY_MS));
        assert!(history.can_start(2, 1_000), "only that portfolio");
    }
}
