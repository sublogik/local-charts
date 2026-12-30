//! What one second of the alert runtime costs the app thread, and the toolbar frame after it.
//!
//! Run on each revision, in release mode:
//! `cargo test --release -p local-charts --lib alert_second_cost -- --ignored --nocapture --test-threads=1`
//! `ALERT_BENCH_SYNC=1` repeats it with device sync on.

use super::*;
use crate::app::{PersistedTab, personal};
use crate::model::SavedView;
use crate::model::alert::notification::NotificationContent;
use crate::model::alert::{
    AlertAsset, AlertCondition, AlertDeliveryRecord, AlertDeliveryState, AlertFrequency,
    AlertPersistenceSnapshot, AlertRuntimeCommand, AlertRuntimeCommandPayload, AlertTriggerEvent,
    PriceAlert,
};
use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
use crate::service::sound::{Sound, Sounder};
use crate::service::watchlist_quotes::{Config, QuoteProvider, Supply};
use crate::store::Store;
use crate::store::watchlist::WatchlistStore;
use crate::workspace::ChartWorkspace;
use local_charts_market::error::ProviderError;
use local_charts_market::venue::quotes::{Outcome, QuoteRequest};
use local_charts_market_core::{DataSource, InstrumentId, Listing};
use rusqlite::ffi;
use std::ffi::{c_int, c_uint, c_void};

const T0: i64 = 1_700_000_000_000;
/// The seconds each case simulates: long enough to hold whatever is saved less than every second.
const SECONDS: i64 = 60;

pub(in crate::app) struct Quiet;

impl Notifier for Quiet {
    fn deliver(&self, _: &NotificationContent) -> Result<(), String> {
        Ok(())
    }
}

impl Sounder for Quiet {
    fn play(&self, _: Sound) {}

    fn play_alert(&self, _: crate::model::alert::AlertSoundChoice) {}
}

pub(in crate::app) struct NoNetwork;

impl QuoteProvider for NoNetwork {
    fn supply(&self, _: Listing) -> Supply {
        Supply::Polled
    }

    fn quotes(&self, _: Listing, _: &[QuoteRequest]) -> Result<Outcome, ProviderError> {
        Ok(Outcome::default())
    }

    fn batch_size(&self, _: Listing) -> usize {
        usize::MAX
    }

    fn resolve_chain(&self, _: DataSource, _: &str) -> Option<String> {
        None
    }
}

/// SQL run on the store's connection.
#[derive(Default)]
struct Sql {
    statements: u64,
    writes: u64,
}

unsafe extern "C" fn ran(
    _: c_uint,
    counts: *mut c_void,
    statement: *mut c_void,
    _: *mut c_void,
) -> c_int {
    // SAFETY: `counted` passes a live `Sql`, and SQLite a live statement, for the trace's length.
    unsafe {
        let counts = &mut *counts.cast::<Sql>();
        counts.statements += 1;
        counts.writes += u64::from(ffi::sqlite3_stmt_readonly(statement.cast()) == 0);
    }
    0
}

/// Runs `f` and returns the SQL it ran and the KB of pages it wrote.
fn counted(store: &SharedStore, f: impl FnOnce()) -> (Sql, f64) {
    let mut counts = Box::new(Sql::default());
    // SAFETY: the connection outlives this function: the store is borrowed for all of it.
    let db = unsafe { lock(store).raw_connection().handle() };
    let (mut pages, mut peak) = (0, 0);
    let written = ffi::SQLITE_DBSTATUS_CACHE_WRITE;
    // SAFETY: `counts` outlives the trace, which ends before it is dropped.
    unsafe {
        ffi::sqlite3_db_status(db, written, &mut pages, &mut peak, 1);
        let mask = ffi::SQLITE_TRACE_PROFILE as c_uint;
        ffi::sqlite3_trace_v2(db, mask, Some(ran), (&raw mut *counts).cast());
    }
    f();
    // SAFETY: as above.
    unsafe {
        ffi::sqlite3_trace_v2(db, 0, None, std::ptr::null_mut());
        ffi::sqlite3_db_status(db, written, &mut pages, &mut peak, 1);
    }
    (*counts, f64::from(pages) * 4.0)
}

/// This thread's CPU time in ms.
#[cfg(windows)]
fn cpu_ms() -> f64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut born, mut gone, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the four outputs are live for the call.
    unsafe {
        GetThreadTimes(
            GetCurrentThread(),
            &mut born,
            &mut gone,
            &mut kernel,
            &mut user,
        )
    };
    let ms = |time: FILETIME| {
        ((u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)) as f64 / 1e4
    };
    ms(kernel) + ms(user)
}

/// Elsewhere the wall clock stands in.
#[cfg(not(windows))]
fn cpu_ms() -> f64 {
    static START: std::sync::LazyLock<std::time::Instant> =
        std::sync::LazyLock::new(std::time::Instant::now);
    START.elapsed().as_secs_f64() * 1e3
}

fn instrument(n: u64) -> InstrumentId {
    InstrumentId::new(DataSource::Binance, format!("S{n}USDT"))
}

fn asset(n: u64) -> AlertAsset {
    AlertAsset::new(instrument(n), "BTC", "Bitcoin")
}

struct Bench {
    store: SharedStore,
    host: AlertHost,
    runner: AlertRuntimeRunner,
    book: WatchlistQuoteBook,
    coordinator: WatchlistQuoteCoordinator,
    alerts: u64,
    now: i64,
    path: std::path::PathBuf,
}

impl Bench {
    fn new(alerts: u64, events: u64) -> Self {
        let path = crate::store::other_writer::database(&format!("alert-bench-{alerts}-{events}"));
        let store = Arc::new(Mutex::new(Store::open(&path).unwrap()));
        let snapshot = AlertPersistenceSnapshot {
            alerts: (0..alerts)
                .map(|n| {
                    let condition = AlertCondition::CrossesAbove { target: 100.0 };
                    let mut alert = PriceAlert::new(asset(n), condition, T0);
                    alert.id = n + 1;
                    alert.frequency = AlertFrequency::EveryTime;
                    alert
                })
                .collect(),
            history: (0..events)
                .map(|n| AlertTriggerEvent {
                    id: n + 1,
                    alert_id: n % alerts.max(1) + 1,
                    asset: asset(n % alerts.max(1)),
                    observed_value: 101.0,
                    target: 100.0,
                    unit: Default::default(),
                    timestamp_ms: T0 - 1_000_000_000 + n as i64,
                    quote_fingerprint: "1700000000000".into(),
                    origin: Default::default(),
                    delivery: AlertDeliveryRecord {
                        state: AlertDeliveryState::Delivered,
                        ..Default::default()
                    },
                    sound: None,
                })
                .collect(),
            ..Default::default()
        };
        let host = {
            let store = lock(&store);
            store
                .save_alert_snapshot_and_acknowledge(&snapshot, &[])
                .unwrap();
            if std::env::var_os("ALERT_BENCH_SYNC").is_some() {
                let mut state = store.ensure_sync_state("PC", "hw").unwrap();
                state.enabled = true;
                state.initial_sync_done = true;
                store.save_sync_state(&state).unwrap();
            }
            AlertHost::load(&store, T0)
        };
        let book = WatchlistQuoteBook::default();
        let coordinator = WatchlistQuoteCoordinator::with_provider(
            // A book of its own: with no network it would mark the test's quotes as gone.
            WatchlistQuoteBook::default(),
            Arc::new(|| {}),
            Arc::new(NoNetwork),
            Config::default(),
        );
        let mut bench = Self {
            store,
            host,
            runner: AlertRuntimeRunner::new(AlertRuntimeOwner::App),
            book,
            coordinator,
            alerts,
            now: T0,
            path,
        };
        // The first ticks take the runtime over and set each alert's side.
        bench.quote(0..alerts, 90.0);
        for _ in 0..3 {
            bench.second();
        }
        bench
    }

    fn quote(&self, which: std::ops::Range<u64>, last: f64) {
        let quotes = which.map(|n| {
            let quote = WatchlistQuote {
                last: Some(last),
                timestamp_ms: Some(self.now + 1_000),
                freshness: Freshness::Live,
                ..Default::default()
            };
            (instrument(n).key(), quote)
        });
        self.book.apply(quotes.collect());
    }

    /// One second of the runtime; how many alerts fired.
    fn second(&mut self) -> usize {
        self.now += 1_000;
        self.runner
            .tick(
                &mut self.host,
                &self.store,
                &self.book,
                &self.coordinator,
                &Quiet,
                &Quiet,
                &HashMap::new(),
                AlertServiceState::Unavailable,
                self.now,
            )
            .len()
    }

    /// `SECONDS` seconds of `each`, counted once and timed three times. All numbers per second.
    fn report(&mut self, label: &str, mut each: impl FnMut(&mut Self, i64)) {
        let store = Arc::clone(&self.store);
        let mut minute = |bench: &mut Self| {
            for second in 0..SECONDS {
                each(bench, second);
            }
        };
        let (sql, kb) = counted(&store, || minute(self));
        // The system counts CPU time in steps of about 16 ms: a batch is as many minutes as it
        // takes to make one step a small part of it.
        let mut cpu: Vec<f64> = (0..3)
            .map(|_| {
                let (start, mut minutes) = (cpu_ms(), 0);
                while cpu_ms() - start < 300.0 {
                    minute(self);
                    minutes += 1;
                }
                (cpu_ms() - start) / (SECONDS * minutes) as f64
            })
            .collect();
        cpu.sort_by(f64::total_cmp);
        let per = |count: u64| count as f64 / SECONDS as f64;
        println!(
            "{label:<44} statements {:>8.2}  writing {:>8.2}  KB {:>8.1}  cpu ms {:.4} [{:.4}..{:.4}]",
            per(sql.statements),
            per(sql.writes),
            kb / SECONDS as f64,
            cpu[1],
            cpu[0],
            cpu[2],
        );
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        if let Some(folder) = self.path.parent() {
            // The open database keeps its files on Windows: the next run of a case clears them.
            std::fs::remove_dir_all(folder).ok();
        }
    }
}

fn workspace(store: &SharedStore, layouts: u64) -> ChartWorkspace {
    let PersistedTab::Chart(desk) = personal::desk() else {
        unreachable!()
    };
    let views: Vec<_> = (1..=layouts)
        .map(|id| SavedView {
            id,
            name: format!("Layout {id}"),
            timeframe: desk.timeframe,
            charts: desk.charts.clone(),
            columns: Some(desk.columns.clone()),
            sync: desk.sync,
            panels: None,
            created_at_ms: 1_000,
            last_opened_at_ms: None,
            candle_count: 0,
            autosave: None,
        })
        .collect();
    lock(store).replace_saved_views(&views).unwrap();
    let quotes = WatchlistQuoteBook::default();
    let coordinator = WatchlistQuoteCoordinator::with_provider(
        quotes.clone(),
        Arc::new(|| {}),
        Arc::new(NoNetwork),
        Config::default(),
    );
    ChartWorkspace::restored(
        *desk,
        Arc::new(Mutex::new(WatchlistStore::new(Arc::clone(store)))),
        quotes,
        coordinator,
        Arc::clone(store),
        &egui::Context::default(),
    )
}

#[test]
#[ignore = "manual benchmark of the alert runtime's second"]
fn alert_second_cost() {
    for (alerts, events) in [(0, 0), (1, 1), (20, 200), (100, 1_000), (500, 2_000)] {
        let mut bench = Bench::new(alerts, events);
        let case = |name: &str| format!("{alerts} alerts, {events} events: {name}");
        bench.report(&case("idle"), |bench, _| assert_eq!(bench.second(), 0));
        if alerts == 0 {
            continue;
        }
        let mut price = 90.0;
        bench.report(&case("every price moves"), |bench, _| {
            price = if price == 90.0 { 91.0 } else { 90.0 };
            bench.quote(0..bench.alerts, price);
            assert_eq!(bench.second(), 0);
        });
        bench.report(&case("one alert fires every 2 s"), |bench, second| {
            bench.quote(0..1, if second % 2 == 0 { 90.0 } else { 110.0 });
            assert_eq!(bench.second(), usize::from(second % 2 == 1));
        });
        bench.report(&case("one edit a second"), |bench, second| {
            let mut alert = bench.host.snapshot().alerts[0].clone();
            alert.note = format!("note {second}");
            let payload = AlertRuntimeCommandPayload::Save {
                alert: Box::new(alert),
                baseline: Some(90.0),
            };
            lock(&bench.store)
                .enqueue_alert_command(&AlertRuntimeCommand::new(payload, bench.now))
                .unwrap();
            assert_eq!(bench.second(), 0);
        });
    }
}

#[test]
#[ignore = "manual benchmark of the alert runtime's second"]
fn alert_second_and_toolbar_cost() {
    for layouts in [1, 10, 50, 200] {
        let mut bench = Bench::new(20, 200);
        let mut workspace = workspace(&bench.store, layouts);
        let ctx = egui::Context::default();
        let mut frame = || {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let ctx = ui.ctx().clone();
                workspace.draw_toolbar(ui, &ctx);
            });
            out.textures_delta.clear();
        };
        for _ in 0..3 {
            frame();
        }
        bench.report(
            &format!("{layouts} layouts: toolbar frame alone"),
            |_, _| {
                frame();
            },
        );
        bench.report(
            &format!("{layouts} layouts: idle second, then frame"),
            |bench, _| {
                assert_eq!(bench.second(), 0);
                frame();
            },
        );
        let mut price = 90.0;
        bench.report(
            &format!("{layouts} layouts: prices move, then frame"),
            |bench, _| {
                price = if price == 90.0 { 91.0 } else { 90.0 };
                bench.quote(0..bench.alerts, price);
                assert_eq!(bench.second(), 0);
                frame();
            },
        );
    }
}
