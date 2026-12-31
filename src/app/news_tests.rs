use super::*;
use crate::host::news::pages::tests::Rig as Feeds;
use crate::host::tab::link::TabLinkHost;
use crate::host::tab::title::TabTitleHost;
use crate::host::tab::window::TabWindowHost;
use crate::model::news::Scope;
use crate::store::Store;
use crate::ui::render_tests::Clicker;
use crate::ui::window::tab_bar::TabBarEvent;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

/// The tabs as a launch puts them up.
fn tabs(slots: Vec<TabSlot>) -> TabState {
    let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let windows = TabWindowHost::restore(slots.iter().map(TabSlot::id), Default::default());
    TabState::restore(
        slots,
        9,
        windows,
        TabTitleHost::load(store.clone()),
        TabLinkHost::load(store),
    )
}

fn other(id: u64) -> TabSlot {
    let tab = crate::ui::account::AccountTab::new(id, Default::default());
    TabSlot::new(TabContent::Account(Box::new(tab)))
}

fn news(tabs: &TabState) -> Option<u64> {
    tabs.find(|content| matches!(content, TabContent::News(_)))
}

fn draw(tabs: &TabState, id: u64, host: &NewsHost, clicker: &mut Clicker) {
    let content = tabs.content(id).unwrap();
    clicker.frame(Vec::new(), &mut |ui| {
        let TabContent::News(tab) = &mut *content.lock().unwrap() else {
            panic!("a News tab");
        };
        assert_eq!(tab.ui(ui, host, false, true, None), None);
    });
}

#[test]
fn news_opens_once_and_takes_a_window_of_its_own() {
    let ctx = egui::Context::default();
    let mut tabs = tabs(vec![other(1)]);
    tabs.open_news(false, &ctx);
    let id = news(&tabs).expect("a News tab");
    assert_eq!(tabs.windows().snapshot().len(), 1);
    assert_eq!(tabs.windows().focused_tab(), Some(id));
    tabs.open_news(false, &ctx);
    assert_eq!(tabs.slots().len(), 2, "the same one");

    tabs.open_news(true, &ctx);
    assert_eq!(news(&tabs), Some(id));
    let windows = tabs.windows().snapshot();
    assert_eq!(windows.len(), 2);
    let own = tabs.window_of(id).unwrap();
    assert_eq!(tabs.windows().tabs_of(own), [id]);
    assert!(tabs.shared().is_page_window(own), "its X closes it alone");
    tabs.open_news(true, &ctx);
    assert_eq!(tabs.windows().snapshot().len(), 2);
}

#[test]
fn a_restored_tab_reads_nothing_until_it_is_seen_and_nothing_once_it_is_closed() {
    let feeds = Feeds::new("tab");
    feeds.world.key.store(true, Ordering::SeqCst);
    let saved = Saved {
        scope: Scope::Watchlist,
        disabled: vec!["ib:TEST".into(), "from-later".into()],
        unread: true,
    };
    let tabs = tabs(vec![other(1), slot(2, &saved)]);
    assert!(tabs.keep_news(&feeds.host, crate::clock::now_ms()));
    assert!(!feeds.host.is_running() && !feeds.has_archive());

    let mut clicker = Clicker::new(egui::vec2(700.0, 500.0));
    draw(&tabs, 2, &feeds.host, &mut clicker);
    assert!(feeds.host.is_running());
    let content = tabs.content(2).unwrap();
    let TabContent::News(tab) = &*content.lock().unwrap() else {
        panic!("a News tab");
    };
    let kept = tab.saved();
    assert_eq!((kept.scope, kept.unread), (saved.scope, true));
    assert_eq!(kept.disabled, ["ib:TEST"]);
}

#[test]
fn closing_the_tab_ends_its_reading() {
    let feeds = Feeds::new("closing");
    let mut tabs = tabs(vec![other(1), slot(2, &Saved::default())]);
    let ctx = egui::Context::default();
    let mut clicker = Clicker::new(egui::vec2(700.0, 500.0));
    draw(&tabs, 2, &feeds.host, &mut clicker);
    let later = crate::clock::now_ms() + 60_000;
    assert!(tabs.keep_news(&feeds.host, later), "asleep, not closed");
    assert!(feeds.host.snapshot(2).is_none());
    assert!(feeds.host.is_running());
    draw(&tabs, 2, &feeds.host, &mut clicker);
    tabs.request_close(&ctx, 2);
    tabs.drop_closed(&ctx);
    assert!(!tabs.keep_news(&feeds.host, crate::clock::now_ms()));
    assert!(!feeds.host.is_running());
}

#[test]
fn selecting_a_cached_headline_wakes_its_tab_and_opens_the_same_story() {
    use crate::service::work_queue::wait_until;
    let feeds = Feeds::new("headline");
    feeds.world.key.store(true, Ordering::SeqCst);
    let mut tabs = tabs(vec![other(1), slot(2, &Saved::default())]);
    let mut clicker = Clicker::new(egui::vec2(750., 520.));
    draw(&tabs, 2, &feeds.host, &mut clicker);
    let instrument = InstrumentId::new(DataSource::Yahoo, "ABC");
    wait_until("first story", || {
        feeds.host.headlines(&instrument).is_some()
    });
    let later = crate::clock::now_ms() + 60_000;
    assert!(tabs.keep_news(&feeds.host, later));
    assert!(feeds.host.snapshot(2).is_none());
    let saved = feeds.host.headlines(&instrument).unwrap();
    let target = saved[0].target.clone();
    tabs.read_news(target.clone(), &egui::Context::default());
    assert_eq!(tabs.windows().focused_tab(), Some(2));
    draw(&tabs, 2, &feeds.host, &mut clicker);
    wait_until("reader wakes", || feeds.host.snapshot(2).is_some());
    draw(&tabs, 2, &feeds.host, &mut clicker);
    wait_until("reader shows the chosen story", || {
        feeds.host.snapshot(2).is_some_and(|snap| {
            snap.reader
                .as_ref()
                .is_some_and(|r| r.row.key == target.key)
        })
    });
}

#[test]
fn a_market_is_known_to_the_feeds_by_what_is_sure_of_it() {
    let of = |source, symbol: &str| listing(&InstrumentId::new(source, symbol)).unwrap();
    let share = of(DataSource::Alpaca, "BRK.B");
    assert_eq!(share.symbol.us_ticker.as_deref(), Some("BRK.B"));
    assert_eq!(share.lookup.as_deref(), Some("BRK B"));
    assert_eq!(share.symbol.conid, 0);

    let foreign = of(DataSource::Ibkr, "SHOP@TSE.CAD.195014116");
    assert_eq!(foreign.symbol.conid, 195014116);
    assert_eq!((foreign.symbol.us_ticker, foreign.lookup), (None, None));
    assert!(is_canadian(&foreign.instrument.unwrap()));
    assert!(!is_canadian(&InstrumentId::new(DataSource::Ibkr, "SHOP")));

    let coin = of(DataSource::Binance, "BTCUSDT");
    assert_eq!(coin.symbol.topics().count(), 0);
    assert_eq!(coin.lookup, None);
}

#[test]
fn reader_offers_to_dock_beside_the_chart() {
    let feeds = Feeds::new("dock");
    let mut tab = NewsTab::new(2, Settings::default());
    let mut screen = Clicker::new(egui::vec2(900., 600.));
    let mut wish = None;
    let mut draw = |ui: &mut egui::Ui| {
        if let Some(action) = tab.ui(ui, &feeds.host, false, true, None) {
            wish = Some(action);
        }
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    screen.click("Dock in sidebar", &mut draw);
    assert_eq!(
        wish,
        Some(Wish::Dock),
        "{:?}",
        screen.rect_of("Dock in sidebar")
    );
}

fn chart_slot(id: u64) -> TabSlot {
    use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
    use crate::store::watchlist::WatchlistStore;
    let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let book = WatchlistQuoteBook::default();
    let chart = crate::workspace::ChartWorkspace::empty(
        id,
        local_charts_market_core::Timeframe::MINUTE_1,
        Arc::new(Mutex::new(WatchlistStore::new(store.clone()))),
        book.clone(),
        WatchlistQuoteCoordinator::offline(book),
        store,
    );
    TabSlot::new(TabContent::Chart(Box::new(chart)))
}

#[test]
fn dock_moves_one_reader_and_releases_it_on_close() {
    use crate::service::work_queue::wait_until;
    let feeds = Feeds::new("side");
    feeds.world.key.store(true, Ordering::SeqCst);
    let mut tabs = tabs(vec![chart_slot(1), slot(2, &Saved::default())]);
    let mut screen = Clicker::new(egui::vec2(1100., 620.));
    draw(&tabs, 2, &feeds.host, &mut screen);
    let market = InstrumentId::new(DataSource::Yahoo, "ABC");
    wait_until("public story", || feeds.host.headlines(&market).is_some());
    let target = feeds.host.headlines(&market).unwrap()[0].target.clone();
    tabs.read_news(target.clone(), &screen.context());
    let shared = tabs.shared();
    draw(&tabs, 2, &feeds.host, &mut screen);
    wait_until("reader", || {
        feeds
            .host
            .snapshot(2)
            .is_some_and(|snap| snap.reader.is_some())
    });
    assert_eq!(shared.news_target(2, &[2]), None);
    assert_eq!(shared.news_target(2, &[1, 2]), Some(1));
    let dock = Dock { page: 2, chart: 1 };
    shared.place_news(Some(dock), Some(1));
    assert_eq!(tabs.windows().focused_tab(), Some(1));
    let mut panel = |ui: &mut egui::Ui| {
        if let Some((page, wish)) = shared.draw_news_dock(ui, &feeds.host, 1) {
            assert_eq!(page, 2);
            match wish {
                Wish::Tab => shared.place_news(None, Some(page)),
                Wish::Close => shared.place_news(None, None),
                _ => panic!("unexpected action {wish:?}"),
            }
        }
    };
    screen.frame(vec![], &mut panel);
    screen.click("Show over chart", &mut panel);
    screen.click("Dock in sidebar", &mut panel);
    screen.click("Open in tab", &mut panel);
    assert_eq!(tabs.windows().focused_tab(), Some(2));
    assert_eq!(
        feeds
            .host
            .snapshot(2)
            .unwrap()
            .reader
            .as_ref()
            .unwrap()
            .row
            .key,
        target.key
    );
    assert_eq!(feeds.world.fetched.load(Ordering::SeqCst), 1);
    shared.place_news(Some(dock), Some(1));
    screen.frame(vec![], &mut panel);
    screen.click("Close", &mut panel);
    assert!(feeds.host.snapshot(2).is_none());
    assert!(
        feeds.host.headlines(&market).is_some(),
        "footer can still wake the reader"
    );
    assert!(lock(&shared.news_dock).is_none());
}

#[test]
fn dock_prices_a_story_from_its_exact_open_and_last_completed_bar() {
    use crate::model::news::Action;
    use crate::service::work_queue::wait_until;
    let feeds = Feeds::new("reaction");
    // Monday, 9:41 a.m. New York. A later reply is still during the same session.
    let now = 1_796_654_460_000_i64;
    let clock = crate::clock::stopped::Stopped::new(now);
    let start = now.div_euclid(60_000) * 60_000 - 120_000;
    feeds.world.published.store(start, Ordering::SeqCst);
    feeds.world.key.store(true, Ordering::SeqCst);
    let tabs = tabs(vec![chart_slot(1), slot(2, &Saved::default())]);
    let mut screen = Clicker::new(egui::vec2(1100., 620.));
    draw(&tabs, 2, &feeds.host, &mut screen);
    wait_until("public story", || {
        feeds
            .host
            .snapshot(2)
            .is_some_and(|s| !s.page.rows.is_empty())
    });
    let story = feeds.host.snapshot(2).unwrap();
    let slot = tabs.content(1).unwrap();
    if let TabContent::Chart(chart) = &mut *lock(&slot) {
        chart.load_news_test_bars(start, now);
    }
    let row = &story.page.rows[0];
    assert_eq!(row.cursor.published, Some(start));
    let shared = tabs.shared();
    shared.place_news(Some(Dock { page: 2, chart: 1 }), Some(1));
    let mut draw = |ui: &mut egui::Ui| {
        assert!(shared.draw_news_dock(ui, &feeds.host, 1).is_none());
    };
    for article in [false, true] {
        if article {
            feeds.host.act(2, Action::Open(row.key.clone()));
            wait_until("headline-only reader", || {
                feeds.host.snapshot(2).is_some_and(|s| s.reader.is_some())
            });
        }
        for _ in 0..3 {
            screen.frame(vec![], &mut draw);
        }
        let words = screen.words();
        assert!(
            words.iter().any(|word| word.contains("+5.00%")),
            "{words:?}"
        );
        assert!(!words.iter().any(|word| word.contains("+50.00%")));
        assert!(words.iter().any(|word| word == "Since publication"));
        // The same candles are current on a feed that runs fifteen minutes behind.
        let delayed = now + 15 * 60_000;
        clock.set(delayed);
        if let TabContent::Chart(chart) = &mut *lock(&slot) {
            chart.load_news_test_bars(start, delayed);
            chart.set_news_test_delay(std::time::Duration::from_secs(900));
        }
        screen.frame(vec![], &mut draw);
        assert!(screen.words().iter().any(|word| word.contains("+5.00%")));
        // A successful reply carrying only this morning's old bars is not a new price.
        // The publication open may remain, but the latest close and move must go away.
        let later = now + 2 * 3_600_000;
        clock.set(later);
        if let TabContent::Chart(chart) = &mut *lock(&slot) {
            chart.load_news_test_bars(start, later);
        }
        screen.frame(vec![], &mut draw);
        let words = screen.words();
        assert!(words.iter().any(|word| word.contains("Free")), "{words:?}");
        if article {
            assert!(
                words.iter().any(|word| word == "At publication"),
                "{words:?}"
            );
        }
        assert!(
            !words
                .iter()
                .any(|word| word.contains("+5.00%") || word == "Latest"),
            "old candles just received must not price a current reaction: {words:?}"
        );
        clock.set(now);
        if let TabContent::Chart(chart) = &mut *lock(&slot) {
            chart.load_news_test_bars(start, now);
        }
        screen.frame(vec![], &mut draw);
        assert!(screen.words().iter().any(|word| word.contains("+5.00%")));
    }
    feeds.world.key.store(false, Ordering::SeqCst);
    screen.frame(vec![], &mut draw);
    assert!(
        !screen
            .words()
            .iter()
            .any(|word| word.contains("+5.00%") || word == "Since publication")
    );
}

#[test]
fn a_hidden_dock_releases_demand_and_forgets_a_closed_chart() {
    use crate::service::work_queue::wait_until;
    let feeds = Feeds::new("hidden-side");
    feeds.world.key.store(true, Ordering::SeqCst);
    let mut tabs = tabs(vec![chart_slot(1), slot(2, &Saved::default()), other(3)]);
    let mut screen = Clicker::new(egui::vec2(1100., 620.));
    let dock = Dock { page: 2, chart: 1 };
    let market = InstrumentId::new(DataSource::Yahoo, "ABC");
    tabs.shared().place_news(Some(dock), Some(1));
    let draw_dock = |tabs: &TabState, screen: &mut Clicker| {
        screen.frame(vec![], &mut |ui| {
            assert!(tabs.shared().draw_news_dock(ui, &feeds.host, 1).is_none());
        });
        wait_until("public story on chart", || {
            feeds
                .host
                .snapshot(2)
                .is_some_and(|snap| !snap.page.rows.is_empty())
        });
    };
    draw_dock(&tabs, &mut screen);
    let story = feeds.host.headlines(&market).unwrap()[0].target.key.clone();
    feeds
        .host
        .act(2, crate::model::news::Action::Open(story.clone()));
    wait_until("open on chart", || {
        feeds.host.snapshot(2).is_some_and(|s| s.reader.is_some())
    });
    let now = crate::clock::now_ms();
    tabs.keep_news(&feeds.host, now);
    assert!(feeds.host.is_awake());
    assert!(
        feeds.host.snapshot(2).is_some(),
        "the chart is showing its reader"
    );
    tabs.windows().select_tab(3);
    tabs.keep_news(&feeds.host, now);
    assert!(
        feeds.host.snapshot(2).is_none(),
        "out of sight, release demand immediately"
    );
    assert!(!feeds.host.is_awake(), "no list updates while asleep");
    assert!(feeds.host.headlines(&market).is_some(), "keep the footer");
    screen.frame(vec![], &mut |ui| {
        assert!(tabs.shared().draw_news_dock(ui, &feeds.host, 1).is_none());
    });
    assert!(
        !feeds.host.is_awake(),
        "a late frame cannot wake a hidden dock"
    );
    tabs.windows().select_tab(1);
    draw_dock(&tabs, &mut screen);
    assert_eq!(
        feeds
            .host
            .snapshot(2)
            .unwrap()
            .reader
            .as_ref()
            .unwrap()
            .row
            .key,
        story
    );
    assert_eq!(feeds.world.fetched.load(Ordering::SeqCst), 1, "no new poll");
    tabs.windows().select_tab(3);
    tabs.request_close(&screen.context(), 1);
    tabs.drop_closed(&screen.context());
    tabs.keep_news(&feeds.host, now);
    assert!(
        lock(&tabs.shared().news_dock).is_none(),
        "no longer follow a closed chart"
    );
    assert!(feeds.host.snapshot(2).is_none());
    assert!(feeds.host.headlines(&market).is_some());
}

#[test]
fn moving_the_news_tab_releases_the_hidden_docks_single_tape() {
    use crate::service::work_queue::wait_until;
    let feeds = Feeds::new("move-side");
    feeds.world.connected.store(true, Ordering::SeqCst);
    let tabs = tabs(vec![chart_slot(1), slot(2, &Saved::default()), other(3)]);
    let mut screen = Clicker::new(egui::vec2(1100., 620.));
    tabs.shared()
        .place_news(Some(Dock { page: 2, chart: 1 }), Some(1));
    screen.frame(vec![], &mut |ui| {
        assert!(tabs.shared().draw_news_dock(ui, &feeds.host, 1).is_none());
    });
    wait_until("one synthetic tape", || {
        feeds.world.lines.load(Ordering::SeqCst) == 1
    });
    tabs.windows().select_tab(3);
    tabs.keep_news(&feeds.host, crate::clock::now_ms());
    wait_until("no background tape", || {
        feeds.world.lines.load(Ordering::SeqCst) == 0
    });
    let own = tabs.window_of(2).unwrap();
    tabs.windows()
        .apply(own, vec![TabBarEvent::MoveToNewWindow(2)]);
    tabs.keep_news(&feeds.host, crate::clock::now_ms());
    assert!(lock(&tabs.shared().news_dock).is_none());
    assert_ne!(tabs.window_of(1), tabs.window_of(2));
    assert!(!feeds.host.is_awake());
}

#[test]
fn dock_news_skips_toolless_panel_tabs_and_preserves_unrelated_closed_tabs() {
    let ctx = egui::Context::default();
    let solo_panel = chart_slot(1);
    if let TabContent::Chart(ws) = &mut *lock(&solo_panel.content) {
        ws.set_alone_for_test();
        assert!(!ws.shows_chart_tools());
    }
    let mut tabs = tabs(vec![solo_panel, chart_slot(2), slot(3, &Saved::default()), other(4)]);

    // `news_target` skips the tool-less solo panel tab (1) and picks the real chart/blank tab (2).
    assert_eq!(tabs.shared().news_target(3, &[1, 3]), None);
    assert_eq!(tabs.shared().news_target(3, &[1, 2, 3]), Some(2));

    // Queue an unrelated pending tab close before docking News: `take_news_tab` must flush
    // `drop_closed` first rather than swallowing tab 4's closure and leaking its slot.
    tabs.windows().close_tab(4);
    tabs.dock_news(3, 1, &ctx);

    assert!(
        tabs.content(4).is_none() && tabs.slots().iter().all(|slot| slot.id() != 4),
        "unrelated closed tab must be cleaned up by drop_closed, not leaked"
    );
    assert_eq!(
        *lock(&tabs.shared().news_dock),
        Some(Dock { page: 3, chart: 2 }),
        "dock_news must skip tool-less panel tab 1 and dock onto chart tab 2"
    );
}

#[test]
fn grid_news_panel_shares_news_host_and_stays_alive_across_keep_news() {
    use crate::model::panel::{PanelKind, RightSlotSpan};
    use crate::service::work_queue::wait_until;
    use local_charts_chart_core::grid::PRESETS;

    let feeds = Feeds::new("grid-panel");
    feeds.world.key.store(true, Ordering::SeqCst);
    let slot = chart_slot(1);
    let ctx = egui::Context::default();
    if let TabContent::Chart(ws) = &mut *lock(&slot.content) {
        let market = InstrumentId::new(DataSource::Binance, "BTCUSDT");
        ws.add_chart_for(&market, &ctx);
        ws.pick_preset(PRESETS[9], &ctx);
        ws.set_news(&feeds.host);
        ws.set_right_slot(Some((PanelKind::News, RightSlotSpan::BothRight)), None, &ctx);
    }
    let mut tabs = tabs(vec![slot, other(2)]);
    let paper = Arc::new(Mutex::new(crate::host::paper::PaperHost::load(
        Arc::new(Mutex::new(Store::open_in_memory().unwrap())),
    )));
    let mut screen = Clicker::new(egui::vec2(1400., 800.));
    let content = tabs.content(1).unwrap();
    screen.frame(vec![], &mut |ui| {
        if let TabContent::Chart(ws) = &mut *lock(&content) {
            ws.ui(ui, &paper);
        }
    });
    assert!(feeds.host.is_running());
    let now = crate::clock::now_ms();
    assert!(
        tabs.keep_news(&feeds.host, now),
        "keep_news must keep embedded grid News panels alive"
    );
    assert!(feeds.host.is_awake());
    let market = InstrumentId::new(DataSource::Yahoo, "ABC");
    wait_until("grid panel public headline", || {
        feeds.host.headlines(&market).is_some()
    });
    // Switching away from the chart tab puts the embedded grid News panel to sleep immediately.
    tabs.windows().select_tab(2);
    assert!(tabs.keep_news(&feeds.host, now));
    assert!(!feeds.host.is_awake());

    // Open the real docked News sidebar simultaneously with the grid News panel on the same host.
    tabs.windows().select_tab(1);
    tabs.toggle_news_dock(1, &feeds.host, &ctx);
    screen.frame(vec![], &mut |ui| {
        if let TabContent::Chart(ws) = &mut *lock(&content) {
            ws.ui(ui, &paper);
        }
        let _ = tabs.shared().draw_news_dock(ui, &feeds.host, 1);
    });
    assert!(tabs.keep_news(&feeds.host, now));
    assert!(feeds.host.is_running() && feeds.host.is_awake());

    // Closing the grid News panel keeps the docked sidebar News alive on the shared host.
    if let TabContent::Chart(ws) = &mut *lock(&content) {
        ws.set_right_slot(None, None, &ctx);
    }
    assert!(
        tabs.keep_news(&feeds.host, now),
        "closing grid News must keep docked sidebar News alive"
    );
    assert!(feeds.host.is_running() && feeds.host.is_awake());

    // Re-open grid News, then close the docked sidebar News -> grid News stays alive.
    if let TabContent::Chart(ws) = &mut *lock(&content) {
        ws.set_right_slot(Some((PanelKind::News, RightSlotSpan::TopRight)), None, &ctx);
    }
    screen.frame(vec![], &mut |ui| {
        if let TabContent::Chart(ws) = &mut *lock(&content) {
            ws.ui(ui, &paper);
        }
    });
    tabs.toggle_news_dock(1, &feeds.host, &ctx);
    assert!(
        tabs.keep_news(&feeds.host, now),
        "closing sidebar News must keep grid News alive"
    );
    assert!(feeds.host.is_running() && feeds.host.is_awake());

    // Closing BOTH releases all demand and lets the shared NewsHost worker stop cleanly.
    if let TabContent::Chart(ws) = &mut *lock(&content) {
        ws.set_right_slot(None, None, &ctx);
    }
    assert!(!tabs.keep_news(&feeds.host, now));
    assert!(!feeds.host.is_running());
}
