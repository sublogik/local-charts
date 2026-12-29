//! Passive chart silhouettes, never a source of market data. The preview has
//! neither volume nor candle close times and cannot be consumed by a study,
//! an order, a quote, a replay or an alert. A provider answer always wins.
use super::Connection;
use crate::service::cache::disk::{self, DiskCache, Kind};
use crate::service::notify::Notify;
use crate::service::work_queue::{Pending, WorkQueue};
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

#[derive(Default)]
struct Shelf {
    keep: AtomicBool,
    epoch: AtomicU64,
    held: Mutex<VecDeque<Arc<Picture>>>,
}

fn shelf() -> &'static Shelf {
    static SHELF: std::sync::OnceLock<Shelf> = std::sync::OnceLock::new();
    SHELF.get_or_init(Shelf::default)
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

#[derive(Clone)]
pub(crate) struct Ticket {
    key: String,
    epoch: u64,
    generation: u64,
    persistent: bool,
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
        let identity = (
            connection.host.as_str(),
            connection.port,
            market.as_str(),
            market.session(),
            tf,
        );
        Some(Ticket {
            // What one program sent is not shown for the other.
            key: disk::digest_name(&format!(
                "ibkr-preview-v1:{identity:?}{}",
                if desktop { ":desktop" } else { "" }
            )),
            epoch: self.epoch.load(Ordering::Acquire),
            generation: disk.generation(),
            persistent: self.keep.load(Ordering::Acquire) && disk.is_enabled(),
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
            .cloned()
    }

    fn restore(&self, disk: &DiskCache, ticket: &Ticket, now: i64) -> Option<Arc<Picture>> {
        if !ticket.persistent || !self.current(disk, ticket) {
            return None;
        }
        let stored = disk.read_bounded(Kind::Candles, &ticket.key, 64 * 1024)?;
        let picture: Picture = serde_json::from_slice(&stored.bytes).ok()?;
        (picture.valid(&ticket.key, now) && self.current(disk, ticket)).then(|| Arc::new(picture))
    }

    fn remember(
        &self,
        disk: &DiskCache,
        ticket: &Ticket,
        bars: &[Kline],
        now: i64,
    ) -> Option<Arc<Picture>> {
        if bars.len() < 2
            || self
                .held(disk, ticket, now)
                .is_some_and(|p| now.saturating_sub(p.saved_ms) < REFRESH)
        {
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
            || entries
                .iter()
                .any(|p| p.key == ticket.key && p.saved_ms >= now)
        {
            return None;
        }
        entries.retain(|p| p.key != ticket.key);
        entries.push_front(picture.clone());
        entries.truncate(ENTRIES);
        Some(picture)
    }

    fn persist(&self, disk: &DiskCache, ticket: &Ticket, picture: &Picture) -> bool {
        if !ticket.persistent || picture.key != ticket.key || !self.current(disk, ticket) {
            return false;
        }
        let Ok(bytes) = serde_json::to_vec(picture) else {
            return false;
        };
        self.current(disk, ticket)
            && disk.write(Kind::Candles, &ticket.key, &bytes, ticket.generation)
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

    pub(crate) fn lookup(&self, notify: Notify) -> Option<Preview> {
        let cached = shelf().held(disk::global(), self, crate::clock::now_ms());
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
}
