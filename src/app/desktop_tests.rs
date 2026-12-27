//! Exercise the real workspace serializer, SQLite transaction and window host
//! without a monitor, network requests or a user's actual profile.
use super::*;
use crate::app::tabs::TabSlot;
use crate::host::tab::link::TabLinkHost;
use crate::host::tab::title::TabTitleHost;
use crate::host::tab::window::{TabRequest, TabWindowHost};
use crate::model::chart::ib_desk::CandlePreset;
use crate::model::tab::saved_window::{WindowMode, WindowState};
use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
use crate::store::Store;
use crate::store::watchlist::WatchlistStore;
use crate::ui::window::tab_bar::TabBarEvent;
use crate::workspace::ChartWorkspace;
use eframe::egui::{self, pos2, vec2};
use local_charts_market_core::{DataSource, Timeframe};

fn screens() -> Vec<[i32; 4]> {
    vec![[-1920, 0, 1920, 1080], [0, 0, 2560, 1440]]
}

fn chart(id: u64, source: DataSource, symbol: &str) -> PersistedTab {
    let PersistedTab::Chart(mut tab) = crate::app::personal::desk() else {
        unreachable!()
    };
    tab.id = id;
    tab.focused = Some(2);
    tab.custom_title = Some(format!("Group {id}"));
    for pane in &mut tab.charts {
        pane.symbol = symbol.to_owned();
        pane.source = source;
        if id % 2 == 0 {
            CandlePreset::Classic.apply(&mut pane.appearance);
        }
    }
    if id == 2 {
        tab.sync.symbol = false;
        tab.charts[1].symbol = "TSLA".into();
    }
    PersistedTab::Chart(tab)
}

fn session() -> PersistedSession {
    PersistedSession {
        tabs: vec![
            chart(1, DataSource::Ibkr, "NVDA"),
            chart(2, DataSource::Schwab, "AMD"),
            chart(3, DataSource::Alpaca, "SPY"),
            chart(4, DataSource::Massive, "AAPL"),
        ],
        desktop: Desktop::default(),
        next_id: 7,
    }
}

fn open(store: &SharedStore, session: PersistedSession) -> TabState {
    let ctx = egui::Context::default();
    let watchlist = Arc::new(Mutex::new(WatchlistStore::new(store.clone())));
    let quotes = WatchlistQuoteBook::default();
    let coordinator = WatchlistQuoteCoordinator::new(quotes.clone(), Arc::new(|| {}));
    let slots: Vec<_> = session
        .tabs
        .into_iter()
        .map(|tab| {
            let PersistedTab::Chart(workspace) = tab else {
                unreachable!()
            };
            TabSlot::new(TabContent::Chart(Box::new(ChartWorkspace::restored(
                *workspace,
                watchlist.clone(),
                quotes.clone(),
                coordinator.clone(),
                store.clone(),
                &ctx,
            ))))
        })
        .collect();
    let windows = TabWindowHost::restore_desktop(
        slots.iter().map(TabSlot::id),
        session.desktop,
        None,
        &screens(),
        None,
    );
    TabState::restore(
        slots,
        session.next_id,
        windows,
        TabTitleHost::load(store.clone()),
        TabLinkHost::load(store.clone()),
    )
}

fn read(store: &SharedStore) -> PersistedSession {
    let store = store.lock().unwrap();
    PersistedSession {
        next_id: store.setting("session.next_id").unwrap(),
        tabs: store.documents_strict("tab").unwrap(),
        desktop: store.setting(desktop::KEY).unwrap(),
    }
}

#[test]
fn exit_and_relaunch_keep_two_windows_four_tabs_and_twelve_panes() {
    let path = std::env::temp_dir().join(format!(
        "lc-tabs-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let expected = {
        let db = Arc::new(Mutex::new(Store::open(&path).unwrap()));
        let tabs = open(&db, session());
        let host = tabs.windows();
        let a = host.focused_window().unwrap();
        host.apply(a, vec![TabBarEvent::MoveToNewWindow(4)]);
        let b = host.snapshot()[1].0.id;
        host.apply(a, vec![TabBarEvent::MoveToWindow { tab: 2, window: b }]);
        host.select_tab(3);
        host.select_tab(4);
        host.note_focused(b);
        host.publish_view(
            a,
            Some(pos2(-1820.0, 55.0)),
            vec2(1210.0, 735.0),
            WindowState::Normal,
        );
        host.publish_view(
            b,
            Some(pos2(170.0, 150.0)),
            vec2(1620.0, 840.0),
            WindowState::Normal,
        );
        host.note_views(&screens(), 123);
        host.publish_view(
            b,
            Some(pos2(0.0, 0.0)),
            vec2(2560.0, 1390.0),
            WindowState::Maximized,
        );
        host.note_views(&screens(), 124);
        host.request_close_window(a, true);
        host.request_close_window(b, true);
        assert_eq!(host.take_requests(), [TabRequest::Exit]);
        assert!(host.take_closed().is_empty());
        let snapshot = persisted_session(&tabs).unwrap();
        assert_eq!(snapshot.desktop.focused, Some(4));
        assert_eq!(snapshot.desktop.windows[0].tabs, [1, 3]);
        assert_eq!(snapshot.desktop.windows[1].tabs, [4, 2]);
        assert_eq!(snapshot.desktop.windows[0].active, 3);
        assert_eq!(snapshot.desktop.windows[1].active, 4);
        assert_eq!(
            snapshot
                .tabs
                .iter()
                .map(PersistedTab::id)
                .collect::<Vec<_>>(),
            [1, 3, 4, 2]
        );
        assert!(SessionState::new(vec![]).save(&db, Ok(snapshot.clone())));
        snapshot
    };
    {
        let db = Arc::new(Mutex::new(Store::open(&path).unwrap()));
        let reopened = read(&db);
        assert_eq!(reopened, expected);
        let tabs = open(&db, reopened);
        assert_eq!(tabs.focused_tab(), 4);
        let restored = persisted_session(&tabs).unwrap();
        assert_eq!(restored.desktop, expected.desktop);
        assert_eq!(restored.tabs, expected.tabs);
        let frames = tabs.windows().snapshot();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].1.position, Some(pos2(-1820.0, 55.0)));
        assert_eq!(frames[1].1.position, Some(pos2(170.0, 150.0)));
        assert_eq!(frames[1].1.size, vec2(1620.0, 840.0));
        assert_eq!(frames[1].1.mode, WindowMode::Maximized);
        for (i, tab) in restored.tabs.iter().enumerate() {
            let PersistedTab::Chart(workspace) = tab else {
                unreachable!()
            };
            assert_eq!(workspace.focused, Some(2));
            assert_eq!(workspace.charts.len(), 3);
            assert_eq!(
                workspace.charts[0].symbol,
                ["NVDA", "SPY", "AAPL", "AMD"][i]
            );
            assert_eq!(
                workspace.charts[1].symbol,
                ["NVDA", "SPY", "AAPL", "TSLA"][i]
            );
            assert_eq!(workspace.charts[1].timeframe, Some(Timeframe::MINUTE_15));
            assert_eq!(workspace.charts[2].timeframe, Some(Timeframe::WEEK_1));
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_write_failure_never_pairs_new_tabs_with_previous_windows() {
    let db = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let mut state = SessionState::new(vec![]);
    let mut before = session();
    before
        .desktop
        .reconcile(before.tabs.iter().map(PersistedTab::id));
    assert!(state.save(&db, Ok(before.clone())));
    let mut after = before.clone();
    after.tabs.pop();
    after.next_id += 2;
    after
        .desktop
        .reconcile(after.tabs.iter().map(PersistedTab::id));
    db.lock()
        .unwrap()
        .raw_connection()
        .execute_batch(
            "CREATE TEMP TRIGGER reject_groups BEFORE INSERT ON setting
        WHEN NEW.key = 'session.windows.v1' BEGIN SELECT RAISE(ABORT,'write refused'); END;",
        )
        .unwrap();
    assert!(!state.save(&db, Ok(after.clone())));
    assert!(state.error().visible_message().is_some());
    state.error().confirm_exit();
    assert!(state.error().exit_pending());
    state.error().dismiss();
    assert!(!state.error().exit_pending());
    assert_eq!(read(&db), before);
    db.lock()
        .unwrap()
        .raw_connection()
        .execute_batch("DROP TRIGGER reject_groups;")
        .unwrap();
    assert!(state.save(&db, Ok(after.clone())));
    assert_eq!(read(&db), after);
    assert!(state.error().visible_message().is_none());
}
