//! No layout with panels is ever lost, whichever version of the app runs in between.
//!
//! An older version is played by [`Old`]: the rows as it declares them, and what it does with
//! their tables. It rewrites the whole of `saved_view` and `tab` when it saves one row, and knows
//! nothing of the tables of `store::panel`.

use super::desktop_tests::{chart, open, read, session};
use super::panels::stored_desktop;
use super::*;
use crate::app::tabs::TabSlot;
use crate::model::drawings::synced::{FIRST_ID, Scope, SyncedDrawing};
use crate::model::panel::PanelKind;
use crate::model::panel::slot::Arrangement;
use crate::model::tab::link::LinkColor;
use crate::model::{Anchor, ChartSyncSettings, Drawing, PersistedChart, Tool};
use crate::store::Store;
use crate::ui::window::tab_bar::TabBarEvent;
use crate::workspace::ChartWorkspace;
use crate::workspace::panel::{Destination, Request};
use eframe::egui;
use local_charts_chart_core::grid::ChartColumn;
use local_charts_market_core::{DataSource, Timeframe};
use serde_json::{Value, json};
use std::path::PathBuf;

/// The rows of version 1.10, field for field.
mod old {
    use super::*;

    #[derive(Clone, Deserialize, Serialize)]
    pub struct SavedView {
        pub id: u64,
        pub name: String,
        pub timeframe: Timeframe,
        pub created_at_ms: i64,
        pub charts: Vec<PersistedChart>,
        #[serde(default)]
        pub columns: Option<Vec<ChartColumn>>,
        #[serde(default)]
        pub candle_count: i64,
        #[serde(default)]
        pub last_opened_at_ms: Option<i64>,
        #[serde(default)]
        pub autosave: Option<bool>,
        #[serde(default)]
        pub sync: ChartSyncSettings,
    }

    #[derive(Clone, Deserialize, Serialize)]
    pub struct Workspace {
        pub id: u64,
        pub timeframe: Timeframe,
        pub watchlist_visible: bool,
        #[serde(default)]
        pub watchlist_shows_detail: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub watchlist_selected_list: Option<Value>,
        pub charts: Vec<PersistedChart>,
        pub columns: Vec<ChartColumn>,
        pub focused: Option<u64>,
        #[serde(default)]
        pub next_id: u64,
        #[serde(default)]
        pub sync: ChartSyncSettings,
        #[serde(default)]
        pub active_view: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub custom_title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub link: Option<LinkColor>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub unsaved: Option<Value>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub shared: Vec<Value>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        pub start_blank: bool,
    }

    #[derive(Clone, Deserialize, Serialize)]
    #[serde(untagged)]
    pub enum Tab {
        Chart(Box<Workspace>),
        Special(PersistedSpecialTab),
        Unknown(UnknownTab),
    }

    #[derive(Clone, Deserialize, Serialize)]
    pub struct UnknownTab {
        id: u64,
        #[serde(flatten)]
        rest: serde_json::Map<String, Value>,
    }

    impl Tab {
        pub fn id(&self) -> u64 {
            match self {
                Self::Chart(tab) => tab.id,
                Self::Special(tab) => tab.id,
                Self::Unknown(tab) => tab.id,
            }
        }
    }
}

/// A database on disk that one version after the other opens.
struct Disk(PathBuf);

impl Disk {
    fn new(name: &str) -> Self {
        let name = format!("lc-panels-{name}-{}.sqlite", std::process::id());
        Self(std::env::temp_dir().join(name))
    }

    fn store(&self) -> SharedStore {
        Arc::new(Mutex::new(Store::open(&self.0).unwrap()))
    }

    fn rows(&self, table: &str) -> Vec<(String, String)> {
        let store = Store::open(&self.0).unwrap();
        rows(&store, table)
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        for end in ["", "-wal", "-shm"] {
            let mut path = self.0.clone().into_os_string();
            path.push(end);
            let _ = std::fs::remove_file(path);
        }
    }
}

fn rows(store: &Store, table: &str) -> Vec<(String, String)> {
    let connection = store.raw_connection();
    let mut statement = connection
        .prepare(&format!("SELECT id, payload FROM {table} ORDER BY id"))
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The older version at work on its two tables.
struct Old {
    store: Store,
    views: Vec<old::SavedView>,
    tabs: Vec<old::Tab>,
    kept: Vec<old::Tab>,
    desktop: Desktop,
}

impl Old {
    fn start(disk: &Disk) -> Self {
        let store = Store::open(&disk.0).unwrap();
        let read = |table: &str| -> Vec<Value> { store.documents_strict(table).unwrap() };
        let views = read("saved_view");
        let views = views
            .into_iter()
            .map(|row| serde_json::from_value(row).unwrap());
        let views = views.collect();
        let all = read("tab");
        let all = all
            .into_iter()
            .map(|row| serde_json::from_value(row).unwrap());
        let (kept, tabs) = all.partition(|tab| matches!(tab, old::Tab::Unknown(_)));
        let mut old = Self {
            views,
            tabs,
            kept,
            desktop: store.setting(desktop::KEY).unwrap_or_default(),
            store,
        };
        old.desktop.reconcile(old.tabs.iter().map(old::Tab::id));
        old
    }

    /// It writes the whole table, as it does for any change of one layout.
    fn write_views(&self) {
        let connection = self.store.raw_connection();
        connection.execute("DELETE FROM saved_view", []).unwrap();
        for (position, view) in self.views.iter().enumerate() {
            connection
                .execute(
                    "INSERT INTO saved_view (id, position, payload) VALUES (?1, ?2, ?3)",
                    rusqlite::params![
                        view.id.to_string(),
                        position as i64,
                        serde_json::to_string(view).unwrap()
                    ],
                )
                .unwrap();
        }
    }

    /// Its autosave of the session, and quitting.
    fn write_session(&self) {
        let connection = self.store.raw_connection();
        connection.execute("DELETE FROM tab", []).unwrap();
        let all = self.tabs.iter().chain(&self.kept);
        for (position, tab) in all.enumerate() {
            connection
                .execute(
                    "INSERT INTO tab (id, position, payload) VALUES (?1, ?2, ?3)",
                    rusqlite::params![
                        tab.id().to_string(),
                        position as i64,
                        serde_json::to_string(tab).unwrap()
                    ],
                )
                .unwrap();
        }
        self.store.set_setting(desktop::KEY, &self.desktop).unwrap();
    }
}

/// This version: starts from the disk as the app does, and saves on the way out.
struct New {
    store: SharedStore,
    tabs: TabState,
    state: SessionState,
}

impl New {
    fn start(disk: &Disk) -> Self {
        let store = disk.store();
        let mut saved = read(&store);
        saved.desktop = stored_desktop(&store.lock().unwrap(), &saved.tabs);
        let (kept, tabs): (Vec<_>, Vec<_>) = saved
            .tabs
            .into_iter()
            .partition(|tab| matches!(tab, PersistedTab::Unknown(_)));
        saved.next_id = next_tab_id(saved.next_id, &kept);
        saved.tabs = tabs;
        Self {
            tabs: open(&store, saved),
            state: SessionState::new(kept),
            store,
        }
    }

    fn save(&mut self) {
        assert!(self.state.save(&self.store, persisted_session(&self.tabs)));
    }

    fn with<R>(&self, tab: u64, f: impl FnOnce(&mut ChartWorkspace) -> R) -> R {
        let content = self.tabs.content(tab).expect("the tab");
        let mut content = content.lock().unwrap();
        let TabContent::Chart(workspace) = &mut *content else {
            panic!("a chart tab")
        };
        f(workspace)
    }

    fn ask(&mut self, tab: u64, request: Request) {
        let store = self.store.clone();
        let ctx = egui::Context::default();
        self.tabs
            .panel_request(&ctx, tab, request, |tabs| blank(tabs, &store));
    }
}

fn blank(tabs: &mut TabState, store: &SharedStore) -> TabSlot {
    use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
    let book = WatchlistQuoteBook::default();
    let id = tabs.allocate_id();
    TabSlot::new(TabContent::Chart(Box::new(ChartWorkspace::empty(
        id,
        Timeframe::DAY_1,
        Arc::new(Mutex::new(crate::store::watchlist::WatchlistStore::new(
            store.clone(),
        ))),
        book.clone(),
        WatchlistQuoteCoordinator::new(book, Arc::new(|| {})),
        store.clone(),
    ))))
}

fn seed(disk: &Disk) {
    let store = disk.store();
    let mut saved = session();
    saved
        .desktop
        .reconcile(saved.tabs.iter().map(PersistedTab::id));
    assert!(SessionState::new(vec![]).save(&store, Ok(saved)));
}

fn drawing(id: u64, scope: Scope) -> SyncedDrawing {
    let anchors = [(0, 1.0), (10, 2.0)].map(|(time_ms, price)| Anchor { time_ms, price });
    let style = Tool::Rectangle.default_style();
    SyncedDrawing {
        id,
        scope,
        market: "SCHWAB:AMD".into(),
        z: 0,
        drawing: Drawing::build(Tool::Rectangle, id, &anchors, style).unwrap(),
    }
}

#[test]
fn layouts_of_charts_alone_stay_byte_for_byte_what_they_were() {
    let disk = Disk::new("plain");
    seed(&disk);
    let ctx = egui::Context::default();
    let layout = {
        let mut new = New::start(&disk);
        let layout = new.with(1, |tab| tab.save_as("Plain"));
        new.save();
        layout
    };
    // As the older version writes them, to the last byte.
    let (views, tabs) = (disk.rows("saved_view"), disk.rows("tab"));
    let old = Old::start(&disk);
    assert!(old.kept.is_empty());
    old.write_views();
    old.write_session();
    drop(old);
    assert_eq!(disk.rows("saved_view"), views);
    assert_eq!(disk.rows("tab"), tabs);

    // Opened, autosaved, quit and started again.
    for _ in 0..3 {
        let mut new = New::start(&disk);
        new.with(1, |tab| assert!(!tab.is_dirty()));
        new.save();
        new.save();
        drop(new);
        assert_eq!(disk.rows("saved_view"), views);
        assert_eq!(disk.rows("tab"), tabs);
    }

    // Opening and saving notes the time and the zoom of the chart in use, as ever, and nothing else.
    let untimed = |rows: Vec<(String, String)>| -> Vec<Value> {
        let rows = rows.into_iter().map(|(_, row)| serde_json::from_str(&row));
        let rows: Vec<Value> = rows.collect::<Result<_, _>>().unwrap();
        rows.into_iter()
            .map(|mut row| {
                row["last_opened_at_ms"] = Value::Null;
                row["candle_count"] = Value::Null;
                row
            })
            .collect()
    };
    let new = New::start(&disk);
    new.with(1, |tab| {
        tab.open_layout(layout, &ctx);
        assert!(tab.save_open_layout());
    });
    drop(new);
    let after = disk.rows("saved_view");
    assert_eq!(untimed(after.clone()), untimed(views));
    let reread: old::SavedView = serde_json::from_str(&after[0].1).unwrap();
    assert_eq!(serde_json::to_string(&reread).unwrap(), after[0].1);
    let store = disk.store();
    let store = store.lock().unwrap();
    for table in ["panel_layout", "panel_template", "panel_drawing"] {
        assert!(rows(&store, table).is_empty());
    }
}

/// What must be the same after every round.
#[derive(Debug, PartialEq)]
struct Everything {
    layouts: Vec<(String, String)>,
    templates: Vec<(String, String)>,
    drawings: Vec<(String, String)>,
    panel_tabs: Vec<Value>,
    windows: Vec<(Vec<u64>, u64)>,
    focused: Option<u64>,
}

impl Everything {
    fn check(&self, before: &Self, when: &str) {
        assert_eq!(self.windows, before.windows, "{when}: windows");
        assert_eq!(self.focused, before.focused, "{when}: tab in use");
        assert!(self.layouts == before.layouts, "{when}: layouts");
        assert!(self.templates == before.templates, "{when}: templates");
        assert!(self.drawings == before.drawings, "{when}: drawings");
        assert!(self.panel_tabs == before.panel_tabs, "{when}: tabs");
    }
}

fn everything(disk: &Disk) -> Everything {
    let store = disk.store();
    let saved = read(&store);
    let store = store.lock().unwrap();
    let desktop = stored_desktop(&store, &saved.tabs);
    Everything {
        layouts: rows(&store, "panel_layout"),
        templates: rows(&store, "panel_template"),
        drawings: rows(&store, "panel_drawing"),
        panel_tabs: rows(&store, "tab")
            .into_iter()
            .map(|(_, row)| serde_json::from_str::<Value>(&row).unwrap())
            .filter(|row| row["kind"] == "panels")
            .collect(),
        windows: desktop
            .windows
            .iter()
            .map(|window| (window.tabs.clone(), window.active))
            .collect(),
        focused: desktop.focused,
    }
}

#[test]
fn nothing_with_panels_is_lost_to_a_version_that_does_not_know_them() {
    let disk = Disk::new("old");
    seed(&disk);
    let ctx = egui::Context::default();
    let (plain, doomed, with_panels);
    {
        let mut new = New::start(&disk);
        plain = new.with(1, |tab| tab.save_as("Plain"));
        doomed = new.with(3, |tab| tab.save_as("Doomed"));
        with_panels = new.with(2, |tab| {
            tab.save_as("Before");
            tab.add_panel(PanelKind::Watchlist, &ctx);
            tab.answer_with_new_layout("Desk", &ctx);
            let chart = tab.chart_ids()[0];
            tab.stack_panel(chart, PanelKind::Orders, &ctx);
            tab.link_place(chart, 12, &ctx);
            assert!(tab.save_open_layout());
            tab.save_template("Desk template");
            tab.persisted().active_view.unwrap()
        });
        {
            let store = new.store.lock().unwrap();
            store
                .put_shared_drawings(&[
                    drawing(FIRST_ID + 1, Scope::Layout(with_panels)),
                    drawing(FIRST_ID + 2, Scope::Layout(plain)),
                ])
                .unwrap();
        }
        // The panel's tab is the one in use, in a second window with another tab.
        let windows = new.tabs.windows();
        let first = windows.focused_window().unwrap();
        windows.apply(first, vec![TabBarEvent::MoveToNewWindow(2)]);
        let second = windows.snapshot()[1].0.id;
        windows.apply(
            first,
            vec![TabBarEvent::MoveToWindow {
                tab: 4,
                window: second,
            }],
        );
        windows.select_tab(2);
        windows.note_focused(second);
        // And one of its panels stands in a tab of its own.
        let panel = new.with(2, |tab| tab.panel_ids()[0]);
        let to = Destination::Tab;
        new.ask(2, Request::Move { content: panel, to });
        new.tabs.windows().select_tab(2);
        new.save();
    }
    {
        // Small sizes are rounded once, when a chart first comes back from a row.
        let mut new = New::start(&disk);
        new.save();
    }
    {
        // A still newer version has more to say in each of them.
        let store = disk.store();
        let store = store.lock().unwrap();
        for sql in [
            "UPDATE panel_layout SET payload = json_set(payload,
                '$.layout.mood', 'calm', '$.panels.slots[0].pinned', json('true'))",
            "UPDATE panel_template SET payload = json_set(payload, '$.author', 'me')",
            "UPDATE tab SET payload = json_set(payload, '$.zoom', 2)
                WHERE json_extract(payload, '$.kind') = 'panels'",
        ] {
            assert!(store.raw_connection().execute(sql, []).unwrap() > 0);
        }
    }
    let before = everything(&disk);
    assert_eq!(before.layouts.len(), 1);
    assert_eq!(before.templates.len(), 1);
    assert_eq!(before.drawings.len(), 1);
    assert_eq!(before.panel_tabs.len(), 2);
    assert_eq!(before.focused, Some(2));

    for round in 0..3 {
        {
            let mut old = Old::start(&disk);
            assert_eq!(old.kept.len(), 2, "both tabs with panels are unknown to it");
            assert!(old.views.iter().all(|view| view.id != with_panels));
            // It opens another layout, saves it, saves a new one, deletes one, and quits.
            for view in &mut old.views {
                if view.id == plain {
                    view.last_opened_at_ms = Some(round);
                    view.timeframe = Timeframe::HOUR_4;
                }
            }
            let mut copy = old.views[0].clone();
            copy.id = 900 + round as u64;
            old.views.push(copy);
            old.views.retain(|view| view.id != doomed);
            old.write_views();
            old.write_session();
            old.write_session();
        }
        everything(&disk).check(&before, &format!("round {round}, after the old version"));

        let mut new = New::start(&disk);
        assert_eq!(new.tabs.focused_tab(), 2);
        new.with(2, |tab| {
            // The panel that left is a change of the layout nobody saved.
            assert!(tab.is_dirty());
            assert_eq!(tab.persisted().active_view, Some(with_panels));
        });
        new.save();
        // Autosave after a change, and back.
        new.with(1, |tab| tab.open_layout(plain, &ctx));
        new.save();
        drop(new);
        // The rows of its tabs were written afresh, with all a newer version had said in them.
        let after = everything(&disk);
        assert!(after.panel_tabs.iter().all(|row| row["zoom"] == json!(2)));
        after.check(&before, &format!("round {round}, after this version"));
    }

    // Saving the layout here keeps what only a newer version understands.
    let new = New::start(&disk);
    new.with(2, |tab| assert!(tab.save_open_layout()));
    drop(new);
    let row: Value = serde_json::from_str(&everything(&disk).layouts[0].1).unwrap();
    assert_eq!(row["layout"]["mood"], "calm");
}

#[test]
fn a_tab_with_panels_comes_back_to_its_place_after_an_older_version() {
    let mut desktop = Desktop::default();
    desktop.reconcile([1, 2, 3, 4]);
    desktop.windows[0].tabs = vec![1, 2, 3];
    desktop.windows[0].active = 2;
    let mut other = desktop.windows[0].clone();
    (other.tabs, other.active) = (vec![4], 4);
    desktop.windows.push(other);
    desktop.focused = Some(4);
    let kept = desktop.clone();

    // The older version shows neither 2 nor 4, which was a window by itself.
    desktop.reconcile([1, 3]);
    let store = Store::open_in_memory().unwrap();
    store.set_setting(desktop::KEY, &desktop).unwrap();
    store.set_setting(panels::DESKTOP_KEY, &kept).unwrap();
    let panels = |id: u64| {
        let PersistedTab::Chart(mut tab) = chart(id, DataSource::Alpaca, "SPY") else {
            unreachable!()
        };
        tab.panels = Some(Default::default());
        PersistedTab::of(*tab)
    };
    let saved = [
        chart(1, DataSource::Alpaca, "SPY"),
        panels(2),
        chart(3, DataSource::Alpaca, "SPY"),
        panels(4),
    ];
    assert_eq!(stored_desktop(&store, &saved), kept);
    // One closed meanwhile does not come back.
    let mut closed = kept.clone();
    closed.reconcile([1, 2, 3]);
    let there = stored_desktop(&store, &saved[..3]);
    assert_eq!(there.windows, closed.windows);

    // A build that understands 2 but not the newer format of 4 must still keep
    // the place of 4 when it updates the window containing 2.
    let mut later = serde_json::to_value(&saved[3]).unwrap();
    later["version"] = json!(record::VERSION + 1);
    let future: PersistedTab = serde_json::from_value(later).unwrap();
    assert!(matches!(future, PersistedTab::Unknown(_)));
    let mut current = saved.to_vec();
    current[3] = future.clone();
    store.replace_documents("tab", &current).unwrap();
    let mut visible = stored_desktop(&store, &current);
    visible.reconcile([1, 2, 3]);
    let session = PersistedSession {
        tabs: current[..3].to_vec(),
        desktop: visible,
        next_id: 5,
    };
    let store = Arc::new(Mutex::new(store));
    let mut state = SessionState::new(vec![future]);
    assert!(state.save(&store, Ok(session)));
    let db = store.lock().unwrap();
    assert_eq!(db.setting::<Desktop>(desktop::KEY), Some(closed));
    let restored = stored_desktop(&db, &saved);
    assert_eq!(restored, kept, "the newer panel still has its own window");
}

#[test]
fn a_tab_row_of_a_newer_version_is_kept_and_not_read() {
    let PersistedTab::Chart(mut tab) = chart(5, DataSource::Alpaca, "SPY") else {
        unreachable!()
    };
    tab.panels = Some(Default::default());
    let mut row = serde_json::to_value(PersistedTab::of(*tab)).unwrap();
    let known: PersistedTab = serde_json::from_value(row.clone()).unwrap();
    assert!(matches!(known, PersistedTab::Panels(_)));
    row["version"] = json!(2);
    let tab: PersistedTab = serde_json::from_value(row.clone()).unwrap();
    assert!(matches!(tab, PersistedTab::Unknown(_)));
    let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    store
        .lock()
        .unwrap()
        .replace_documents("tab", std::slice::from_ref(&tab))
        .unwrap();
    let mut state = SessionState::new(vec![tab]);
    let mut session = PersistedSession {
        tabs: vec![chart(1, DataSource::Ibkr, "AMD")],
        desktop: Desktop::default(),
        next_id: 6,
    };
    session.desktop.reconcile([1]);
    assert!(state.save(&store, Ok(session)));
    let saved = store
        .lock()
        .unwrap()
        .documents_strict::<Value>("tab")
        .unwrap();
    assert_eq!(saved[1], row);
}

/// Another build replaced a tab while this window still holds the old copy.
/// A failed save must leave both the row and the session counter intact.
fn stale_panel_save(damaged: bool, close: bool) {
    let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let PersistedTab::Chart(mut tab) = chart(5, DataSource::Ibkr, "SPY") else {
        unreachable!()
    };
    tab.panels = Some(Default::default());
    let mut session = PersistedSession {
        tabs: vec![chart(1, DataSource::Ibkr, "AMD"), PersistedTab::of(*tab)],
        desktop: Desktop::default(),
        next_id: 6,
    };
    session
        .desktop
        .reconcile(session.tabs.iter().map(PersistedTab::id));
    let mut state = SessionState::new(Vec::new());
    assert!(state.save(&store, Ok(session.clone())));

    let original = serde_json::to_value(&session.tabs[1]).unwrap();
    let mut newer = original.clone();
    if damaged {
        newer.as_object_mut().unwrap().remove("id");
    } else {
        newer["version"] = json!(record::VERSION + 1);
        newer["later"] = json!({"panel": "unavailable"});
    }
    let before = {
        let db = store.lock().unwrap();
        db.raw_connection()
            .execute(
                "UPDATE tab SET payload = ?1 WHERE id = '5'",
                [newer.to_string()],
            )
            .unwrap();
        rows(&db, "tab")
    };
    if close {
        session.tabs.pop();
        session.desktop.reconcile([1]);
    } else if let PersistedTab::Panels(tab) = &mut session.tabs[1] {
        tab.workspace.watchlist_visible = !tab.workspace.watchlist_visible;
    }
    session.next_id += 1;
    assert!(
        !state.save(&store, Ok(session.clone())),
        "a stale save must be refused"
    );
    let db = store.lock().unwrap();
    assert_eq!(rows(&db, "tab"), before);
    assert_eq!(db.setting::<u64>("session.next_id"), Some(6));
    // Once the damaged or foreign row is restored, the pending change can retry.
    db.raw_connection()
        .execute(
            "UPDATE tab SET payload = ?1 WHERE id = '5'",
            [original.to_string()],
        )
        .unwrap();
    drop(db);
    assert!(state.save(&store, Ok(session)));
    assert!(state.error().visible_message().is_none());
}

#[test]
fn a_stale_save_cannot_replace_a_panel_tab_of_a_newer_version() {
    stale_panel_save(false, false);
}

#[test]
fn a_stale_close_cannot_remove_a_panel_tab_of_a_newer_version() {
    stale_panel_save(false, true);
}

#[test]
fn a_session_with_panels_still_refuses_a_damaged_tab_row() {
    stale_panel_save(true, false);
}

#[test]
fn a_panel_session_refuses_a_row_with_a_different_database_key() {
    let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let mut saved = session();
    let PersistedTab::Chart(mut tab) = saved.tabs.remove(0) else {
        unreachable!()
    };
    tab.panels = Some(Default::default());
    saved.tabs.insert(0, PersistedTab::of(*tab));
    saved
        .desktop
        .reconcile(saved.tabs.iter().map(PersistedTab::id));
    let mut state = SessionState::new(Vec::new());
    assert!(state.save(&store, Ok(saved.clone())));
    let before = {
        let db = store.lock().unwrap();
        db.raw_connection()
            .execute("UPDATE tab SET id = '88' WHERE id = '1'", [])
            .unwrap();
        rows(&db, "tab")
    };
    let mut edited = saved.clone();
    let PersistedTab::Panels(tab) = &mut edited.tabs[0] else {
        unreachable!()
    };
    tab.workspace.watchlist_visible = !tab.workspace.watchlist_visible;
    assert!(
        !state.save(&store, Ok(edited)),
        "a panel cannot move to a foreign key"
    );
    assert_eq!(rows(&store.lock().unwrap(), "tab"), before);

    saved.tabs.remove(0);
    saved.desktop.reconcile([2, 3, 4]);
    assert!(
        !state.save(&store, Ok(saved.clone())),
        "a panel row has the wrong key"
    );
    let db = store.lock().unwrap();
    assert_eq!(rows(&db, "tab"), before);
    db.raw_connection()
        .execute("UPDATE tab SET id = '1' WHERE id = '88'", [])
        .unwrap();
    drop(db);
    assert!(state.save(&store, Ok(saved)), "the repaired tab may close");
}

#[test]
fn a_panel_goes_to_a_tab_a_window_and_home_again() {
    let disk = Disk::new("moves");
    seed(&disk);
    let ctx = egui::Context::default();
    let mut new = New::start(&disk);
    let panel = new.with(2, |tab| {
        tab.add_panel(PanelKind::Watchlist, &ctx);
        tab.panel_ids()[0]
    });
    let home: Arrangement = new.with(2, |tab| tab.arrangement());
    let once = |new: &New| {
        let session = persisted_session(&new.tabs).unwrap();
        let held = session.tabs.into_iter().filter(|tab| match tab {
            PersistedTab::Panels(tab) => tab.panels.slots.panels().any(|p| p.id == panel),
            PersistedTab::Chart(_) | PersistedTab::Special(_) | PersistedTab::Unknown(_) => false,
        });
        assert_eq!(held.count(), 1, "in one saved tab, always");
    };

    for to in [Destination::Tab, Destination::Window] {
        new.ask(2, Request::Move { content: panel, to });
        once(&new);
        let own = new.tabs.next_id() - 1;
        let window = new.tabs.window_of(own).unwrap();
        assert_eq!(new.tabs.windows().window(window).unwrap().active, own);
        assert_eq!(
            new.tabs.shared().is_page_window(window),
            to == Destination::Window,
            "the X on a popped panel closes just that window while the chart window stays open"
        );
        new.with(own, |tab| {
            assert!(tab.is_alone() && !tab.takes_charts());
            assert_eq!(tab.panel_ids(), [panel]);
        });
        new.with(2, |tab| assert!(!tab.has_panels()));
        let windows = new.tabs.windows().snapshot().len();
        assert_eq!(windows, if to == Destination::Window { 2 } else { 1 });

        // Saved, quit and started again, it is still there and still knows its layout.
        new.save();
        drop(new);
        new = New::start(&disk);
        new.tabs.meet_homes();
        let window = new.tabs.window_of(own).unwrap();
        assert_eq!(
            new.tabs.shared().is_page_window(window),
            to == Destination::Window
        );
        let to = Destination::Home;
        new.ask(own, Request::Move { content: panel, to });
        let filed = new.with(2, |tab| tab.take_panel_requests());
        assert_eq!(
            filed,
            [Request::Receive {
                from: own,
                content: panel
            }]
        );
        for request in filed {
            new.ask(2, request);
        }
        once(&new);
        assert!(new.tabs.windows().is_showing(2));
        assert_eq!(new.with(2, |tab| tab.panel_ids()), [panel]);
        new.tabs.drop_closed(&ctx);
        assert!(new.tabs.content(own).is_none(), "its own tab closed");
    }
    let back = new.with(2, |tab| tab.arrangement());
    assert_eq!(back.panels().count(), home.panels().count());
}

/// Draws a rectangle on the first chart, shared as new ones are.
fn draw_in_layout(new: &New, tab: u64) {
    new.with(tab, |tab| tab.draw_rectangle());
}

fn move_to(new: &mut New, from: u64, content: u64, to: Destination) -> u64 {
    new.ask(from, Request::Move { content, to });
    new.tabs.next_id() - 1
}

/// Puts what stands in the tab `own` back into the layout in `home`.
fn put_back(new: &mut New, own: u64, content: u64, home: u64) -> usize {
    let to = Destination::Home;
    new.ask(own, Request::Move { content, to });
    let filed = new.with(home, |tab| tab.take_panel_requests());
    let count = filed.len();
    for request in filed {
        new.ask(home, request);
    }
    count
}

fn drawn(new: &New, tab: u64) -> usize {
    new.with(tab, |tab| {
        tab.follow_shared_drawings();
        tab.shown_shared()
    })
}

#[test]
fn a_chart_in_its_own_window_shares_the_drawings_of_the_layout_it_left() {
    for saved in [true, false] {
        let disk = Disk::new(if saved { "shared" } else { "shared-unsaved" });
        seed(&disk);
        let mut new = New::start(&disk);
        let chart = new.with(1, |tab| {
            tab.share_drawings_in_layout();
            if saved {
                tab.save_as("Desk");
            }
            tab.chart_ids()[0]
        });
        draw_in_layout(&new, 1);
        assert_eq!(drawn(&new, 1), 1);
        let own = move_to(&mut new, 1, chart, Destination::Window);
        let window = new.tabs.window_of(own).unwrap();
        assert!(!new.tabs.shared().is_page_window(window), "a chart window");
        assert_eq!(drawn(&new, own), 1, "saved: {saved}");
        new.with(own, |tab| tab.share_drawings_in_layout());
        draw_in_layout(&new, own);
        assert_eq!(drawn(&new, own), 2);
        new.with(own, |tab| assert!(!tab.is_dirty(), "its layout has them"));

        // Through a restart, and with the layout saved for the first time meanwhile.
        new.tabs.meet_homes();
        new.save();
        drop(new);
        new = New::start(&disk);
        new.tabs.meet_homes();
        assert_eq!(drawn(&new, own), 2, "saved: {saved}");
        if !saved {
            new.with(1, |tab| tab.save_as("Desk"));
            new.tabs.meet_homes();
            assert_eq!(drawn(&new, own), 2);
            let shared = new.store.lock().unwrap().shared_drawings().unwrap();
            assert_eq!(shared.len(), 2, "one row each, whoever shows it");
        }
        new.with(own, |tab| tab.share_drawings_in_layout());
        draw_in_layout(&new, own);
        assert_eq!(put_back(&mut new, own, chart, 1), 1);
        assert_eq!(drawn(&new, 1), 3, "saved: {saved}");
    }
}

#[test]
fn a_chart_going_home_keeps_its_pending_drawing_when_the_first_save_fails() {
    let disk = Disk::new("pending-on-return");
    seed(&disk);
    let mut new = New::start(&disk);
    let chart = new.with(1, |tab| tab.chart_ids()[0]);
    let own = move_to(&mut new, 1, chart, Destination::Window);
    new.with(own, |tab| tab.share_drawings_in_layout());
    draw_in_layout(&new, own);
    assert_eq!(drawn(&new, own), 1);
    // The layout is named before the app has passed on the other window's edit.
    new.with(1, |tab| tab.save_as("Desk"));
    new.store
        .lock()
        .unwrap()
        .execute_raw(
            "CREATE TRIGGER deny_return BEFORE INSERT ON synced_drawing
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        )
        .unwrap();

    put_back(&mut new, own, chart, 1);
    new.tabs.drop_closed(&egui::Context::default());
    new.store
        .lock()
        .unwrap()
        .execute_raw("DROP TRIGGER deny_return")
        .unwrap();
    new.tabs.meet_homes();

    assert_eq!(drawn(&new, 1), 1);
    assert_eq!(
        new.store.lock().unwrap().shared_drawings().unwrap().len(),
        1
    );
}

#[test]
fn own_drawings_on_a_custom_chart_survive_moving_editing_and_restart() {
    use crate::model::DrawingCommand::{Add, Replace};
    let disk = Disk::new("own-drawings");
    let templates = crate::store::drawing_template::DrawingTemplateStore::new(disk.store());
    let seen = templates.prefs();
    let mut mine = seen;
    mine.sync = None;
    assert_eq!(templates.sync_prefs(&seen, &mine).sync, None);
    let mut saved = session();
    saved.tabs[0] = chart(1, DataSource::Custom, "SERIES.VALUE");
    saved
        .desktop
        .reconcile(saved.tabs.iter().map(PersistedTab::id));
    assert!(SessionState::new(vec![]).save(&disk.store(), Ok(saved)));
    let ctx = egui::Context::default();
    let mut new = New::start(&disk);
    let (layout, chart, mut original) = new.with(1, |tab| {
        tab.add_panel(PanelKind::Watchlist, &ctx);
        let chart = tab.chart_ids()[0];
        let id = tab.chart_data(chart).unwrap().next_drawing_id;
        assert!(id < FIRST_ID);
        let mut shape = drawing(id, Scope::Global).drawing;
        shape.set_text("Custom range");
        tab.apply_planned_drawings(chart, vec![Add(shape)], id + 1);
        let original = tab.chart_data(chart).unwrap().drawings[0].clone();
        (tab.save_as("Series"), chart, original)
    });
    let own = move_to(&mut new, 1, chart, Destination::Window);
    new.with(1, |tab| assert!(tab.save_open_layout()));
    let edited = new.with(own, |tab| {
        let data = tab.chart_data(chart).unwrap();
        assert_eq!(data.drawings, std::slice::from_ref(&original));
        let id = original.id();
        original.set_text("Revised range");
        assert_ne!(data.drawings[0], original);
        tab.apply_planned_drawings(
            chart,
            vec![Replace {
                id,
                drawing: original,
            }],
            0,
        );
        let data = tab.chart_data(chart).unwrap();
        assert_eq!(data.drawings.len(), 1);
        data.drawings[0].clone()
    });
    new.save();
    drop(new);
    let mut new = New::start(&disk);
    new.tabs.meet_homes();
    assert_eq!(put_back(&mut new, own, chart, 1), 1);
    new.tabs.drop_closed(&ctx);
    new.with(1, |tab| {
        assert_eq!(
            tab.chart_data(chart).unwrap().drawings,
            std::slice::from_ref(&edited)
        );
        assert!(tab.save_open_layout());
    });
    let view = new.store.lock().unwrap().saved_view(layout).unwrap();
    let back = view.charts.iter().find(|pane| pane.id == chart).unwrap();
    assert_eq!(back.drawings.get("CUSTOM:SERIES.VALUE"), [edited]);
    assert!(
        new.store
            .lock()
            .unwrap()
            .shared_drawings()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn saving_a_copy_cannot_retarget_a_detached_chart_or_its_drawings() {
    let disk = Disk::new("home-copy");
    seed(&disk);
    let ctx = egui::Context::default();
    let mut new = New::start(&disk);
    let (layout, chart) = new.with(1, |tab| {
        tab.share_drawings_in_layout();
        tab.draw_rectangle();
        (tab.save_as("Original"), tab.chart_ids()[0])
    });
    let own = move_to(&mut new, 1, chart, Destination::Window);
    let original = new.with(own, |tab| tab.shown_shared_ids());
    assert_eq!(original.len(), 1);
    new.with(1, |tab| assert!(tab.save_open_layout()));
    // Put back was requested before the switch and would finish on the copy.
    new.ask(
        own,
        Request::Move {
            content: chart,
            to: Destination::Home,
        },
    );
    let request = new.with(1, |tab| tab.take_panel_requests().pop().unwrap());
    let copy = new.with(1, |tab| tab.save_as("Copy"));
    assert_ne!(layout, copy);
    new.ask(1, request);
    new.with(1, |tab| assert!(!tab.chart_ids().contains(&chart)));
    new.with(own, |tab| {
        assert!(!tab.can_go_home());
        assert_eq!(tab.shown_shared_ids(), original);
        tab.share_drawings_in_layout();
        tab.draw_rectangle();
    });
    let rows = new.store.lock().unwrap().shared_drawings().unwrap();
    let count = |id| {
        rows.iter()
            .filter(|row| row.scope == Scope::Layout(id))
            .count()
    };
    assert_eq!((count(layout), count(copy)), (2, 1));
    new.with(1, |tab| tab.open_layout(layout, &ctx));
    assert_eq!(put_back(&mut new, own, chart, 1), 1);
    assert_eq!(drawn(&new, 1), 2);
}

#[test]
fn what_is_removed_or_made_global_in_the_other_window_is_so_at_home() {
    let disk = Disk::new("shared-edits");
    seed(&disk);
    let mut new = New::start(&disk);
    let chart = new.with(1, |tab| {
        tab.share_drawings_in_layout();
        tab.chart_ids()[0]
    });
    for _ in 0..3 {
        draw_in_layout(&new, 1);
    }
    let own = move_to(&mut new, 1, chart, Destination::Tab);
    new.with(own, |tab| {
        let ids = tab.shown_shared_ids();
        tab.remove_shown(ids[0]);
        tab.make_global(ids[1]);
    });
    new.tabs.meet_homes();
    let session = persisted_session(&new.tabs).unwrap();
    let home = session.tabs.iter().find_map(|tab| match tab {
        PersistedTab::Chart(tab) if tab.id == 1 => Some(tab.shared.len()),
        PersistedTab::Panels(tab) if tab.id == 1 => Some(tab.workspace.shared.len()),
        _ => None,
    });
    assert_eq!(home, Some(1));
    let stored = new.store.lock().unwrap().shared_drawings().unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].scope, Scope::Global);
    assert_eq!(put_back(&mut new, own, chart, 1), 1);
    assert_eq!(drawn(&new, 1), 2);
}

#[test]
fn a_slot_goes_back_to_its_layout_and_to_no_other() {
    let disk = Disk::new("home");
    seed(&disk);
    let ctx = egui::Context::default();
    let mut new = New::start(&disk);
    let other = new.with(1, |tab| tab.save_as("Other"));
    let (layout, panel) = new.with(2, |tab| {
        tab.add_panel(PanelKind::Watchlist, &ctx);
        (tab.save_as("Mine"), tab.panel_ids()[0])
    });
    let own = move_to(&mut new, 2, panel, Destination::Tab);
    new.with(2, |tab| {
        assert!(tab.save_open_layout());
        tab.open_layout(other, &ctx);
    });
    new.tabs.meet_homes();
    new.with(own, |tab| assert!(!tab.can_go_home()));
    assert_eq!(put_back(&mut new, own, panel, 2), 0);
    new.with(2, |tab| assert!(!tab.has_panels() && !tab.is_asking()));
    // Its layout is there again.
    new.with(2, |tab| tab.open_layout(layout, &ctx));
    assert_eq!(put_back(&mut new, own, panel, 2), 1);
    new.with(2, |tab| assert_eq!(tab.panel_ids(), [panel]));
}

#[test]
fn a_slot_alone_in_its_window_is_not_offered_a_window() {
    let disk = Disk::new("own-window");
    seed(&disk);
    let ctx = egui::Context::default();
    let mut new = New::start(&disk);
    let panel = new.with(2, |tab| {
        tab.add_panel(PanelKind::Watchlist, &ctx);
        tab.panel_ids()[0]
    });
    let own = move_to(&mut new, 2, panel, Destination::Tab);
    new.tabs.note_own_windows();
    new.with(own, |tab| assert!(!tab.has_own_window()));
    new.ask(
        own,
        Request::Move {
            content: panel,
            to: Destination::Window,
        },
    );
    new.tabs.note_own_windows();
    new.with(own, |tab| assert!(tab.has_own_window()));
}

#[test]
fn an_assistant_reads_the_candles_of_a_chart_that_fell_asleep() {
    use crate::mcp::bridge::McpReply;
    use crate::mcp::chart::ChartCommand;
    let disk = Disk::new("asleep");
    seed(&disk);
    let new = New::start(&disk);
    let ctx = egui::Context::default();
    let hour = 3_600_000;
    let candles: Vec<_> = (1..=30)
        .map(|n| local_charts_market_core::Kline {
            open_time: n * hour,
            close_time: (n + 1) * hour - 1,
            open: 1.0,
            high: 2.0,
            low: 0.5,
            close: 1.5,
            volume: 9.0,
        })
        .collect();
    let (chart_id, _folder) = new.with(1, |tab| {
        let chart = tab.chart_ids()[0];
        (chart, tab.lay_chart_to_rest(chart, candles))
    });
    let command = ChartCommand::GetCandles {
        workspace_id: 1,
        chart_id,
        limit: 100,
        before: None,
    };
    let Ok(McpReply::Candles(reply)) = crate::host::mcp::chart::run(command, &new.tabs, &ctx)
    else {
        panic!("candles")
    };
    assert_eq!(reply.bars.len(), 30);
}

#[test]
fn a_slot_that_becomes_its_own_layout_or_outlives_its_own_keeps_copies() {
    let disk = Disk::new("copies");
    seed(&disk);
    let mut new = New::start(&disk);
    let (layout, chart) = new.with(1, |tab| {
        tab.share_drawings_in_layout();
        tab.draw_rectangle();
        (tab.save_as("Desk"), tab.chart_ids()[0])
    });
    let ids = |new: &New, tab: u64| new.with(tab, |tab| tab.shown_shared_ids());
    let original = ids(&new, 1);
    let own = move_to(&mut new, 1, chart, Destination::Tab);

    // A duplicate is no part of the layout, and has its own.
    let copy = new.with(own, |tab| tab.duplicate_snapshot());
    assert_eq!(copy.shared.len(), 1);
    assert_ne!(copy.shared[0].id, original[0]);
    let held = copy.panels.unwrap();
    assert_eq!((held.home, held.home_layout), (None, None));

    // The layout is deleted while its tab shows something else: the slot keeps what it showed.
    let other = new.with(2, |tab| tab.save_as("Other"));
    let ctx = egui::Context::default();
    new.with(1, |tab| {
        assert!(tab.save_open_layout());
        tab.open_layout(other, &ctx);
    });
    new.tabs.meet_homes();
    new.store.lock().unwrap().delete_layout(layout).unwrap();
    assert_eq!(drawn(&new, own), 1);
    assert_ne!(ids(&new, own), original);

    // Saved as a layout, it shares nothing with the one it left.
    let chart = new.with(3, |tab| {
        tab.share_drawings_in_layout();
        tab.draw_rectangle();
        tab.chart_ids()[0]
    });
    let original = ids(&new, 3);
    let own = move_to(&mut new, 3, chart, Destination::Tab);
    assert_eq!(ids(&new, own), original);
    let mine = new.with(own, |tab| tab.save_as("Mine"));
    let desk = new.with(3, |tab| tab.save_as("The rest"));
    let rows = new.store.lock().unwrap().shared_drawings().unwrap();
    let within = |layout: u64| {
        let scope = Scope::Layout(layout);
        rows.iter().filter(|row| row.scope == scope).count()
    };
    assert_eq!((within(mine), within(desk)), (1, 1));
}
