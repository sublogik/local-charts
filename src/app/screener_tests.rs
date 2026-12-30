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
    assert!(shared.is_screener_window(alone));
    assert!(!shared.is_screener_window(charts));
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
    assert!(!rig.tabs.shared().is_screener_window(last));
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
    assert!(shared.is_screener_window(alone), "its X closes it alone");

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
