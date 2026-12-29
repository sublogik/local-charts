//! Exercise the real workspace serializer, SQLite transaction and window host
//! without a monitor, network requests or a user's actual profile.
use super::*;
use crate::app::screener::ScreenerTab;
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
use crate::workspace::screener::Screener;
use eframe::egui::{self, pos2, vec2};
use local_charts_market_core::{DataSource, Timeframe};

#[path = "save_benchmark.rs"]
mod save_benchmark;
#[path = "two_builds.rs"]
mod two_builds;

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
    open_with_screener(store, session).0
}

fn open_with_screener(store: &SharedStore, mut session: PersistedSession) -> (TabState, Screener) {
    let ctx = egui::Context::default();
    let watchlist = Arc::new(Mutex::new(WatchlistStore::new(store.clone())));
    let quotes = WatchlistQuoteBook::default();
    let coordinator = WatchlistQuoteCoordinator::new(quotes.clone(), Arc::new(|| {}));
    let own_tab = keep_one_screener(&mut session.tabs);
    let screener = Screener::restore(store.clone(), watchlist.clone(), own_tab);
    let slots: Vec<_> = session
        .tabs
        .into_iter()
        .map(|tab| {
            let workspace = match tab {
                PersistedTab::Chart(workspace) => workspace,
                PersistedTab::Special(tab) => {
                    let tab = ScreenerTab::new(tab.id, screener.clone());
                    return TabSlot::new(TabContent::Screener(Box::new(tab)));
                }
                PersistedTab::Unknown(_) => unreachable!(),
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
    let tabs = TabState::restore(
        slots,
        session.next_id,
        windows,
        TabTitleHost::load(store.clone()),
        TabLinkHost::load(store.clone()),
    );
    tabs.resume_last_chart(&screener);
    (tabs, screener)
}

fn read(store: &SharedStore) -> PersistedSession {
    let store = store.lock().unwrap();
    PersistedSession {
        next_id: store.setting("session.next_id").unwrap(),
        tabs: store.documents_strict("tab").unwrap(),
        desktop: store.setting(desktop::KEY).unwrap(),
    }
}

/// Run in release mode with `--ignored --nocapture` on each revision. Includes
/// reading the saved tabs and rebuilding the desktop, before any network work.
#[test]
#[ignore = "manual session restore benchmark"]
fn measure_saved_layout_restore() {
    let PersistedTab::Chart(mut desk) = crate::app::personal::desk() else {
        unreachable!()
    };
    // Real session rows store an explicit scale after the first save.
    for chart in &mut desk.charts {
        chart.scale_mode = Some(chart.price_scale_mode());
    }
    for (tabs, layouts, rounds) in [
        (1, 1, 21),
        (4, 10, 11),
        (10, 50, 9),
        (20, 100, 7),
        (40, 200, 5),
        (40, 0, 7),
    ] {
        let path = std::env::temp_dir().join(format!(
            "lc-restore-{}-{}.sqlite",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let db = Arc::new(Mutex::new(Store::open(&path).unwrap()));
        let views: Vec<_> = (1..=layouts)
            .map(|id| crate::model::SavedView {
                id,
                name: format!("Layout {id}"),
                timeframe: desk.timeframe,
                charts: desk.charts.clone(),
                columns: Some(desk.columns.clone()),
                sync: desk.sync,
                created_at_ms: 1000,
                last_opened_at_ms: None,
                candle_count: 0,
                autosave: None,
            })
            .collect();
        db.lock().unwrap().replace_saved_views(&views).unwrap();
        let saved = PersistedSession {
            next_id: tabs + 1,
            tabs: (1..=tabs)
                .map(|id| {
                    let mut tab = desk.clone();
                    tab.id = id;
                    tab.active_view = (layouts > 0).then_some(id);
                    PersistedTab::Chart(tab)
                })
                .collect(),
            desktop: Desktop::default(),
        };
        assert!(SessionState::new(vec![]).save(&db, Ok(saved.clone())));
        let restore = || {
            let start = Instant::now();
            let restored = open(&db, read(&db));
            let elapsed = start.elapsed();
            assert_eq!(persisted_session(&restored).unwrap().tabs, saved.tabs);
            elapsed
        };
        restore();
        let mut times: Vec<_> = (0..rounds).map(|_| restore()).collect();
        times.sort_unstable();
        eprintln!(
            "{tabs} tabs, {layouts} layouts, {rounds} runs: median {:?}",
            times[rounds / 2]
        );
        drop(db);
        std::fs::remove_file(path).unwrap();
    }
}

/// What one toolbar frame costs with a library of saved layouts: with nothing new, after a write
/// that has nothing to do with them, and after one layout was saved. Run in release mode with
/// `--ignored --nocapture --test-threads=1` on each revision.
#[test]
#[ignore = "manual saved layout index benchmark"]
fn measure_layout_index() {
    use crate::model::{Anchor, Drawing, Tool};
    use crate::store::cost::{Cpu, spread};
    let PersistedTab::Chart(desk) = chart(1, DataSource::Ibkr, "NVDA") else {
        unreachable!()
    };
    let drawing = |id: u64| {
        let left = id as i64 * 86_400_000;
        let anchors = [(left, 100.0), (left + 3_600_000, 101.5)]
            .map(|(time_ms, price)| Anchor { time_ms, price });
        let tool = Tool::Rectangle;
        Drawing::build(tool, id, &anchors, tool.default_style()).unwrap()
    };
    let cpu = Cpu::new();
    let ctx = egui::Context::default();
    for drawings in [1, 20] {
        for layouts in [1, 10, 50, 200] {
            let path = crate::store::other_writer::database("layout-index");
            let db = Arc::new(Mutex::new(Store::open(&path).unwrap()));
            let mut charts = desk.charts.clone();
            for pane in &mut charts {
                let market = local_charts_market_core::InstrumentId::new(pane.source, &pane.symbol);
                let set = (1..=drawings).map(drawing).collect();
                pane.drawings.put(&market.key(), set);
            }
            let mut views: Vec<_> = (1..=layouts)
                .map(|id| crate::model::SavedView {
                    id,
                    name: format!("Layout {id}"),
                    timeframe: desk.timeframe,
                    charts: charts.clone(),
                    columns: Some(desk.columns.clone()),
                    sync: desk.sync,
                    created_at_ms: 1000,
                    last_opened_at_ms: None,
                    candle_count: 0,
                    autosave: None,
                })
                .collect();
            db.lock().unwrap().replace_saved_views(&views).unwrap();
            let mut tab = desk.clone();
            tab.charts = charts;
            tab.active_view = Some(1);
            let session = PersistedSession {
                tabs: vec![PersistedTab::Chart(tab)],
                desktop: Desktop::default(),
                next_id: 2,
            };
            let tabs = open(&db, session);
            let frame = || {
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    tabs.each_chart(|workspace| workspace.draw_toolbar(ui, &ctx));
                });
                output.textures_delta.clear();
            };
            let bytes = serde_json::to_string(&views[0]).unwrap().len();
            eprintln!("{layouts} layouts, {drawings} drawings a chart, {bytes} bytes each");
            eprintln!("  first frame              {:8.3} ms", cpu.ms(frame).1);
            let mut write = 0i64;
            let mut case = |name: &str, change: &mut dyn FnMut(&Store, i64)| {
                let mut change = || {
                    write += 1;
                    change(&db.lock().unwrap(), write);
                };
                change();
                let sql = db.lock().unwrap().count_sql();
                frame();
                let sql = db.lock().unwrap().stop_counting(sql);
                let started = Instant::now();
                let mut times = Vec::new();
                while times.len() < 5 || (started.elapsed().as_millis() < 700 && times.len() < 400)
                {
                    change();
                    times.push(cpu.ms(frame).1);
                }
                eprintln!(
                    "  {name:24} {}, {} statements, {} text bytes",
                    spread(times),
                    sql.statements,
                    sql.read
                );
            };
            case("nothing new", &mut |_, _| {});
            case("after a setting write", &mut |store, write| {
                store.set_setting("measure.write", &write).unwrap();
            });
            case("after one layout changed", &mut |store, write| {
                // The last one: not the layout this tab has open, unless it is the only one.
                let view = views.last_mut().unwrap();
                view.last_opened_at_ms = Some(write);
                let payload = serde_json::to_string(view).unwrap();
                let sql = "UPDATE saved_view SET payload = ?1 WHERE id = ?2";
                let row = [payload, view.id.to_string()];
                store.raw_connection().execute(sql, row).unwrap();
            });
            let fresh = Store::open(&path).unwrap();
            let list = || cpu.ms(|| fresh.layout_index()).1;
            let first = list();
            let mut again = Vec::new();
            for write in 0..5 {
                let view = views.last_mut().unwrap();
                view.created_at_ms = 2_000 + write;
                let payload = serde_json::to_string(view).unwrap();
                let sql = "UPDATE saved_view SET payload = ?1 WHERE id = ?2";
                let row = [payload, view.id.to_string()];
                fresh.raw_connection().execute(sql, row).unwrap();
                again.push(list());
            }
            eprintln!("  list for the menu, first {first:8.3} ms");
            eprintln!("  list, one layout changed {}", spread(again));
            drop(fresh);
            let mut saves = Vec::new();
            for write in 0..5 {
                views[0].last_opened_at_ms = Some(write);
                let store = db.lock().unwrap();
                saves.push(cpu.ms(|| store.replace_saved_views(&views).unwrap()).1);
            }
            eprintln!("  (saving the library      {})", spread(saves));
            drop(tabs);
            drop(db);
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }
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
    state.error().confirm_exit(ExitQuestion::Tabs);
    assert_eq!(state.error().exit_pending(), Some(ExitQuestion::Tabs));
    state.error().dismiss();
    assert_eq!(state.error().exit_pending(), None);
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

#[test]
fn desktop_actions_are_routed_to_the_requesting_window_without_moving_tabs() {
    let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let tabs = open(&store, session());
    let host = tabs.windows();
    let source = host.focused_window().unwrap();
    host.select_tab(2);
    let before = host.window(source).unwrap();
    host.apply(
        source,
        vec![
            TabBarEvent::NewWindow,
            TabBarEvent::Duplicate(3),
            TabBarEvent::ReopenChart,
        ],
    );
    assert_eq!(
        host.take_requests(),
        [
            TabRequest::NewWindow(source),
            TabRequest::Duplicate(source, 3),
            TabRequest::ReopenChart(source),
        ]
    );
    let new_window = host.new_window(source, 7);
    assert_ne!(new_window, source);
    assert_eq!(host.window(source).unwrap(), before);
    assert_eq!(host.tabs_of(new_window), vec![7]);
}

#[test]
fn duplicate_is_independent_and_close_undo_is_local_last_first_and_bounded() {
    use crate::model::tab::link::LinkColor;
    let ctx = egui::Context::default();
    let db = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let mut saved = session();
    for id in 5..=11 {
        saved.tabs.push(chart(id, DataSource::Alpaca, "SPY"));
    }
    saved.next_id = 12;
    let mut tabs = open(&db, saved);
    tabs.shared().set_link(2, Some(LinkColor::Orange));
    let duplicate = tabs.duplicate_chart(2).unwrap();
    assert_eq!(duplicate.id, 12);
    assert_eq!(tabs.next_id(), 13);
    assert!(duplicate.active_view.is_none() && duplicate.link.is_none());
    assert_eq!(duplicate.focused, Some(2));
    assert_eq!(duplicate.charts[0].symbol, "AMD");
    assert_eq!(duplicate.charts[1].symbol, "TSLA");
    assert!(!duplicate.sync.symbol);
    assert_eq!(tabs.shared().view(2).unwrap().link, Some(LinkColor::Orange));
    assert!(tabs.duplicate_chart(999).is_none());
    assert_eq!(tabs.next_id(), 13, "no id spent on a missing tab");
    assert!(!tabs.shared().can_reopen());

    for id in (2..=11).rev() {
        tabs.request_close(&ctx, id);
    }
    tabs.drop_closed(&ctx);
    assert!(tabs.shared().can_reopen());
    let session = persisted_session(&tabs).unwrap();
    assert_eq!(session.tabs.len(), 1);
    assert!(
        !open(&db, session).shared().can_reopen(),
        "no history on disk"
    );
    let reopened = tabs.reopen_chart().unwrap();
    assert_eq!(reopened.id, 2);
    assert_eq!(reopened.charts[1].symbol, "TSLA");
    assert_eq!(reopened.link, Some(LinkColor::Orange));
    for id in 3..=9 {
        assert_eq!(tabs.reopen_chart().unwrap().id, id);
    }
    assert!(tabs.reopen_chart().is_none());
    assert!(!tabs.shared().can_reopen());
}

#[test]
fn restart_chord_reaches_the_normal_restart_action_once_and_respects_input_capture() {
    use crate::app::{AppAction, commands};
    use crate::ui::shortcut::{self, RESTART_APP};
    let ctx = egui::Context::default();
    let actions = Arc::new(Mutex::new(Vec::new()));
    ctx.add_plugin(commands::RestartShortcut(Arc::clone(&actions)));
    let modifiers = egui::Modifiers {
        ctrl: !shortcut::is_mac(),
        command: true,
        mac_cmd: shortcut::is_mac(),
        alt: true,
        shift: shortcut::is_mac(),
        ..Default::default()
    };
    let key = |repeat: bool, captured: bool, typing: bool| {
        let mut input = egui::RawInput::default();
        input.events.push(egui::Event::Key {
            key: egui::Key::R,
            physical_key: Some(egui::Key::R),
            pressed: true,
            repeat,
            modifiers,
        });
        if typing {
            input.events.push(egui::Event::Text("®".into()));
        }
        // egui derives repeats from the current set of held keys.
        if captured || typing {
            input.events.push(egui::Event::Key {
                key: egui::Key::R,
                physical_key: Some(egui::Key::R),
                pressed: false,
                repeat: false,
                modifiers,
            });
        }
        ctx.run_ui(input, |ui| {
            if captured {
                ui.input_mut(|input| {
                    RESTART_APP.consume(input);
                });
            }
        })
        .textures_delta
        .clear();
    };
    key(false, true, false);
    key(false, false, true);
    assert!(actions.lock().unwrap().is_empty());
    key(false, false, false);
    assert_eq!(*actions.lock().unwrap(), [AppAction::Restart]);
    actions.lock().unwrap().clear();
    key(true, false, false);
    assert!(actions.lock().unwrap().is_empty());
}

#[path = "closing_tests.rs"]
mod closing_tests;
#[path = "screener_tests.rs"]
mod screener_tests;
