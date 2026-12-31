//! The screener's moves between docks, its own tab and a window, on the real tab and window state.
use super::*;
use crate::model::screener::place::{Destination, Place};
use crate::model::tab::windows::WindowClose;
use crate::model::watchlist::WatchlistInstrument;
use crate::workspace::screener::{How, Pick};

struct Rig {
    ctx: egui::Context,
    store: SharedStore,
    tabs: TabState,
    screener: Screener,
}

impl Rig {
    fn new() -> Self {
        let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        Self::over(store, session())
    }

    fn over(store: SharedStore, session: PersistedSession) -> Self {
        let (tabs, screener) = open_with_screener(&store, session);
        Self {
            ctx: egui::Context::default(),
            store,
            tabs,
            screener,
        }
    }

    fn relaunch(self) -> Self {
        let saved = persisted_session(&self.tabs);
        assert!(SessionState::new(vec![]).save(&self.store, saved));
        let session = read(&self.store);
        Self::over(self.store, session)
    }

    fn move_to(&mut self, to: Destination) {
        let store = self.store.clone();
        self.tabs
            .move_screener(&self.ctx, &self.screener, to, |tabs| blank(tabs, &store));
        self.tabs.drop_closed(&self.ctx);
    }

    fn toggle(&mut self) {
        let store = self.store.clone();
        self.tabs
            .toggle_screener(&self.ctx, &self.screener, true, |tabs| blank(tabs, &store));
        self.tabs.drop_closed(&self.ctx);
    }

    fn close(&mut self, tab: u64) {
        self.tabs.request_close(&self.ctx, tab);
        self.tabs.drop_closed(&self.ctx);
    }

    fn focus(&mut self, tab: u64) {
        self.tabs.windows().select_tab(tab);
        self.tabs.shared().note_focused_tab(tab);
    }

    fn own(&self) -> Option<u64> {
        self.tabs
            .find(|content| matches!(content, TabContent::Screener(_)))
    }

    fn window_of(&self, tab: u64) -> usize {
        let windows = self.tabs.windows().snapshot();
        let holds =
            |(window, _): &(crate::model::tab::windows::TabWindow, _)| window.tabs.contains(&tab);
        windows.iter().position(holds).expect("an open tab")
    }

    fn symbol(&self, tab: u64) -> String {
        let content = self.tabs.content(tab).unwrap();
        let content = content.lock().unwrap();
        let TabContent::Chart(workspace) = &*content else {
            unreachable!()
        };
        let saved = workspace.persisted();
        saved
            .charts
            .iter()
            .find(|chart| Some(chart.id) == saved.focused)
            .unwrap()
            .symbol
            .clone()
    }

    fn pick(&self, ticker: &str, how: How) -> Option<Pick> {
        let item = WatchlistInstrument::from_market(DataSource::Ibkr, ticker, ticker);
        self.tabs
            .open_screened(&self.ctx, &self.screener, Pick { item, how })
    }
}

fn blank(tabs: &mut TabState, store: &SharedStore) -> TabSlot {
    let quotes = WatchlistQuoteBook::default();
    TabSlot::new(TabContent::Chart(Box::new(ChartWorkspace::empty(
        tabs.allocate_id(),
        Timeframe::DAY_1,
        Arc::new(Mutex::new(WatchlistStore::new(store.clone()))),
        quotes.clone(),
        WatchlistQuoteCoordinator::new(quotes, Arc::new(|| {})),
        store.clone(),
    ))))
}

#[test]
fn it_goes_from_a_dock_to_its_tab_to_a_window_and_into_the_picked_chart_tab() {
    let mut rig = Rig::new();
    rig.focus(1);
    rig.toggle();
    assert!(rig.screener.docked_in(1), "the first time it is docked");
    assert_eq!(rig.own(), None);

    rig.move_to(Destination::Tab);
    let own = rig.own().expect("a tab of its own");
    assert!(!rig.screener.docked_in(1));
    assert_eq!(rig.window_of(own), 0);
    assert_eq!(rig.tabs.windows().focused_tab(), Some(own));

    rig.move_to(Destination::Window);
    assert_eq!(rig.own(), Some(own), "the same tab, moved");
    assert_eq!(rig.window_of(own), 1);
    rig.move_to(Destination::Tab);
    assert_eq!(rig.window_of(own), 0);
    assert_eq!(rig.tabs.windows().snapshot().len(), 1);

    rig.move_to(Destination::Dock(Some(3)));
    assert!(rig.screener.docked_in(3));
    assert_eq!(rig.own(), None);
    assert_eq!(rig.tabs.windows().focused_tab(), Some(3));

    // Straight from a dock to a window.
    rig.move_to(Destination::Window);
    assert_eq!(rig.window_of(rig.own().unwrap()), 1);
    assert_eq!(rig.screener.placement().last, Place::Window);
}

#[test]
fn leaving_the_only_tab_keeps_the_window_and_the_app() {
    let mut rig = Rig::new();
    rig.move_to(Destination::Tab);
    for tab in 1..=4 {
        rig.close(tab);
    }
    rig.move_to(Destination::Dock(None));
    assert_eq!(rig.own(), None);
    let windows = rig.tabs.windows().snapshot();
    assert_eq!(windows.len(), 1);
    let [chart] = windows[0].0.tabs[..] else {
        panic!("one blank chart tab: {:?}", windows[0].0.tabs)
    };
    assert!(rig.screener.docked_in(chart));
    assert!(rig.tabs.windows().take_requests().is_empty());
}

#[test]
fn closing_its_window_closes_the_screener_and_not_the_app() {
    let mut rig = Rig::new();
    rig.move_to(Destination::Window);
    let own = rig.own().unwrap();
    let windows = rig.tabs.windows().snapshot();
    let (charts, alone) = (windows[0].0.id, windows[1].0.id);
    let shared = rig.tabs.shared();
    assert!(shared.is_page_window(alone));
    assert!(!shared.is_page_window(charts));
    rig.tabs.windows().request_close_window(alone, false);
    assert_eq!(
        rig.tabs.windows().take_requests(),
        [TabRequest::CloseWindow(alone)]
    );
    assert_eq!(
        rig.tabs.windows().close_window(alone),
        WindowClose::CloseTabs
    );
    rig.tabs.request_close(&rig.ctx, own);
    rig.tabs.drop_closed(&rig.ctx);
    assert!(rig.tabs.content(own).is_none());
    assert!(!rig.screener.placement().open);
    // The button brings it back where it was.
    rig.toggle();
    assert_eq!(rig.window_of(rig.own().unwrap()), 1);
    // With no chart window left it is the app's last window.
    for tab in 1..=4 {
        rig.close(tab);
    }
    let last = rig.tabs.windows().snapshot()[0].0.id;
    assert!(!rig.tabs.shared().is_page_window(last));
}

/// "Rows open in: New chart tab" and a row's "Open in new chart tab", from a window that holds
/// only the screener.
#[test]
fn a_new_chart_tab_leaves_the_screeners_window_to_the_screener() {
    let mut rig = Rig::new();
    rig.focus(2);
    rig.move_to(Destination::Window);
    let own = rig.own().unwrap();
    rig.focus(own);
    let alone = rig.tabs.windows().snapshot()[1].0.id;
    rig.tabs.windows().note_focused(alone);
    let slot = blank(&mut rig.tabs, &rig.store);
    let connected = slot.id();
    rig.tabs.connect_new_chart(&rig.screener, slot);
    assert_eq!(rig.window_of(connected), 0);
    assert_eq!(rig.screener.placement().chart_tab, Some(connected));
    assert_eq!(rig.tabs.windows().focused_tab(), Some(own));

    let slot = blank(&mut rig.tabs, &rig.store);
    let opened = slot.id();
    let window = rig.tabs.window_for_new_chart();
    rig.tabs.register(slot, window);
    assert_eq!(rig.window_of(opened), 0);
    let shared = rig.tabs.shared();
    shared.note_screener_window(alone, &rig.screener);
    assert_eq!(rig.screener.placement().last, Place::Window);
    assert!(shared.is_page_window(alone), "its X closes it alone");

    // In a tab among the charts a new tab joins them there.
    rig.move_to(Destination::Tab);
    assert_eq!(rig.tabs.window_for_new_chart(), None);
}

#[test]
fn after_a_restart_the_chart_used_last_is_still_the_one_used_last() {
    let mut rig = Rig::new();
    rig.focus(3);
    rig.move_to(Destination::Tab);
    let own = rig.own().unwrap();
    rig.focus(own);
    let window = rig.tabs.windows().snapshot()[0].0.id;
    rig.tabs
        .shared()
        .note_screener_window(window, &rig.screener);
    let rig = rig.relaunch();
    assert!(rig.pick("PLTR", How::Show).is_none());
    assert_eq!(rig.symbol(3), "PLTR");
}

#[test]
fn rows_open_in_the_connected_tab_and_fall_back_to_the_one_used_last() {
    let mut rig = Rig::new();
    rig.focus(1);
    rig.focus(2);
    rig.move_to(Destination::Tab);
    let own = rig.own().unwrap();
    rig.focus(own);
    assert!(rig.pick("NET", How::Show).is_none());
    assert_eq!(rig.symbol(2), "NET", "the chart tab used last");
    assert_eq!(rig.tabs.windows().focused_tab(), Some(2));
    rig.focus(own);

    rig.screener.connect(Some(3));
    assert!(rig.pick("PLTR", How::Show).is_none());
    assert_eq!(rig.symbol(3), "PLTR");
    assert_eq!(rig.tabs.windows().focused_tab(), Some(3));

    // Connected still, in another window; on screen there, so the screener keeps the focus.
    let window = rig.tabs.windows().snapshot()[0].0.id;
    rig.tabs
        .windows()
        .apply(window, vec![TabBarEvent::MoveToNewWindow(3)]);
    rig.focus(own);
    assert!(rig.pick("GEV", How::Show).is_none());
    assert_eq!(rig.symbol(3), "GEV");
    assert_eq!(rig.tabs.windows().focused_tab(), Some(own));

    rig.close(3);
    assert!(rig.pick("AVGO", How::Show).is_none());
    assert_eq!(rig.symbol(2), "AVGO", "tab 3 was closed");

    for tab in [1, 2, 4] {
        rig.close(tab);
    }
    let left = rig.pick("VRT", How::Show).expect("no chart tab to use");
    assert_eq!(left.item.instrument.symbol, "VRT");
}

#[test]
fn the_shortcut_from_a_tab_with_no_charts_docks_in_the_chart_tab_used_last() {
    let mut rig = Rig::new();
    rig.focus(2);
    rig.move_to(Destination::Tab);
    let own = rig.own().unwrap();
    rig.focus(own);
    rig.toggle();
    assert_eq!(rig.tabs.windows().focused_tab(), Some(own), "already there");
    rig.move_to(Destination::Dock(Some(4)));
    rig.screener.hide();
    rig.focus(2);
    rig.toggle();
    assert!(rig.screener.docked_in(2));
    rig.toggle();
    assert!(!rig.screener.placement().open, "docked here, so put away");
}

#[test]
fn a_restart_finds_it_where_it_was_with_no_scan_running() {
    let mut rig = Rig::new();
    rig.move_to(Destination::Window);
    let own = rig.own().unwrap();
    let mut rig = rig.relaunch();
    assert_eq!(rig.own(), Some(own));
    assert_eq!(rig.window_of(own), 1);
    assert!(rig.screener.placement().open);

    rig.move_to(Destination::Dock(Some(2)));
    let mut rig = rig.relaunch();
    assert!(rig.screener.docked_in(2));
    assert_eq!(rig.own(), None);

    // The tab it was docked in closes: it is in no other, and comes back with that tab.
    rig.close(2);
    assert!([1, 3, 4].iter().all(|tab| !rig.screener.docked_in(*tab)));
    assert_eq!(rig.tabs.reopen_chart().unwrap().id, 2);
    assert!(rig.screener.docked_in(2));
}

#[test]
fn a_second_saved_screener_tab_is_dropped_and_its_row_reads_back() {
    let row = |id| {
        serde_json::from_value::<PersistedTab>(serde_json::json!({"id": id, "kind": "screener"}))
            .unwrap()
    };
    let mut tabs = vec![chart(1, DataSource::Ibkr, "NVDA"), row(5), row(6)];
    assert!(keep_one_screener(&mut tabs));
    assert_eq!(
        tabs.iter().map(PersistedTab::id).collect::<Vec<_>>(),
        [1, 5]
    );
    assert_eq!(
        serde_json::to_value(&tabs[1]).unwrap()["kind"],
        serde_json::json!("screener")
    );
    assert!(!keep_one_screener(&mut tabs[..1].to_vec()));
}

/// Pine Studio's Add to Chart and a new script alert follow the chart used last, not the tab
/// opened first.
#[test]
fn scripts_go_to_the_chart_tab_used_last_that_takes_them() {
    let mut rig = Rig::new();
    let symbol = |rig: &Rig| {
        let (tab, target) = rig.tabs.pine_target().expect("a chart");
        assert_eq!(target.on.workspace_id, tab);
        (tab, target.instrument.symbol)
    };
    for tab in [3, 2] {
        rig.focus(tab);
        assert_eq!(symbol(&rig), (tab, rig.symbol(tab)));
    }
    // A blank tab in front has no chart to put a script on.
    let store = rig.store.clone();
    let slot = blank(&mut rig.tabs, &store);
    let empty = slot.id();
    rig.tabs.register(slot, None);
    rig.focus(empty);
    assert_eq!(symbol(&rig).0, 2);
    for tab in 1..=4 {
        rig.close(tab);
    }
    assert!(rig.tabs.pine_target().is_none());
}

#[test]
fn detaching_to_window_uses_dedicated_size_preserves_window_frame_and_source_chart() {
    use crate::model::tab::saved_window::{SavedWindow, WindowMode, WindowState};
    use local_charts_market_core::screener::Preset;

    let mut rig = Rig::new();
    let main_win = rig.tabs.windows().snapshot()[0].0.id;
    let initial_frame = SavedWindow {
        position: Some([100.0, 80.0]),
        size: [1440.0, 900.0],
        mode: WindowMode::Normal,
        screens: Default::default(),
    };
    rig.tabs.windows().seed_saved(initial_frame.clone());
    rig.tabs.windows().publish_view(
        main_win,
        Some(egui::pos2(100.0, 80.0)),
        egui::vec2(1440.0, 900.0),
        WindowState::Normal,
    );

    // Edit preset and custom filter while docked in Tab 3.
    rig.focus(3);
    rig.move_to(Destination::Dock(Some(3)));
    rig.screener.test_edit_prefs(|prefs| {
        prefs.preset = Preset::Breakout;
        let mut filters = prefs.filters();
        filters.price = 25.0;
        prefs.set_filters(filters);
    });
    let expected_prefs = rig.screener.test_prefs();

    // Detach into its own dedicated TabWindow.
    rig.move_to(Destination::Window);
    let own = rig.own().expect("detached screener tab");
    let windows = rig.tabs.windows().snapshot();
    assert_eq!(windows.len(), 2);
    let (win, placement) = &windows[1];
    assert_eq!(win.tabs, vec![own], "no extra blank tab");
    assert_eq!(placement.size, crate::app::screener::SCREENER_WINDOW_SIZE);
    assert!(rig.tabs.shared().is_page_window(win.id));
    assert!(!rig.screener.docked_in(3), "dock highlight cleared");

    // Focusing and publishing the detached Screener window must NOT overwrite window.frame.
    rig.tabs.windows().note_focused(win.id);
    rig.tabs.windows().publish_view(
        win.id,
        Some(egui::pos2(400.0, 200.0)),
        crate::app::screener::SCREENER_WINDOW_SIZE,
        WindowState::Normal,
    );
    rig.tabs.windows().note_views(&Default::default(), 5_000);
    assert_eq!(
        rig.tabs.windows().unsaved_frame(5_000, 0),
        None,
        "detached Screener window must not clobber saved window.frame"
    );

    // Source chart (Tab 3) and filters survived detach.
    assert_eq!(rig.screener.test_prefs(), expected_prefs);
    assert!(rig.pick("PLTR", How::Show).is_none());
    assert_eq!(rig.symbol(3), "PLTR");

    // One-click Dock in sidebar (Destination::Dock(None)) returns to Tab 3 with filters intact.
    rig.move_to(Destination::Dock(None));
    assert_eq!(rig.own(), None);
    assert!(rig.screener.docked_in(3));
    assert_eq!(rig.screener.test_prefs(), expected_prefs);
}

#[test]
fn toolbar_screener_tab_is_distinct_from_right_rail_and_preserves_source_chart_and_filters() {
    use crate::ui::workspace::quick_access::Tool;
    use local_charts_market_core::screener::Preset;

    let mut rig = Rig::new();
    rig.focus(2);
    rig.screener.test_edit_prefs(|prefs| {
        prefs.preset = Preset::Gap;
    });

    // Right rail docks in place on Tab 2.
    {
        let content = rig.tabs.content(2).unwrap();
        let mut guard = content.lock().unwrap();
        let TabContent::Chart(ws) = &mut *guard else {
            unreachable!()
        };
        ws.set_screener(&rig.screener);
        ws.launch_tool_for_test(Tool::Screener);
    }
    assert!(rig.screener.docked_in(2));
    assert_eq!(rig.own(), None);

    // Toolbar Screener button beside Templates opens a Screener tab (distinct from right rail).
    let req = {
        let content = rig.tabs.content(2).unwrap();
        let mut guard = content.lock().unwrap();
        let TabContent::Chart(ws) = &mut *guard else {
            unreachable!()
        };
        ws.open_screener_tab_for_test()
    };
    assert_eq!(
        req,
        Some(crate::workspace::screener::Request::OpenTab { source: 2 })
    );
    let store = rig.store.clone();
    rig.tabs.move_screener_from(
        &rig.ctx,
        &rig.screener,
        Destination::Tab,
        Some(2),
        |tabs| blank(tabs, &store),
    );
    rig.tabs.drop_closed(&rig.ctx);
    let own = rig.own().expect("Screener tab opened");
    assert_eq!(rig.window_of(own), 0, "opened in the same chart window");
    assert!(!rig.screener.docked_in(2), "sidebar dock highlight cleared");
    assert_eq!(rig.screener.test_prefs().preset, Preset::Gap);

    // Result opens in source chart Tab 2.
    assert!(rig.pick("AMD", How::Show).is_none());
    assert_eq!(rig.symbol(2), "AMD");
}

#[test]
fn tab_to_window_and_shortcut_do_not_rewind_to_stale_dock_tab() {
    let mut rig = Rig::new();
    // Repro A: Dock in Tab 1, move to Tab, focus Tab 2, focus Screener tab, then Open in window.
    // Last used chart must stay Tab 2 (never rewound to stale dock_tab 1).
    rig.focus(1);
    rig.move_to(Destination::Dock(Some(1)));
    rig.move_to(Destination::Tab);
    let own = rig.own().expect("screener tab");
    rig.focus(2);
    rig.focus(own);
    rig.move_to(Destination::Window);
    assert!(rig.pick("PLTR", How::Show).is_none());
    assert_eq!(rig.symbol(2), "PLTR", "Last used chart must stay Tab 2");

    // Repro B: Window A holds Tab 1 (stale dock_tab), Window B holds Tab 2.
    // Close Screener while in Tab mode, focus Tab 2 in Window B, press Ctrl+Shift+F ->
    // Screener tab must open in Window B (not stale Window A).
    rig.move_to(Destination::Tab);
    let own = rig.own().expect("screener tab");
    let win_a = rig.tabs.window_of(1).unwrap();
    rig.tabs
        .windows()
        .apply(win_a, vec![TabBarEvent::MoveToNewWindow(2)]);
    let win_b = rig.tabs.window_of(2).unwrap();
    assert_ne!(win_a, win_b);
    rig.close(own);
    assert_eq!(rig.own(), None);
    assert_eq!(rig.screener.placement().last, Place::Tab);
    assert_eq!(rig.screener.placement().dock_tab, Some(1));

    rig.tabs.windows().note_focused(win_b);
    rig.focus(2);
    rig.toggle();
    let reopened = rig.own().expect("reopened screener tab");
    assert_eq!(
        rig.tabs.window_of(reopened),
        Some(win_b),
        "Ctrl+Shift+F from Window B must open Screener tab in Window B, not stale Window A"
    );
}

#[test]
fn toolbar_open_screener_tab_from_other_tab_never_flashes_docked_sidebar_mid_frame() {
    let mut rig = Rig::new();
    // Screener is docked open in Tab 1.
    rig.focus(1);
    rig.move_to(Destination::Dock(Some(1)));
    assert!(rig.screener.docked_in(1));

    // Switch to Tab 2 and click toolbar Screener beside Templates.
    let req = {
        let content = rig.tabs.content(2).unwrap();
        let mut guard = content.lock().unwrap();
        let TabContent::Chart(ws) = &mut *guard else {
            unreachable!()
        };
        ws.set_screener(&rig.screener);
        ws.open_screener_tab_for_test()
    };
    assert_eq!(
        req,
        Some(crate::workspace::screener::Request::OpenTab { source: 2 })
    );
    // Before root dispatch runs, Tab 2 must NOT claim the docked sidebar (no 1-frame flash).
    assert!(
        !rig.screener.docked_in(2),
        "open_screener_tab must not mutate dock_tab to Tab 2 mid-frame"
    );
    assert!(rig.screener.docked_in(1));

    // Root dispatch opens Screener tab targeting Tab 2 cleanly.
    let store = rig.store.clone();
    rig.tabs.move_screener_from(
        &rig.ctx,
        &rig.screener,
        Destination::Tab,
        Some(2),
        |tabs| blank(tabs, &store),
    );
    rig.tabs.drop_closed(&rig.ctx);
    assert!(!rig.screener.docked_in(1));
    assert!(!rig.screener.docked_in(2));
    assert!(rig.own().is_some());
    assert!(rig.pick("NVDA", How::Show).is_none());
    assert_eq!(rig.symbol(2), "NVDA");
}
