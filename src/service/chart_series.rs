//! The live, unconstructed candles a chart already keeps current. Consumers share its published
//! snapshot while it is serviced and can take over acquisition when its workspace stops ticking.

use crate::service::LiveCandles;
use crate::service::custom::changes;
use local_charts_market::error::ProviderError;
use local_charts_market::venue::candles::CandleRequest;
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::history;
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol, same_bars};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::{Duration, Instant};

// A chart's workspace requests a frame every 250 ms. A tab that is no longer serviced retains
// its view, but it no longer owns acquisition for alert readers.
const CHART_LEASE: Duration = Duration::from_secs(2);
const SHARED_FETCH: Duration = Duration::from_secs(2);

type Key = (VenueSymbol, Timeframe);
type FetchResult = Result<LiveCandles, ProviderError>;
type Publication = Mutex<Published>;

struct Published {
    at: Instant,
    chart: ChartSnapshot,
}

pub(crate) const INITIAL_CANDLES: u32 = 500;

#[derive(Clone, Default)]
pub(crate) struct ChartSnapshot {
    pub snapshot: Snapshot,
    pub warmed: bool,
}

#[derive(Clone, Default)]
pub(crate) struct Snapshot {
    pub bars: Arc<Vec<Kline>>,
    pub restated: u64,
    pub error: Option<ProviderError>,
    pub freshness: Freshness,
}

/// How far the bars are known to follow the source. An error says an answer failed; this says
/// what the bars held are still worth: up to when they are current, and whether any may be missing.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Freshness {
    /// The wall-clock time (ms) the bars are known to be current as of: when the last answer that
    /// reached them was asked for, or the last live candle arrived. `None`: not known, the clock
    /// is trusted.
    pub as_of_ms: Option<i64>,
    /// A live stream broke since the last full answer: candles may be missing or incomplete until
    /// a fetch repairs them.
    pub gap: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Reload {
    Manual(Instant),
    Restored(Instant),
}

struct Fetched {
    reload: Option<Reload>,
    limit: u32,
    version: changes::Version,
    at: Instant,
    result: FetchResult,
}

#[derive(Default)]
struct Shared {
    readers: AtomicUsize,
    charts: Mutex<Vec<Weak<Publication>>>,
    // Only the workers use this lock. The network request runs under it to share in-flight work.
    fetch: Mutex<Option<Fetched>>,
    page: Mutex<Option<FetchedPage>>,
}

struct FetchedPage {
    end: i64,
    version: changes::Version,
    at: Instant,
    result: Result<Vec<Kline>, ProviderError>,
}

type Registry = HashMap<Key, Weak<Shared>>;
static REGISTRY: LazyLock<Mutex<Registry>> = LazyLock::new(Mutex::default);

fn find(market: &VenueSymbol, timeframe: Timeframe) -> Arc<Shared> {
    let mut registry = lock(&REGISTRY);
    let key = (market.clone(), timeframe);
    if let Some(shared) = registry.get(&key).and_then(Weak::upgrade) {
        return shared;
    }
    registry.retain(|_, entry| entry.strong_count() > 0);
    let shared = Arc::new(Shared::default());
    registry.insert(key, Arc::downgrade(&shared));
    shared
}

pub(crate) struct ChartPublisher {
    key: Key,
    shared: Arc<Shared>,
    publication: Arc<Publication>,
}

impl ChartPublisher {
    /// A blank publication claims the dataset as soon as the chart schedules its first load.
    pub(crate) fn new(market: VenueSymbol, timeframe: Timeframe, now: Instant) -> Self {
        let shared = find(&market, timeframe);
        let publication = Arc::new(Mutex::new(Published {
            at: now,
            chart: ChartSnapshot::default(),
        }));
        let mut charts = lock(&shared.charts);
        charts.retain(|chart| chart.strong_count() > 0);
        charts.push(Arc::downgrade(&publication));
        drop(charts);
        Self {
            key: (market, timeframe),
            shared,
            publication,
        }
    }

    pub(crate) fn matches(&self, market: &VenueSymbol, timeframe: Timeframe) -> bool {
        self.key.0 == *market && self.key.1 == timeframe
    }

    pub(crate) fn has_readers(&self) -> bool {
        self.shared.readers.load(Ordering::Acquire) > 0
    }

    pub(crate) fn publish(
        &self,
        now: Instant,
        input: Option<&Arc<Vec<Kline>>>,
        restated: u64,
        error: Option<&ProviderError>,
        freshness: Freshness,
        warmed: bool,
    ) {
        let mut publication = lock(&self.publication);
        publication.at = now;
        publication.chart.warmed = warmed;
        let snapshot = &mut publication.chart.snapshot;
        if let Some(bars) = input.filter(|_| self.has_readers()) {
            let start = bars
                .len()
                .saturating_sub(history::SCRIPT_DEPTH + history::PAGE);
            if start == 0 {
                snapshot.bars = Arc::clone(bars);
            } else if !same_bars(&snapshot.bars, &bars[start..]) {
                snapshot.bars = Arc::new(bars[start..].to_vec());
            }
        } else if !snapshot.bars.is_empty() {
            snapshot.bars = Arc::default();
        }
        snapshot.restated = restated;
        snapshot.error = error.cloned();
        snapshot.freshness = freshness;
    }
}

pub(crate) struct Reader {
    shared: Arc<Shared>,
}

impl Reader {
    pub(crate) fn new(market: &VenueSymbol, timeframe: Timeframe) -> Self {
        let shared = find(market, timeframe);
        shared.readers.fetch_add(1, Ordering::AcqRel);
        Self { shared }
    }

    /// Among charts of the same dataset, prefer an available answer, then the longest history.
    pub(crate) fn chart(&mut self, now: Instant) -> Option<ChartSnapshot> {
        lock(&self.shared.charts)
            .iter()
            .filter_map(Weak::upgrade)
            .filter_map(|publication| {
                let publication = lock(&publication);
                (now.saturating_duration_since(publication.at) < CHART_LEASE)
                    .then(|| publication.chart.clone())
            })
            .max_by_key(|chart| {
                let snapshot = &chart.snapshot;
                (
                    !snapshot.bars.is_empty(),
                    snapshot.error.is_none(),
                    snapshot.bars.last().map(|bar| bar.open_time),
                    snapshot.bars.len(),
                )
            })
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.shared.readers.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The latest chart/alert fetch, shared if another worker asked for the same depth and data
/// revision. The short window covers ownership handoff as well as requests dispatched together.
pub(super) fn fetch(
    market: &VenueSymbol,
    timeframe: Timeframe,
    limit: u32,
    reload: Option<Reload>,
    make: impl FnOnce() -> FetchResult,
) -> FetchResult {
    let shared = find(market, timeframe);
    let mut fetched = lock(&shared.fetch);
    let version = changes::version_of(market.source(), market.as_str());
    if let Some(answer) = &*fetched
        && answer.limit == limit
        && (reload.is_none() || reload == answer.reload)
        && answer.version == version
        && answer.at.elapsed() < SHARED_FETCH
    {
        return answer.result.clone();
    }
    let result = make();
    *fetched = Some(Fetched {
        reload,
        limit,
        version,
        at: Instant::now(),
        result: result.clone(),
    });
    result
}

/// The `count` candles before `end`. Interactive Brokers may not answer for the years before a
/// stock was listed, and a long page that reaches them would lose the candles it does have: once
/// its venue found that out, the page is a short one. Weeks and months are read in short pages from
/// the start, which already hold decades of days.
pub(crate) fn older(
    market: &VenueSymbol,
    timeframe: Timeframe,
    end: i64,
    count: usize,
) -> Result<Vec<Kline>, ProviderError> {
    let short = || {
        let ibkr = &super::wiring::venues().ibkr;
        // IBKR Desktop sends at most a thousand bars an answer, of which there are few a minute.
        super::ibkr::reads_desktop() || ibkr.answers_short_pages(market, timeframe)
    };
    older_from(market.source(), timeframe, count, short, |count| {
        super::fetch_candles(&CandleRequest::between(market, timeframe, 0, end, count))
    })
}

fn older_from(
    source: DataSource,
    timeframe: Timeframe,
    count: usize,
    short: impl Fn() -> bool,
    read: impl Fn(usize) -> Result<Vec<Kline>, ProviderError>,
) -> Result<Vec<Kline>, ProviderError> {
    let long = timeframe.nominal_ms() > Timeframe::DAY_1.nominal_ms();
    read(if source == DataSource::Ibkr && (long || short()) {
        count.min(history::PAGE)
    } else {
        count
    })
}

/// A page shared by charts and alerts that already have the same earliest candle.
pub(crate) fn page(
    market: &VenueSymbol,
    timeframe: Timeframe,
    end: i64,
) -> Result<Vec<Kline>, ProviderError> {
    let shared = find(market, timeframe);
    let mut fetched = lock(&shared.page);
    let version = changes::version_of(market.source(), market.as_str());
    if let Some(answer) = &*fetched
        && answer.end == end
        && answer.version == version
        && answer.at.elapsed() < SHARED_FETCH
    {
        return answer.result.clone();
    }
    let result = older(market, timeframe, end, history::page(market.source()));
    *fetched = Some(FetchedPage {
        end,
        version,
        at: Instant::now(),
        result: result.clone(),
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market::error::ErrorKind;

    #[test]
    fn a_reload_skips_a_recent_error_but_coalesces_identical_panes() {
        let market = VenueSymbol::new(DataSource::Ibkr, "RELOAD-SHARING");
        let tf = Timeframe::DAY_1;
        let _chart = ChartPublisher::new(market.clone(), tf, Instant::now());
        assert!(
            fetch(&market, tf, 20, None, || Err(ProviderError::interrupted(
                DataSource::Ibkr
            )))
            .is_err()
        );
        for reload in [
            Reload::Manual(Instant::now()),
            Reload::Restored(Instant::now()),
        ] {
            let result = fetch(&market, tf, 20, Some(reload), || {
                Ok(Vec::<Kline>::new().into())
            });
            assert!(result.is_ok());
            assert!(
                fetch(&market, tf, 20, Some(reload), || panic!(
                    "sibling refetched"
                ))
                .is_ok()
            );
        }
    }

    #[test]
    fn a_page_that_fails_is_asked_for_once_here_and_weeks_are_short_pages() {
        let asked = |source, timeframe, kind: Option<ErrorKind>| {
            let counts = std::cell::RefCell::new(Vec::new());
            let _ = older_from(
                source,
                timeframe,
                5_000,
                || false,
                |count| {
                    counts.borrow_mut().push(count);
                    match &kind {
                        Some(kind) => Err(ProviderError::new(source, kind.clone())),
                        None => Ok(Vec::new()),
                    }
                },
            );
            counts.into_inner()
        };
        let (ibkr, day) = (DataSource::Ibkr, Timeframe::DAY_1);
        assert_eq!(asked(ibkr, day, None), [5_000]);
        // Its venue found that long pages of this series are not answered.
        let short = older_from(
            ibkr,
            day,
            5_000,
            || true,
            |count| {
                assert_eq!(count, 1_000);
                Ok(Vec::new())
            },
        );
        assert!(short.is_ok());
        // Whether a shorter one is worth asking for is the venue's to decide.
        for kind in [
            ErrorKind::Interrupted,
            ErrorKind::Malformed("1970".into()),
            ErrorKind::Refused(Some("connected from a different IP address".into())),
            ErrorKind::RateLimited,
        ] {
            assert_eq!(asked(ibkr, day, Some(kind)), [5_000]);
        }
        assert_eq!(asked(ibkr, Timeframe::WEEK_1, None), [1_000]);
        assert_eq!(
            asked(DataSource::MetaTrader, Timeframe::WEEK_1, None),
            [5_000]
        );
    }

    #[test]
    fn a_reader_is_handed_the_same_copy_until_a_bar_changes_volume_or_not() {
        let now = Instant::now();
        for (name, volume) in [("COPY-VOLUME", 3.0), ("COPY-NO-VOLUME", f64::NAN)] {
            let market = VenueSymbol::new(DataSource::Ibkr, name);
            let publisher = ChartPublisher::new(market.clone(), Timeframe::MINUTE_1, now);
            let mut reader = Reader::new(&market, Timeframe::MINUTE_1);
            let mut bars = Arc::new(vec![
                Kline {
                    open_time: 0,
                    close_time: 59_999,
                    open: 1.0,
                    high: 1.0,
                    low: 1.0,
                    close: 1.0,
                    volume,
                };
                history::SCRIPT_DEPTH + history::PAGE + 1
            ]);
            let mut read = |bars: &Arc<Vec<Kline>>| {
                publisher.publish(now, Some(bars), 0, None, Freshness::default(), true);
                reader.chart(now).expect("a chart").snapshot.bars
            };
            let short = Arc::new(bars[..3].to_vec());
            assert!(Arc::ptr_eq(&short, &read(&short)));
            let first = read(&bars);
            assert_eq!(first.len(), bars.len() - 1);
            assert!(Arc::ptr_eq(&first, &read(&bars)), "{name}");
            Arc::make_mut(&mut bars)[2].close = 0.5;
            let changed = read(&bars);
            assert!(!Arc::ptr_eq(&first, &changed) && changed[1].close == 0.5);
        }
    }
}
