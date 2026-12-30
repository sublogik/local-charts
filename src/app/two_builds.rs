//! One database written by two builds of the app in turn: what a person does who updates, goes back
//! and updates again. Every run is one start of a program: it reads what the last one left, checks
//! that against what that one said it left, works for a while and says what it leaves.
//!
//! `TWO_BUILDS=<empty folder> TWO_BUILDS_RUN=0 <new test program> two_builds_share_one_database
//! --ignored`, then `TWO_BUILDS_RUN=1` with the old one, and so on. The work of a run depends on its
//! number alone, so the same runs by one build in another folder must leave the same `told.txt`.
//!
//! `first_open` with `TWO_BUILDS_RUN=make` has a build write large databases, and with `open` times
//! how long a build takes to open them and to save to them for the first time.
use super::*;
use crate::app::alert::bench::{NoNetwork, Quiet};
use crate::host::alert::AlertHost;
use crate::host::alert::runtime::AlertRuntimeRunner;
use crate::model::alert::{
    AlertAsset, AlertCondition, AlertFrequency, AlertPersistenceSnapshot, AlertRuntimeCommand,
    AlertRuntimeCommandPayload, AlertRuntimeOwner, AlertServiceState, AlertState,
    AlertTriggerEvent, PriceAlert,
};
use crate::model::drawings::synced::{FIRST_ID, Scope, SyncedDrawing};
use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
use crate::model::{Anchor, Drawing, SavedView, Tool};
use crate::service::watchlist_quotes::Config;
use local_charts_market_core::InstrumentId;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt::Write;
use std::path::{Path, PathBuf};

const DATABASES: u64 = 24;
const SECONDS: i64 = 90;
const T0: i64 = 1_700_000_000_000;

struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        // xorshift64*: the same runs in every build.
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) % limit
    }
}

fn setting(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

fn rows(store: &Store, sql: &str) -> Vec<String> {
    let mut statement = store.raw_connection().prepare(sql).unwrap();
    let rows = statement.query_map([], |row| row.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

/// How often the triggers of the new build have counted a change; nothing where it has not been.
fn counted(store: &Store) -> i64 {
    let sum = "SELECT CAST(SUM(n) AS TEXT) FROM document_revision";
    let table = "SELECT name FROM sqlite_schema WHERE name = 'document_revision'";
    match rows(store, table).is_empty() {
        true => 0,
        false => rows(store, sum)[0].parse().unwrap(),
    }
}

/// Everything a person would miss: alerts and what they fired, layouts, shared drawings, the
/// session and what waits to sync. Without what no two runs share (new ids, the clock) and without
/// how far a price is from the level of an alert, which the new build saves later.
fn told(store: &Store) -> String {
    let mut text = String::new();
    let alerts = store
        .load_alert_snapshot()
        .expect("readable")
        .unwrap_or_default();
    for alert in &alerts.alerts {
        let mut row = serde_json::to_value(alert).unwrap();
        for field in ["previous_value", "previous_at_ms", "last_fingerprint"] {
            row.as_object_mut().unwrap().remove(field);
        }
        writeln!(text, "alert {row}").unwrap();
    }
    for event in &alerts.history {
        let mut row = serde_json::to_value(event).unwrap();
        row.as_object_mut().unwrap().remove("id");
        writeln!(text, "trigger {row}").unwrap();
    }
    let commands = alerts.processed_command_ids.len();
    writeln!(text, "{commands} commands, {:?}", alerts.settings).unwrap();
    assert!(store.pending_alert_commands().is_empty());

    let views = store.documents_strict::<SavedView>("saved_view").unwrap();
    let previews: Vec<_> = views.iter().map(SavedView::preview).collect();
    assert_eq!(
        store.layout_index().layouts,
        previews,
        "the layout switcher"
    );
    for mut row in store.documents_strict::<Value>("saved_view").unwrap() {
        row.as_object_mut().unwrap().remove("last_opened_at_ms");
        writeln!(text, "layout {row}").unwrap();
    }
    store.documents_strict::<PersistedTab>("tab").unwrap();
    for (what, sql) in [
        ("tab", "SELECT payload FROM tab ORDER BY position"),
        (
            "place",
            "SELECT position || ' ' || id FROM saved_view ORDER BY position",
        ),
        (
            "place",
            "SELECT position || ' ' || id FROM tab ORDER BY position",
        ),
        ("shared", "SELECT payload FROM synced_drawing ORDER BY id"),
        (
            "upload",
            "SELECT entity_type || ' ' || sync_id || ' ' || op || ' ' || state
             FROM sync_outbox ORDER BY entity_type, sync_id",
        ),
    ] {
        for row in rows(store, sql) {
            writeln!(text, "{what} {row}").unwrap();
        }
    }
    text
}

fn market(n: u64) -> InstrumentId {
    InstrumentId::new(DataSource::Binance, format!("S{n}USDT"))
}

fn alert(random: &mut Random, id: u64) -> PriceAlert {
    let condition = match random.below(3) {
        0 => AlertCondition::CrossesAbove { target: 100.0 },
        1 => AlertCondition::CrossesBelow { target: 100.0 },
        _ => AlertCondition::Crosses { target: 100.0 },
    };
    let mut alert = PriceAlert::new(AlertAsset::new(market(id % 5), "S", "S"), condition, T0);
    alert.id = id;
    alert.note = format!("note {}", random.below(100));
    if random.below(4) > 0 {
        alert.frequency = AlertFrequency::EveryTime;
    }
    alert
}

fn view(id: u64, name: &str, drawings: u64) -> SavedView {
    let PersistedTab::Chart(desk) = chart(1, DataSource::Ibkr, "NVDA") else {
        unreachable!()
    };
    let mut charts = desk.charts.clone();
    for pane in &mut charts {
        let key = InstrumentId::new(pane.source, &pane.symbol).key();
        let set = (1..=drawings).map(|n| rectangle(n, n as i64 * 100));
        pane.drawings.put(&key, set.collect());
    }
    SavedView {
        id,
        name: name.to_owned(),
        timeframe: desk.timeframe,
        charts,
        columns: Some(desk.columns.clone()),
        sync: desk.sync,
        panels: None,
        created_at_ms: 1_000,
        last_opened_at_ms: None,
        candle_count: 0,
        autosave: None,
    }
}

fn rectangle(id: u64, left: i64) -> Drawing {
    let anchors = [(left, 1.5), (left + 9, 2.1)].map(|(time_ms, price)| Anchor { time_ms, price });
    let tool = Tool::Rectangle;
    Drawing::build(tool, id, &anchors, tool.default_style()).unwrap()
}

/// The alert runtime as the app drives it, once a second.
struct Alerts {
    host: AlertHost,
    runner: AlertRuntimeRunner,
    book: WatchlistQuoteBook,
    coordinator: WatchlistQuoteCoordinator,
}

impl Alerts {
    fn load(store: &Store, now: i64) -> Self {
        let book = WatchlistQuoteBook::default();
        Self {
            host: AlertHost::load(store, now),
            runner: AlertRuntimeRunner::new(AlertRuntimeOwner::App),
            coordinator: WatchlistQuoteCoordinator::with_provider(
                // A book of its own: with no network it would mark the test's quotes as gone.
                WatchlistQuoteBook::default(),
                Arc::new(|| {}),
                Arc::new(NoNetwork),
                Config::default(),
            ),
            book,
        }
    }

    fn second(&mut self, store: &SharedStore, random: &mut Random, now: i64) -> Vec<String> {
        for _ in 0..random.below(3) / 2 {
            let id = random.below(12) + 1;
            let payload = match random.below(6) {
                0..=2 => AlertRuntimeCommandPayload::Save {
                    alert: Box::new(alert(random, id)),
                    baseline: Some(95.0),
                },
                3 => AlertRuntimeCommandPayload::Delete(id),
                kind => AlertRuntimeCommandPayload::SetState {
                    id,
                    state: [AlertState::Paused, AlertState::Active][kind as usize - 4],
                    baseline: None,
                },
            };
            let command = AlertRuntimeCommand::new(payload, now);
            store
                .lock()
                .unwrap()
                .enqueue_alert_command(&command)
                .unwrap();
        }
        // Every market has a new quote each second, as a price that trades does.
        let quotes = (0..5).map(|n| {
            let quote = WatchlistQuote {
                last: Some(97.0 + random.below(7) as f64),
                timestamp_ms: Some(now),
                freshness: Freshness::Live,
                ..Default::default()
            };
            (market(n).key(), quote)
        });
        self.book.apply(quotes.collect());
        let fired = self.runner.tick(
            &mut self.host,
            store,
            &self.book,
            &self.coordinator,
            &Quiet,
            &Quiet,
            &HashMap::new(),
            AlertServiceState::Unavailable,
            now,
        );
        let line = |event: &AlertTriggerEvent| {
            format!("fired {} {} {now}", event.alert_id, event.observed_value)
        };
        fired.iter().map(line).collect()
    }
}

/// Opens a layout in a tab, as a person does, and changes, switches or deletes it.
fn use_a_layout(store: &SharedStore, random: &mut Random, at: i64) {
    let views = store.lock().unwrap().saved_views();
    let Some(picked) = views.get(random.below(views.len().max(1) as u64) as usize) else {
        return;
    };
    let PersistedTab::Chart(mut tab) = chart(1, DataSource::Ibkr, "NVDA") else {
        unreachable!()
    };
    (tab.charts, tab.active_view) = (picked.charts.clone(), Some(picked.id));
    let session = PersistedSession {
        tabs: vec![PersistedTab::Chart(tab)],
        desktop: Desktop::default(),
        next_id: 2,
    };
    let (ctx, kind) = (egui::Context::default(), random.below(8));
    open(store, session).each_chart(|workspace| match kind {
        0..=3 => {
            workspace.draw_rectangles(1 + at as u64 % 4);
            workspace.move_first_rectangle(at);
            workspace.save_layout(&ctx);
        }
        4..=6 => workspace.switch_autosave(kind == 4),
        _ => workspace.remove_layout(picked.id),
    });
}

/// Imports a layout, moves the last one to the front or shares a drawing.
fn change_the_library(store: &Store, random: &mut Random, at: i64, next: &mut u64) {
    let mut views = store.saved_views();
    match random.below(3) {
        0 if views.len() > 1 => views.rotate_right(1),
        1 if !views.is_empty() => {
            let id = FIRST_ID + at as u64;
            let row = SyncedDrawing {
                id,
                scope: Scope::Layout(views[0].id),
                market: market(1).key(),
                z: 0,
                drawing: rectangle(id, at),
            };
            store.put_synced_drawings(&[row]).unwrap();
            return;
        }
        _ => {
            *next += 1;
            views.push(view(*next, &format!("Layout {next}"), random.below(3)));
        }
    }
    store.replace_saved_views(&views).unwrap();
}

fn change_the_session(tabs: &mut Vec<PersistedTab>, random: &mut Random, at: i64) {
    let at_random = random.below(tabs.len().max(1) as u64) as usize;
    let special = |kind| {
        PersistedTab::Special(PersistedSpecialTab {
            id: at as u64,
            kind,
            editor: None,
            news: None,
        })
    };
    match random.below(6) {
        0 if !tabs.is_empty() => drop(tabs.remove(at_random)),
        1 if !tabs.is_empty() => tabs.rotate_left(1),
        2 => tabs.push(special(PersistedSpecialTabKind::Portfolio)),
        3 if keep_one_screener(tabs) => {}
        3 => tabs.insert(at_random, special(PersistedSpecialTabKind::Screener)),
        4 if tabs.len() < 8 => tabs.push(chart(at as u64, DataSource::Ibkr, "AMD")),
        _ => {
            if let Some(PersistedTab::Chart(tab)) = tabs.get_mut(at_random) {
                tab.custom_title = Some(format!("Title {at}"));
            }
        }
    }
}

/// One start of the app: what it fired, and whether the triggers of the new build saw its work.
fn run(path: &Path, seed: u64, run: u64) -> (Vec<String>, i64) {
    let mut random = Random((seed * 1_000 + run + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let store: SharedStore = Arc::new(Mutex::new(Store::open(path).unwrap()));
    let counted_before = counted(&store.lock().unwrap());
    if run == 0 {
        let store = store.lock().unwrap();
        let journal = json!({ "id": 900, "kind": "journal", "page": "stats" });
        let newer: PersistedTab = serde_json::from_value(journal).unwrap();
        store.replace_documents("tab", &[newer]).unwrap();
        if seed % 2 == 1 {
            let mut state = store.ensure_sync_state("PC", "hw").unwrap();
            (state.enabled, state.initial_sync_done) = (true, true);
            store.save_sync_state(&state).unwrap();
        }
    }
    let start = T0 + run as i64 * 10_000_000;
    let (kept, mut tabs): (Vec<_>, Vec<_>) = {
        let rows = store.lock().unwrap().documents_strict("tab").unwrap();
        rows.into_iter()
            .partition(|tab| matches!(tab, PersistedTab::Unknown(_)))
    };
    assert_eq!(kept.len(), 1, "the row of a newer version");
    let mut session = SessionState::new(kept);
    let mut alerts = Alerts::load(&store.lock().unwrap(), start);
    let mut next = 100 + run * 1_000;
    let mut fired = Vec::new();
    for second in 1..=SECONDS {
        let at = (run as i64 + 1) * 1_000 + second;
        fired.extend(alerts.second(&store, &mut random, start + second * 1_000));
        match random.below(10) {
            0 | 1 => use_a_layout(&store, &mut random, at),
            2 => change_the_library(&store.lock().unwrap(), &mut random, at, &mut next),
            3 | 4 => {
                change_the_session(&mut tabs, &mut random, at);
                let now = PersistedSession {
                    tabs: tabs.clone(),
                    desktop: Desktop::default(),
                    next_id: 2_000_000,
                };
                assert!(session.save(&store, Ok(now)));
            }
            _ => {}
        }
    }
    let store = store.lock().unwrap();
    if random.below(2) == 0 {
        alerts.host.save_if_dirty(&store);
    } // Else it is killed.
    (fired, counted(&store) - counted_before)
}

#[test]
#[ignore = "needs two builds"]
fn two_builds_share_one_database() {
    let folder = PathBuf::from(setting("TWO_BUILDS"));
    let number: u64 = setting("TWO_BUILDS_RUN").parse().unwrap();
    let (mut triggers, mut changes, mut alerts, mut layouts) = (0, 0, 0, 0);
    for seed in 0..DATABASES {
        let root = folder.join(seed.to_string());
        std::fs::create_dir_all(&root).unwrap();
        let (path, said) = (root.join("degenview.sqlite"), root.join("told.txt"));
        let log = root.join("fired.txt");
        if number > 0 {
            let expected = std::fs::read_to_string(&said).unwrap();
            for _ in 0..2 {
                let found = told(&Store::open(&path).unwrap());
                assert_eq!(found, expected, "database {seed} before run {number}");
            }
        }
        let (fired, counted) = run(&path, seed, number);
        triggers += fired.len();
        changes += counted;
        let mut all = std::fs::read_to_string(&log).unwrap_or_default();
        for line in &fired {
            writeln!(all, "{line}").unwrap();
        }
        std::fs::write(&log, &all).unwrap();
        let store = Store::open(&path).unwrap();
        let left = told(&store);
        let count = |what: &str| left.lines().filter(|line| line.starts_with(what)).count();
        assert_eq!(
            count("trigger "),
            all.lines().count(),
            "every one is kept once"
        );
        alerts += count("alert ");
        layouts += count("layout ");
        std::fs::write(&said, left).unwrap();
    }
    println!(
        "run {number}: {DATABASES} databases, {triggers} triggers fired, {alerts} alerts and \
         {layouts} layouts left, {changes} changes counted by the new build's triggers"
    );
}

/// `(name, layouts, drawings a chart, tabs, alerts, past triggers)`.
const LARGE: [(&str, u64, u64, u64, u64, u64); 3] = [
    ("small", 3, 2, 3, 5, 20),
    ("real", 30, 10, 12, 50, 500),
    ("large", 200, 20, 40, 500, 2_000),
];

fn make_large(
    path: &Path,
    (_, layouts, drawings, tabs, alerts, events): (&str, u64, u64, u64, u64, u64),
) {
    let store = Store::open(path).unwrap();
    let views: Vec<_> = (1..=layouts)
        .map(|id| view(id, &format!("Layout {id}"), drawings))
        .collect();
    store.replace_saved_views(&views).unwrap();
    let tabs: Vec<_> = (1..=tabs)
        .map(|id| chart(id, DataSource::Ibkr, "NVDA"))
        .collect();
    store.replace_documents("tab", &tabs).unwrap();
    let mut random = Random(7);
    let alerts: Vec<_> = (1..=alerts).map(|id| alert(&mut random, id)).collect();
    let history = (1..=events).map(|id| AlertTriggerEvent {
        id,
        alert_id: 1,
        asset: alerts[0].asset.clone(),
        observed_value: 101.0,
        target: 100.0,
        unit: Default::default(),
        timestamp_ms: T0 + id as i64,
        quote_fingerprint: id.to_string(),
        origin: Default::default(),
        delivery: Default::default(),
        sound: None,
    });
    let snapshot = AlertPersistenceSnapshot {
        history: history.collect(),
        alerts,
        ..Default::default()
    };
    store
        .save_alert_snapshot_and_acknowledge(&snapshot, &[])
        .unwrap();
}

#[test]
#[ignore = "needs two builds"]
fn first_open() {
    let folder = PathBuf::from(setting("TWO_BUILDS"));
    std::fs::create_dir_all(&folder).unwrap();
    let make = setting("TWO_BUILDS_RUN") == "make";
    for large in LARGE {
        let kept = folder.join(format!("{}.sqlite", large.0));
        if make {
            make_large(&kept, large);
            continue;
        }
        let ms = |start: Instant| start.elapsed().as_secs_f64() * 1e3;
        let mut times = Vec::new();
        for _ in 0..5 {
            let path = folder.join("copy.sqlite");
            for end in ["", "-wal", "-shm"] {
                std::fs::remove_file(format!("{}{end}", path.display())).ok();
            }
            std::fs::copy(&kept, &path).unwrap();
            let start = Instant::now();
            let store = Store::open(&path).unwrap();
            let first = ms(start);
            assert_eq!(store.layout_index().layouts.len() as u64, large.1);
            let alerts = store.load_alert_snapshot().unwrap().unwrap();
            assert_eq!(
                (alerts.alerts.len() as u64, alerts.history.len() as u64),
                (large.4, large.5)
            );
            let start = Instant::now();
            store.replace_saved_views(&store.saved_views()).unwrap();
            let save = ms(start);
            assert_eq!(rows(&store, "PRAGMA integrity_check"), ["ok"]);
            drop(store);
            let start = Instant::now();
            drop(Store::open(&path).unwrap());
            times.push([first, ms(start), save]);
        }
        let of = |which: usize| {
            let mut one: Vec<_> = times.iter().map(|times| times[which]).collect();
            one.sort_by(f64::total_cmp);
            format!("{:.1} [{:.1}..{:.1}]", one[2], one[0], one[4])
        };
        let kb = std::fs::metadata(&kept).unwrap().len() / 1024;
        println!(
            "{} ({kb} KB): first open ms {}, open again {}, first save of the library {}",
            large.0,
            of(0),
            of(1),
            of(2)
        );
    }
}
