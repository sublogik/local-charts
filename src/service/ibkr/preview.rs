//! Passive chart silhouettes, never a source of market data. The preview has
//! neither volume nor candle close times and cannot be consumed by a study,
//! an order, a quote, a replay or an alert. A definitive provider answer always wins.
use super::Connection;
use crate::service::cache::disk::{self, DiskCache, Kind};
use crate::service::notify::Notify;
use crate::service::work_queue::{Pending, WorkQueue};
use local_charts_market::error::{ErrorKind, ProviderError};
use local_charts_market_core::cache::{Budget, Class, Resident};
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol, lock::lock};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

pub(crate) const SETTING: &str = "ibkr.saveChartPreviews";
const BARS: usize = 300;
const ENTRIES: usize = 64;
const DAY: i64 = 86_400_000;
const MAX_AGE: i64 = 3 * DAY;
const REFRESH: i64 = 60_000;
static FILES: WorkQueue = WorkQueue::new(1);

struct Held {
    key: String,
    saved_ms: i64,
    picture: Resident<Picture>,
    pending: Option<Arc<Picture>>,
}

struct Shelf {
    keep: AtomicBool,
    epoch: AtomicU64,
    held: Mutex<VecDeque<Held>>,
    pool: Budget,
}

impl Default for Shelf {
    fn default() -> Self {
        Self {
            keep: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            held: Mutex::default(),
            pool: crate::service::cache::memory().clone(),
        }
    }
}

fn shelf() -> &'static Shelf {
    static SHELF: std::sync::OnceLock<Shelf> = std::sync::OnceLock::new();
    SHELF.get_or_init(Shelf::default)
}

/// Existing Gateway windows must not restore previews after a cache clear,
/// a change of endpoint or a switch between Desktop and TWS.
pub(crate) fn memory_epoch() -> u64 {
    shelf().epoch.load(Ordering::Acquire)
}

pub(crate) fn enabled() -> bool {
    shelf().keep.load(Ordering::Acquire)
}

pub(crate) fn enable(value: bool) {
    if value != shelf().keep.swap(value, Ordering::AcqRel) {
        clear_memory();
    }
}

pub(crate) fn clear_memory() {
    shelf().clear();
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Picture {
    key: String,
    pub(crate) saved_ms: i64,
    pub(crate) rows: Vec<(i64, [f64; 4])>,
}

impl Picture {
    #[cfg(test)]
    pub(crate) fn sample() -> Self {
        let price = |i: f64| 120. + i * 0.09 + (i * 0.19).sin() * 2.2 + (i * 1.38).cos() * 0.7;
        Self {
            key: String::new(),
            saved_ms: crate::clock::now_ms() - 180_000,
            rows: (1..=100)
                .map(|i| {
                    let open = price(i as f64 - 1.);
                    let close = price(i as f64);
                    (
                        i,
                        [open, open.max(close) + 0.45, open.min(close) - 0.25, close],
                    )
                })
                .collect(),
        }
    }

    fn valid(&self, key: &str, now: i64) -> bool {
        self.key == key
            && (0..=MAX_AGE).contains(&now.saturating_sub(self.saved_ms))
            && (2..=BARS).contains(&self.rows.len())
            && self.rows.windows(2).all(|pair| pair[0].0 < pair[1].0)
            && self.rows.iter().all(|(_, [open, high, low, close])| {
                [open, high, low, close].iter().all(|v| v.is_finite())
                    && high >= open
                    && high >= close
                    && low <= open
                    && low <= close
            })
    }
}

/// A local Gateway that has not reopened its port yet can still reconnect.
/// Refusals, sign-in and configuration problems need their own instructions.
pub(crate) fn keeps_preview(error: &ProviderError) -> bool {
    error.venue.source == DataSource::Ibkr
        && matches!(
            error.kind,
            ErrorKind::Interrupted | ErrorKind::RateLimited | ErrorKind::NotListening
        )
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Ticket {
    key: String,
    epoch: u64,
    generation: u64,
    persistent: bool,
    window: Option<(
        String,
        local_charts_market::ports::gateway::BarFeed,
        local_charts_market_core::market::bucket::FoldPlan,
    )>,
}

impl Shelf {
    fn clear(&self) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
        lock(&self.held).clear();
    }

    fn ticket(
        &self,
        market: &VenueSymbol,
        tf: Timeframe,
        connection: &Connection,
        desktop: bool,
        disk: &DiskCache,
    ) -> Option<Ticket> {
        if market.source() != DataSource::Ibkr {
            return None;
        }
        let market = market.clone().for_timeframe(tf);
        let identity = (
            connection.host.as_str(),
            connection.port,
            market.as_str(),
            market.session(),
            market.continuous_adjustment(),
            market.close_basis(),
            tf,
        );
        let feed = local_charts_market::ports::gateway::BarFeeds::for_market(&market, tf).primary;
        Some(Ticket {
            // What one program sent is not shown for the other.
            key: disk::digest_name(&format!(
                "ibkr-preview-v1:{identity:?}{}",
                if desktop { ":desktop" } else { "" }
            )),
            epoch: self.epoch.load(Ordering::Acquire),
            generation: disk.generation(),
            persistent: self.keep.load(Ordering::Acquire) && disk.is_enabled(),
            window: (!desktop && DataSource::Ibkr.is_continuous_future(market.as_str()))
                .then(|| market.plan(tf))
                .flatten()
                .map(|plan| (market.as_str().to_owned(), feed, plan)),
        })
    }

    fn current(&self, disk: &DiskCache, ticket: &Ticket) -> bool {
        self.epoch.load(Ordering::Acquire) == ticket.epoch && disk.generation() == ticket.generation
    }

    fn held(&self, disk: &DiskCache, ticket: &Ticket, now: i64) -> Option<Arc<Picture>> {
        let entries = lock(&self.held);
        if !self.current(disk, ticket) {
            return None;
        }
        entries
            .iter()
            .find(|p| {
                p.key == ticket.key && (0..=MAX_AGE).contains(&now.saturating_sub(p.saved_ms))
            })
            .and_then(|entry| entry.picture.get())
    }

    /// Replace only an older version. A late file read must never
    /// overwrite a new answer from the provider.
    fn insert(
        &self,
        entries: &mut VecDeque<Held>,
        picture: &Arc<Picture>,
        pending: bool,
        saved: bool,
    ) {
        entries.retain(|entry| entry.key != picture.key && entry.picture.is_resident());
        while entries.len() >= ENTRIES {
            let Some(index) = entries.iter().rposition(|entry| !entry.picture.is_pinned()) else {
                break;
            };
            entries.remove(index);
        }
        let bytes = size_of::<Picture>()
            + picture.key.capacity()
            + picture.key.len()
            + picture.rows.capacity() * size_of::<(i64, [f64; 4])>();
        entries.push_front(Held {
            key: picture.key.clone(),
            saved_ms: picture.saved_ms,
            picture: self.pool.keep(
                if saved {
                    Class::SavedHistory
                } else {
                    Class::Candles
                },
                bytes,
                picture.clone(),
            ),
            pending: pending.then(|| picture.clone()),
        });
    }

    fn restore(&self, disk: &DiskCache, ticket: &Ticket, now: i64) -> Option<Arc<Picture>> {
        if !ticket.persistent || !self.current(disk, ticket) {
            return None;
        }
        let stored = disk.read_bounded(Kind::Candles, &ticket.key, 64 * 1024)?;
        let picture: Picture = serde_json::from_slice(&stored.bytes).ok()?;
        let mut entries = lock(&self.held);
        if !picture.valid(&ticket.key, now) || !self.current(disk, ticket) {
            return None;
        }
        if let Some(newer) = entries
            .iter()
            .find(|e| e.key == ticket.key && e.saved_ms >= picture.saved_ms)
            && let Some(held) = newer.picture.get()
        {
            return held.valid(&ticket.key, now).then_some(held);
        }
        let picture = Arc::new(picture);
        self.insert(&mut entries, &picture, false, true);
        Some(picture)
    }

    fn remember(
        &self,
        disk: &DiskCache,
        ticket: &Ticket,
        bars: &[Kline],
        now: i64,
    ) -> Option<Arc<Picture>> {
        // Let the full preview replace a continuous chart's short opening
        // slice. Smaller increases and ordinary refreshes keep the throttle.
        let kept = |p: &Picture| {
            let fills_window = ticket.window.is_some() && p.rows.len() < BARS && bars.len() >= BARS;
            !fills_window && now.saturating_sub(p.saved_ms) < REFRESH
        };
        if bars.len() < 2 || self.held(disk, ticket, now).is_some_and(|p| kept(&p)) {
            return None;
        }
        let picture = Arc::new(Picture {
            key: ticket.key.clone(),
            saved_ms: now,
            rows: bars[bars.len().saturating_sub(BARS)..]
                .iter()
                .map(|b| (b.open_time, [b.open, b.high, b.low, b.close]))
                .collect(),
        });
        if !picture.valid(&ticket.key, now) {
            return None;
        }
        let mut entries = lock(&self.held);
        if !self.current(disk, ticket)
            || entries.iter().any(|p| {
                p.key == ticket.key
                    && (p.saved_ms > now || p.picture.get().is_some_and(|held| kept(&held)))
            })
        {
            return None;
        }
        self.insert(&mut entries, &picture, ticket.persistent, false);
        Some(picture)
    }

    fn persist(&self, disk: &DiskCache, ticket: &Ticket, picture: &Arc<Picture>) -> bool {
        if !ticket.persistent || picture.key != ticket.key || !self.current(disk, ticket) {
            return false;
        }
        // FILES serializes the writes. The jobs themselves can be
        // enqueued in either order by two callers.
        let owns = |entry: &Held| {
            entry
                .pending
                .as_ref()
                .is_some_and(|p| Arc::ptr_eq(p, picture))
        };
        if !lock(&self.held).iter().any(owns) {
            return false;
        }
        let Ok(bytes) = serde_json::to_vec(&**picture) else {
            return false;
        };
        if !self.current(disk, ticket)
            || !disk.write(Kind::Candles, &ticket.key, &bytes, ticket.generation)
        {
            return false;
        }
        if let Some(entry) = lock(&self.held).iter_mut().find(|entry| owns(entry)) {
            entry.picture.mark_saved();
            entry.pending = None;
        }
        true
    }
}

impl Ticket {
    pub(crate) fn new(market: &VenueSymbol, tf: Timeframe) -> Option<Self> {
        if market.source() != DataSource::Ibkr {
            return None;
        }
        shelf().ticket(
            market,
            tf,
            &crate::service::wiring::gateway::preview_connection(),
            super::reads_desktop(),
            disk::global(),
        )
    }

    /// A study, comparison or earlier chart might already have fetched the
    /// current contract's history, without ever having saved a chart preview.
    fn warm_window(&self, now: i64) -> Option<Arc<Picture>> {
        let (ticker, feed, plan) = self.window.as_ref()?;
        // An hourly chart takes its bars from half hours. Keep that same grid
        // and cap the work of a first frame even for a custom interval.
        let count = plan.session_count(BARS).min(2_000);
        let (saved_ms, bars) = crate::service::wiring::gateway::continuous_preview(
            ticker,
            plan.base(),
            *feed,
            self.epoch,
            now,
            count,
        )?;
        let candles = bars
            .into_iter()
            .map(|b| b.candle(plan.base(), plan.grid()))
            .collect::<Option<Vec<_>>>()?;
        // Even a short window can begin partway through an hour.
        let first = candles.first()?.open_time;
        let rows = plan
            .shape_since(candles, count, first, BARS)
            .into_iter()
            .map(|b| (b.open_time, [b.open, b.high, b.low, b.close]))
            .collect();
        let picture = Picture {
            key: self.key.clone(),
            saved_ms,
            rows,
        };
        picture.valid(&self.key, now).then(|| Arc::new(picture))
    }

    pub(crate) fn lookup(&self, previous: Option<Preview>, notify: Notify) -> Option<Preview> {
        // A forced provider refresh doesn't invalidate the passive picture.
        // Preserve the original disk read even if history repeatedly fails first.
        if let Some(previous) = previous
            && previous.ticket == *self
            && (previous.reading.is_some() || previous.picture().is_some())
        {
            return Some(previous);
        }
        let now = crate::clock::now_ms();
        let cached = shelf()
            .held(disk::global(), self, now)
            .or_else(|| self.warm_window(now));
        let mut reading = None;
        if cached.is_none() {
            if !self.persistent {
                return None;
            }
            let ticket = self.clone();
            reading = Some(FILES.start(Some(notify), move || {
                shelf().restore(disk::global(), &ticket, crate::clock::now_ms())
            }));
        }
        Some(Preview {
            ticket: self.clone(),
            cached,
            reading,
        })
    }

    pub(crate) fn save(self, bars: &[Kline], provided_ms: i64) {
        if let Some(picture) = shelf().remember(disk::global(), &self, bars, provided_ms)
            && self.persistent
        {
            FILES.submit(move || {
                shelf().persist(disk::global(), &self, &picture);
            });
        }
    }
}

pub(crate) struct Preview {
    ticket: Ticket,
    cached: Option<Arc<Picture>>,
    reading: Option<Pending<Option<Arc<Picture>>>>,
}

impl Preview {
    /// Complete a simulated file read on demand, without touching the shared cache.
    #[cfg(test)]
    pub(crate) fn pending_sample(
        market: &VenueSymbol,
        tf: Timeframe,
    ) -> (Self, impl FnOnce() -> bool + use<>) {
        let ticket = Ticket::new(market, tf).expect("IBKR preview");
        let mut picture = Picture::sample();
        picture.key.clone_from(&ticket.key);
        let (send, receive) = std::sync::mpsc::channel();
        (
            Self {
                ticket,
                cached: None,
                reading: Some(Pending::from_receiver(receive)),
            },
            move || send.send(Some(Arc::new(picture))).is_ok(),
        )
    }

    pub(crate) fn poll(&mut self) {
        if let Some(picture) = self.reading.as_mut().and_then(|r| r.poll_or(|| None)) {
            self.reading = None;
            self.cached = picture;
        }
    }

    pub(crate) fn picture(&self) -> Option<&Picture> {
        let picture = self.cached.as_deref()?;
        (shelf().current(disk::global(), &self.ticket)
            && (0..=MAX_AGE).contains(&crate::clock::now_ms().saturating_sub(picture.saved_ms)))
        .then_some(picture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::cache::disk::testing::TempCache;
    use local_charts_market_core::market::session::SessionMode;

    const THEN: i64 = 1_798_000_000_000;
    const TF: Timeframe = Timeframe::MINUTE_5;
    fn market() -> VenueSymbol {
        VenueSymbol::new(DataSource::Ibkr, "AAPL")
    }
    fn samples() -> Vec<Kline> {
        (0..(BARS as i64 + 2))
            .map(|i| Kline {
                open_time: i * 300_000,
                close_time: (i + 1) * 300_000 - 1,
                open: 2.0,
                high: 5.0,
                low: 0.5,
                close: 4.0,
                volume: 1000.0,
            })
            .collect()
    }

    #[test]
    fn memory_by_default_and_persisted_only_for_the_identical_listing_and_scope() {
        let temp = TempCache::new();
        let d = &temp.cache;
        let shelf = Shelf::default();
        let c = Connection::default();
        let first = shelf.ticket(&market(), TF, &c, false, d).unwrap();
        let picture = shelf.remember(d, &first, &samples(), THEN).unwrap();
        assert_eq!(picture.rows.len(), BARS);
        assert_eq!(picture.rows[0].0, 600_000);
        assert!(shelf.held(d, &first, THEN + 1).is_some());
        assert!(!shelf.persist(d, &first, &picture));
        assert!(!d.directory(Kind::Candles).unwrap().exists());
        shelf.keep.store(true, Ordering::Release);
        shelf.clear();
        let ticket = shelf.ticket(&market(), TF, &c, false, d).unwrap();
        assert!(shelf.held(d, &ticket, THEN + 1).is_none());
        assert!(
            !shelf.persist(d, &ticket, &picture),
            "a new ticket cannot authorize an old job"
        );
        let picture = shelf.remember(d, &ticket, &samples(), THEN).unwrap();
        assert!(shelf.persist(d, &ticket, &picture));
        let read = shelf.restore(d, &ticket, THEN + 2 * DAY).unwrap();
        assert_eq!(read.rows, picture.rows);
        assert!(shelf.restore(d, &ticket, THEN + MAX_AGE + 1).is_none());
        assert!(shelf.restore(d, &ticket, THEN - 1).is_none());
        let other = Connection {
            port: Some(4001),
            ..c.clone()
        };
        for key in [
            shelf.ticket(
                &market().in_session(SessionMode::Extended),
                TF,
                &c,
                false,
                d,
            ),
            shelf.ticket(&market(), Timeframe::DAY_1, &c, false, d),
            shelf.ticket(&market(), TF, &other, false, d),
            shelf.ticket(&market(), TF, &c, true, d),
            shelf.ticket(
                &VenueSymbol::new(DataSource::Ibkr, "AAPL@MEXI.MXN.38709041"),
                TF,
                &c,
                false,
                d,
            ),
        ] {
            assert!(shelf.restore(d, &key.unwrap(), THEN).is_none());
        }
        assert!(
            shelf
                .ticket(
                    &VenueSymbol::new(DataSource::Yahoo, "AAPL"),
                    TF,
                    &c,
                    false,
                    d
                )
                .is_none()
        );
        shelf.keep.store(false, Ordering::Release);
        shelf.clear();
        let disabled = shelf.ticket(&market(), TF, &c, false, d).unwrap();
        assert!(shelf.restore(d, &disabled, THEN).is_none());
        assert!(!shelf.persist(d, &ticket, &picture));
    }

    #[test]
    fn clearing_beats_pending_saves_and_bad_or_out_of_order_data_never_draws() {
        let temp = TempCache::new();
        let d = &temp.cache;
        let shelf = Shelf::default();
        shelf.keep.store(true, Ordering::Release);
        let ticket = shelf
            .ticket(&market(), TF, &Connection::default(), false, d)
            .unwrap();
        let mut broken = samples();
        broken.swap(20, 21);
        assert!(shelf.remember(d, &ticket, &broken, THEN).is_none());
        broken.swap(20, 21);
        broken[20].high = 0.0;
        assert!(shelf.remember(d, &ticket, &broken, THEN).is_none());
        broken[20].high = f64::NAN;
        assert!(shelf.remember(d, &ticket, &broken, THEN).is_none());
        for malformed in [b"null".to_vec(), vec![0; 70_000]] {
            assert!(d.write(Kind::Candles, &ticket.key, &malformed, d.generation()));
            assert!(shelf.restore(d, &ticket, THEN).is_none());
        }
        let valid = shelf.remember(d, &ticket, &samples(), THEN).unwrap();
        assert!(shelf.remember(d, &ticket, &samples(), THEN + 1).is_none());
        assert!(shelf.persist(d, &ticket, &valid));
        d.clear(None);
        assert!(!shelf.persist(d, &ticket, &valid));
        assert!(shelf.restore(d, &ticket, THEN).is_none());
        assert!(shelf.held(d, &ticket, THEN).is_none());
    }

    #[test]
    fn a_warm_hourly_continuous_window_can_draw_before_the_next_connection() {
        use crate::service::chart_fixture::Roll;
        use local_charts_market::venue::candles::CandleRequest;

        const MCL: &str = "MCL@NYMEX.USD.CONTFUT.711280976";
        let tf = Timeframe::HOUR_1;
        let market = VenueSymbol::new(DataSource::Ibkr, MCL);
        let desk = Roll::start(MCL, crate::clock::now_ms);
        desk.fake.set_now(crate::clock::now_ms() / 1_000);
        // A study fetched this window, but a chart has never saved a picture of it.
        let bars = crate::service::fetch_candles(&CandleRequest::latest(&market, tf, 150)).unwrap();
        assert_eq!(bars.len(), 150);
        let asked = desk.fake.requests_of("historical").len();
        desk.fake.disconnect_all();
        let lookup = |tf| {
            Ticket::new(&market, tf)
                .unwrap()
                .lookup(None, Notify::new(|| {}))
        };
        let preview = lookup(tf).expect("the Gateway still has this window");
        let picture = preview.picture().expect("no worker or socket needed");
        let last = bars.last().unwrap();
        assert_eq!(
            picture.rows.last(),
            Some(&(last.open_time, [last.open, last.high, last.low, last.close]))
        );
        assert!(
            lookup(Timeframe::MINUTE_5)
                .as_ref()
                .and_then(Preview::picture)
                .is_none()
        );
        assert_eq!(desk.fake.requests_of("historical").len(), asked);
    }

    #[test]
    fn a_full_hourly_answer_replaces_the_first_screen_before_the_next_minute() {
        let temp = TempCache::new();
        let disk = &temp.cache;
        let shelf = Shelf::default();
        shelf.keep.store(true, Ordering::Release);
        let tf = Timeframe::HOUR_1;
        let continuous = VenueSymbol::new(DataSource::Ibkr, "ES@CME.USD.CONTFUT.711280990");
        let ticket = shelf
            .ticket(&continuous, tf, &Connection::default(), false, disk)
            .unwrap();
        let mut full = samples();
        for (i, bar) in full.iter_mut().enumerate() {
            bar.open_time = i as i64 * tf.nominal_ms();
            bar.close_time = bar.open_time + tf.nominal_ms() - 1;
        }
        let first = &full[full.len() - 150..];
        let short = shelf.remember(disk, &ticket, first, THEN).unwrap();
        let whole = shelf
            .remember(disk, &ticket, &full, THEN + 1)
            .expect("a 150-candle first paint must not suppress the full answer");
        assert_eq!(whole.rows.len(), BARS);
        assert!(!shelf.persist(disk, &ticket, &short));
        assert!(shelf.persist(disk, &ticket, &whole));
        assert!(shelf.remember(disk, &ticket, first, THEN + 2).is_none());
        shelf.clear();
        let cold = shelf
            .ticket(&continuous, tf, &Connection::default(), false, disk)
            .unwrap();
        assert_eq!(
            shelf.restore(disk, &cold, THEN + DAY).unwrap().rows,
            whole.rows
        );
    }

    #[test]
    fn only_the_latest_successful_write_can_release_a_preview() {
        let temp = TempCache::new();
        let disk = &temp.cache;
        let shelf = Shelf {
            pool: Budget::new(0),
            ..Default::default()
        };
        shelf.keep.store(true, Ordering::Release);
        let ticket = shelf
            .ticket(&market(), TF, &Connection::default(), false, disk)
            .unwrap();
        let old = shelf.remember(disk, &ticket, &samples(), THEN).unwrap();
        let now = THEN + REFRESH;
        let latest = shelf.remember(disk, &ticket, &samples(), now).unwrap();
        let path = disk.directory(Kind::Candles).unwrap().join(&ticket.key);
        std::fs::create_dir_all(&path).unwrap();
        assert!(!shelf.persist(disk, &ticket, &latest));
        drop(latest);
        shelf.pool.trim();
        let visible = shelf
            .held(disk, &ticket, now)
            .expect("failed save stays pinned");
        assert_eq!(visible.saved_ms, now);
        std::fs::remove_dir(&path).unwrap();
        assert!(shelf.persist(disk, &ticket, &visible));
        assert!(!shelf.persist(disk, &ticket, &old));
        shelf.pool.trim();
        assert!(shelf.held(disk, &ticket, now).is_some());
        drop(visible);
        shelf.pool.trim();
        assert!(shelf.held(disk, &ticket, now).is_none());
        let restored = shelf.restore(disk, &ticket, now).unwrap();
        assert_eq!(restored.saved_ms, now);
        assert!(Arc::ptr_eq(
            &restored,
            &shelf.held(disk, &ticket, now).unwrap()
        ));
    }
}
