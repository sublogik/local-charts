//! Every way a chart tab goes away writes what Autosave still holds: its own close button and key,
//! closing the others, closing a window, the last tab, and quitting. The edits are made on tabs in
//! front and behind others, inside the two seconds Autosave waits.
use super::*;
use crate::host::tab::window::TabRequest;
use crate::model::SavedView;
use crate::ui::window::tab_bar::TabBarEvent;

/// Tabs 1 to 4 in one window, tab `n` on layout `n` with Autosave on.
fn autosaved() -> (SharedStore, TabState) {
    let db = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let mut session = session();
    let views: Vec<_> = session
        .tabs
        .iter_mut()
        .map(|tab| {
            let PersistedTab::Chart(tab) = tab else {
                unreachable!()
            };
            tab.active_view = Some(tab.id);
            SavedView {
                id: tab.id,
                name: format!("Layout {}", tab.id),
                timeframe: tab.timeframe,
                charts: tab.charts.clone(),
                columns: Some(tab.columns.clone()),
                sync: tab.sync,
                panels: None,
                created_at_ms: 1000,
                last_opened_at_ms: None,
                candle_count: 0,
                autosave: Some(true),
            }
        })
        .collect();
    db.lock().unwrap().replace_saved_views(&views).unwrap();
    let tabs = open(&db, session);
    (db, tabs)
}

/// Turns the first chart of every tab upside down, which only the layout's row keeps.
fn edit_all(tabs: &TabState) {
    tabs.each_chart(|workspace| {
        assert!(!workspace.is_dirty());
        let chart = workspace.persisted().charts[0].id;
        workspace.set_scale_inverted(chart, true);
        assert!(workspace.is_dirty());
    });
}

/// The layouts whose stored row has the edit.
fn written(db: &SharedStore) -> Vec<u64> {
    let views = db.lock().unwrap().saved_views();
    views
        .iter()
        .filter(|view| view.charts[0].scale_inverted)
        .map(|view| view.id)
        .collect()
}

/// Carries out what the windows asked for, as the app does each frame.
fn process(tabs: &mut TabState, ctx: &egui::Context) {
    for request in tabs.windows().take_requests() {
        match request {
            TabRequest::Close(tab) => tabs.request_close(ctx, tab),
            TabRequest::CloseWindow(window) => {
                for tab in tabs.windows().tabs_of(window) {
                    tabs.request_close(ctx, tab);
                }
            }
            other => panic!("not about closing: {other:?}"),
        }
    }
    tabs.drop_closed(ctx);
}

fn refuse_writes(db: &SharedStore) {
    db.lock()
        .unwrap()
        .raw_connection()
        .execute_batch(
            "CREATE TEMP TRIGGER refuse BEFORE INSERT ON saved_view
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
}

fn accept_writes(db: &SharedStore) {
    db.lock()
        .unwrap()
        .raw_connection()
        .execute_batch("DROP TRIGGER refuse;")
        .unwrap();
}

#[test]
fn every_way_of_closing_tabs_writes_what_autosave_still_holds() {
    let ctx = egui::Context::default();
    type Close = fn(&TabState);
    let ways: [(&str, Close, &[u64]); 6] = [
        // The close button, the key and the menu all report this event.
        (
            "the tab in front",
            |tabs| {
                let window = tabs.windows().focused_window().unwrap();
                let front = tabs.focused_tab();
                assert_eq!(front, 1);
                tabs.windows()
                    .apply(window, vec![TabBarEvent::Close(front)]);
            },
            &[1],
        ),
        (
            "a tab behind another",
            |tabs| {
                let window = tabs.windows().focused_window().unwrap();
                tabs.windows().apply(window, vec![TabBarEvent::Close(3)]);
            },
            &[3],
        ),
        (
            "the other tabs",
            |tabs| {
                let window = tabs.windows().focused_window().unwrap();
                tabs.windows()
                    .apply(window, vec![TabBarEvent::CloseOthers(2)]);
            },
            &[1, 3, 4],
        ),
        (
            "the tabs to the right",
            |tabs| {
                let window = tabs.windows().focused_window().unwrap();
                tabs.windows()
                    .apply(window, vec![TabBarEvent::CloseToRight(2)]);
            },
            &[3, 4],
        ),
        (
            "a second window",
            |tabs| {
                let host = tabs.windows();
                let first = host.focused_window().unwrap();
                host.apply(first, vec![TabBarEvent::MoveToNewWindow(4)]);
                let second = host.snapshot()[1].0.id;
                host.apply(
                    first,
                    vec![TabBarEvent::MoveToWindow {
                        tab: 3,
                        window: second,
                    }],
                );
                host.request_close_window(second, false);
            },
            &[3, 4],
        ),
        (
            "every tab, the last one included",
            |tabs| {
                let window = tabs.windows().focused_window().unwrap();
                tabs.windows()
                    .apply(window, (1..=4).map(TabBarEvent::Close).collect());
            },
            &[1, 2, 3, 4],
        ),
    ];
    for (way, close, closed) in ways {
        let (db, mut tabs) = autosaved();
        edit_all(&tabs);
        close(&tabs);
        process(&mut tabs, &ctx);
        let open: Vec<u64> = tabs.slots().iter().map(TabSlot::id).collect();
        assert!(closed.iter().all(|tab| !open.contains(tab)), "{way}");
        assert_eq!(open.len(), 4 - closed.len(), "{way}");
        assert_eq!(written(&db), closed, "{way}");
    }
}

#[test]
fn quitting_writes_every_tab_and_says_when_one_could_not_be_written() {
    let (db, tabs) = autosaved();
    edit_all(&tabs);
    refuse_writes(&db);
    let unsaved = tabs.flush_autosave();
    assert_eq!(unsaved.len(), 4, "the quit has to ask");
    let question = ExitQuestion::Layouts(unsaved);
    let mut screen = crate::ui::render_tests::Clicker::new(egui::vec2(800.0, 500.0));
    let mut body = |ui: &mut egui::Ui| {
        crate::app::window::show_exit_question(ui.ctx(), &question);
    };
    for _ in 0..3 {
        screen.frame(Vec::new(), &mut body);
    }
    screen.save("exit-layouts-unsaved", &mut body);
    let words = screen.words().join(" ");
    assert!(words.contains("Layout 1, Layout 2"), "{words}");
    assert!(words.contains("disk full"), "{words}");
    // Quitting all the same loses nothing: the session keeps the edits as unsaved ones.
    let session = persisted_session(&tabs).unwrap();
    accept_writes(&db);
    open(&db, session).each_chart(|workspace| assert!(workspace.is_dirty()));
    assert_eq!(tabs.flush_autosave(), []);
    assert_eq!(written(&db), [1, 2, 3, 4]);
}

#[test]
fn a_tab_whose_edits_cannot_be_written_stays_open_and_asks() {
    let ctx = egui::Context::default();
    let (db, mut tabs) = autosaved();
    edit_all(&tabs);
    refuse_writes(&db);
    let window = tabs.windows().focused_window().unwrap();
    tabs.windows().apply(window, vec![TabBarEvent::Close(3)]);
    process(&mut tabs, &ctx);
    assert_eq!(tabs.slots().len(), 4, "nothing disappears by itself");
    assert_eq!(
        tabs.windows().focused_tab(),
        Some(3),
        "it comes to the front to ask"
    );

    // Closed again once there is room on the disk, it is written and goes.
    accept_writes(&db);
    tabs.windows().apply(window, vec![TabBarEvent::Close(3)]);
    process(&mut tabs, &ctx);
    assert_eq!(tabs.slots().len(), 3);
    assert_eq!(written(&db), [3]);
}

#[test]
fn a_tab_with_autosave_off_keeps_closing_without_a_word() {
    let ctx = egui::Context::default();
    let (db, mut tabs) = autosaved();
    let mut views = db.lock().unwrap().saved_views();
    views[0].autosave = None;
    db.lock().unwrap().replace_saved_views(&views).unwrap();
    edit_all(&tabs);
    refuse_writes(&db);
    tabs.request_close(&ctx, 1);
    tabs.drop_closed(&ctx);
    assert_eq!(tabs.slots().len(), 3);
    assert_eq!(written(&db), [] as [u64; 0]);
}

/// Autosave used to run only while a tab was drawn, so a tab behind another held its edits until
/// it was shown again.
#[test]
fn a_tab_that_draws_no_frames_is_saved_after_the_usual_wait() {
    let ctx = egui::Context::default();
    let (db, tabs) = autosaved();
    edit_all(&tabs);
    let started = Instant::now();
    tabs.tick_layouts(&ctx, started);
    assert_eq!(
        written(&db),
        [] as [u64; 0],
        "it waits for the edits to end"
    );
    while written(&db).len() < 4 && started.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(100));
        tabs.tick_layouts(&ctx, Instant::now());
    }
    assert_eq!(written(&db), [1, 2, 3, 4]);
    assert!(started.elapsed() >= Duration::from_secs(2));
}

/// `cargo test --release -- --ignored --nocapture closing_cost`
#[test]
#[ignore = "a measurement, not a check"]
fn closing_cost_by_library_size() {
    let ctx = egui::Context::default();
    for layouts in [4, 20, 200] {
        let (memory, tabs) = autosaved();
        let mut views = memory.lock().unwrap().saved_views();
        for id in 5..=layouts {
            let mut view = views[0].clone();
            view.id = id;
            views.push(view);
        }
        let path = std::env::temp_dir().join(format!(
            "lc-closing-{}-{layouts}.sqlite",
            std::process::id()
        ));
        let db = Arc::new(Mutex::new(Store::open(&path).unwrap()));
        db.lock().unwrap().replace_saved_views(&views).unwrap();
        let tabs = open(&db, persisted_session(&tabs).unwrap());
        edit_all(&tabs);
        let started = Instant::now();
        for tab in 1..=4 {
            tabs.request_close(&ctx, tab);
        }
        let each = started.elapsed() / 4;
        eprintln!("closing an edited tab, {layouts} layouts: {each:?}");
        assert_eq!(written(&db), [1, 2, 3, 4]);
        drop((tabs, db));
        let _ = std::fs::remove_file(path);
    }
}
