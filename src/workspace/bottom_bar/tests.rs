//! Offline checks of the workspace boundary. No background coordinator,
//! restored fetch, credential provider or user file is involved.
use super::*;
use crate::{
    host::alert::AlertHost,
    model::{
        bottom_bar::{Direction, MAX_PICKS, range::DAY_MS},
        watchlist::quote::{Freshness, WatchlistQuote},
    },
    service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator},
    store::{SharedStore, Store, watchlist::WatchlistStore},
    ui::render_tests::Screen,
    workspace::{chart::Chart, test_support::candle},
};
use local_charts_market_core::{
    DataSource, InstrumentId, Timeframe,
    market::quote::{MarketDataKind, QuoteDelivery},
    market::session::SessionMode,
};
use std::sync::{Arc, Mutex};

const NOW: i64 = 1_782_931_098_000;

pub(super) fn workspace() -> ChartWorkspace {
    let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let book = WatchlistQuoteBook::default();
    let mut w = ChartWorkspace::empty(
        1,
        Timeframe::DAY_1,
        Arc::new(Mutex::new(WatchlistStore::new(store.clone()))),
        book.clone(),
        WatchlistQuoteCoordinator::offline(book),
        store,
    );
    for (id, symbol) in [(1, "ETHUSDT"), (2, "BTCUSDT")] {
        let mut chart = Chart::from_session(
            serde_json::from_value(serde_json::json!({
                "id":id, "symbol":symbol, "source":DataSource::Binance, "y_zoom":1.0,
                "indicators":crate::model::IndicatorConfig::default()
            }))
            .unwrap(),
            Timeframe::DAY_1,
        );
        chart.candles = (0..600)
            .map(|i| {
                let start = (NOW.div_euclid(DAY_MS) - 599 + i) * DAY_MS;
                let mut c = candle(start, 100. + i as f64);
                c.close_time = start + DAY_MS - 1;
                c
            })
            .collect();
        chart.provided_ms = Some(NOW);
        chart.older.arrived(0);
        w.charts.push(chart);
    }
    w.focused = Some(2);
    w
}

#[test]
fn the_focused_range_reuses_history_and_does_not_fight_a_zoom_or_a_chart_change() {
    let mut w = workspace();
    let ctx = egui::Context::default();
    let first = w.charts[0].chart.visible_candles();
    w.choose_period(Range::Year, &ctx);
    assert_eq!(w.charts[0].chart.visible_candles(), first);
    assert_eq!(w.charts[1].chart.visible_candles(), 366);
    assert!(
        w.charts
            .iter()
            .all(|c| c.inbox.is_none() && c.older_inbox.is_none())
    );
    assert_eq!(w.fit_period(&ctx), Some(Range::Year));
    w.charts[1].chart.set_visible_candles(28);
    assert_eq!(w.fit_period(&ctx), None);
    assert_eq!(w.charts[1].chart.visible_candles(), 28);
    w.choose_period(Range::Ytd, &ctx);
    w.focused = Some(1);
    assert_eq!(w.fit_period(&ctx), None);
    w.choose_period(Range::Quarter, &ctx);
    w.charts[0].shown_session = SessionMode::Extended;
    assert_eq!(w.fit_period(&ctx), None);
    w.choose_period(Range::HalfYear, &ctx);
    w.charts[0].symbol = "LTCUSDT".to_owned();
    assert_eq!(w.fit_period(&ctx), None);
    w.choose_period(Range::Year, &ctx);
    w.charts[0].own_timeframe = Some(Timeframe::HOUR_1);
    assert_eq!(w.fit_period(&ctx), None);
}

#[test]
fn replay_start_opens_the_rewind_sheet_and_suppresses_live_figures() {
    use crate::model::{ReplayCommand, ReplayStart};
    let mut w = workspace();
    let mut screen = Screen::new(egui::vec2(900., 700.));
    w.toggle_replay();
    w.status_action(Action::StartDate, &mut Vec::new(), &screen.ctx);
    assert!(w.replay.is_choosing_date());
    let mut draw = |ui: &mut egui::Ui| w.show_replay_date_sheet(ui.ctx());
    screen.run(vec![], &mut draw);
    let sheet = screen.run(vec![], &mut draw);
    assert!(
        Screen::words(&sheet)
            .iter()
            .any(|s| s == tr!("Start Replay"))
    );
    let mut w = workspace();
    w.replay_command(ReplayCommand::Start {
        chart_id: Some(2),
        at: ReplayStart::At(NOW - 10 * DAY_MS),
    })
    .unwrap();
    let mut bar = Bar::default();
    bar.get_mut(4)
        .unwrap()
        .toggle_quote(InstrumentId::new(DataSource::Yahoo, "LYNX"));
    let mut data = Snapshot {
        now: NOW,
        ..Default::default()
    };
    w.fill_bar(&screen.ctx, &bar, None, &mut data);
    assert!(data.replay.is_some());
    assert!(data.quotes.is_empty());
    assert!(!w.quote_coordinator.has_subscriptions());
    assert!(data.calendar.is_none() && data.alerts.is_none() && data.account.is_none());
}

#[test]
fn range_requests_only_missing_history_and_rechecks_new_pages() {
    use local_charts_market_core::market::bucket::Grid;
    let mut w = workspace();
    let ctx = egui::Context::default();
    let older = w.charts[1].candles.drain(..500).collect::<Vec<_>>();
    let fit = Range::Year
        .fit(Grid::Utc, Timeframe::DAY_1, &w.charts[1].candles)
        .unwrap();
    assert!(fit.needs_older);
    assert_eq!(fit.count, 100);
    w.choose_period(Range::Year, &ctx);
    assert_eq!(w.charts[1].chart.visible_candles(), 100);
    w.charts[1].candles.splice(0..0, older);
    assert_eq!(w.fit_period(&ctx), Some(Range::Year));
    let fit = Range::Year
        .fit(Grid::Utc, Timeframe::DAY_1, &w.charts[1].candles)
        .unwrap();
    assert!(!fit.needs_older);
    assert_eq!(w.charts[1].chart.visible_candles(), fit.count);
    // A click before the first history answer must not spend the jump.
    let mut w = workspace();
    let bars = std::mem::take(&mut w.charts[1].candles);
    w.charts[1].loading = true;
    w.go_to_time(NOW - 300 * DAY_MS, &ctx);
    assert!(w.bottom.range.is_some());
    w.charts[1].candles = bars;
    w.charts[1].loading = false;
    w.fit_period(&ctx);
    assert!(w.bottom.range.is_none());
    assert!(w.charts[1].chart.saved_viewport().right_offset > 0.);
    let today = NOW.div_euclid(DAY_MS) * DAY_MS;
    assert!(
        Range::Day
            .fit(
                Grid::Utc,
                Timeframe::MINUTE_5,
                &[candle(today + 300000, 1.)]
            )
            .unwrap()
            .needs_older
    );
    assert!(
        !Range::Day
            .fit(Grid::Utc, Timeframe::MINUTE_5, &[candle(today, 1.)])
            .unwrap()
            .needs_older
    );
}

fn price() -> WatchlistQuote {
    WatchlistQuote {
        last: Some(121.),
        change: Some(11.),
        change_percent: Some(10.),
        timestamp_ms: Some(NOW - 1000),
        freshness: Freshness::Live,
        ..Default::default()
    }
}

#[test]
fn broker_delivery_must_be_known_current_and_marked_when_delayed() {
    let market = InstrumentId::new(DataSource::Ibkr, "ALDR");
    let read = |quote| quotes::read(market.clone(), quote, NOW);
    let mut q = price();
    assert!(read(q.clone()).last.is_none());
    for kind in [
        MarketDataKind::Unknown,
        MarketDataKind::Frozen,
        MarketDataKind::DelayedFrozen,
    ] {
        q.delivery = Some(QuoteDelivery {
            kind,
            received_at_ms: NOW,
        });
        let result = read(q.clone());
        assert_eq!(
            (result.last, result.change, result.percent),
            (None, None, None)
        );
    }
    for received_at_ms in [NOW - 61000, NOW + 1] {
        q.delivery = Some(QuoteDelivery {
            kind: MarketDataKind::Realtime,
            received_at_ms,
        });
        assert!(read(q.clone()).last.is_none());
    }
    q.delivery = Some(QuoteDelivery {
        kind: MarketDataKind::Delayed,
        received_at_ms: NOW,
    });
    q.timestamp_ms = Some(NOW - 900000);
    let delayed = read(q);
    assert!(delayed.delayed);
    assert_eq!(delayed.freshness, Some(Freshness::Delayed));
    assert_eq!(delayed.last, Some(121.));
}

#[test]
fn nonfinite_future_missing_or_stale_quotes_never_become_movers() {
    let read = |q| quotes::read(InstrumentId::new(DataSource::Binance, "BTCUSDT"), q, NOW);
    let mut rows = vec![read(price())];
    for at in [Some(NOW - DAY_MS), None] {
        rows.push(read(WatchlistQuote {
            freshness: Freshness::Delayed,
            delayed: true,
            timestamp_ms: at,
            ..price()
        }));
    }
    rows.push(read(WatchlistQuote {
        freshness: Freshness::MarketClosed,
        ..price()
    }));
    for at in [None, Some(i64::MIN), Some(NOW + 1), Some(NOW - 120000)] {
        rows.push(read(WatchlistQuote {
            timestamp_ms: at,
            ..price()
        }));
    }
    rows.push(read(WatchlistQuote {
        last: Some(f64::NAN),
        ..price()
    }));
    rows.push(read(WatchlistQuote {
        change_percent: Some(f64::INFINITY),
        ..price()
    }));
    rows.push(read(WatchlistQuote {
        freshness: Freshness::Stale,
        ..price()
    }));
    rows.push(read(WatchlistQuote {
        change_percent: Some(-15.),
        ..price()
    }));
    rows.push(read(WatchlistQuote {
        change_percent: Some(0.),
        ..price()
    }));
    let breadth = scan::coverage(&rows, rows.len(), false, None);
    assert_eq!((breadth.up, breadth.down, breadth.unchanged), (1, 1, 1));
    quotes::rank(&mut rows, Direction::Both);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].percent, Some(-15.));
    let mut gainers = rows.clone();
    quotes::rank(&mut gainers, Direction::Up);
    assert_eq!(gainers.len(), 1);
    assert_eq!(gainers[0].percent, Some(10.));
    quotes::rank(&mut rows, Direction::Down);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].percent, Some(-15.));
}

#[test]
fn a_quiet_footer_keeps_its_list_between_refreshes_and_follows_note_edits() {
    let mut w = workspace();
    let mut bar = Bar::default();
    bar.add(Kind::Watchlist).unwrap();
    bar.add(Kind::Note).unwrap();
    let lists = w.watchlist.clone();
    let id = lock(&lists).favorites();
    lock(&lists)
        .add_to_list(
            id,
            WatchlistInstrument::from_market(DataSource::Yahoo, "TEST", "TEST"),
        )
        .unwrap();
    let db = w.store.clone();
    let key = "localCharts.symbolNote.BINANCE:BTCUSDT";
    lock(&db).set_setting(key, &"First\nSecond").unwrap();
    let ctx = egui::Context::default();
    let mut read = |now| {
        let mut data = Snapshot {
            now,
            ..Default::default()
        };
        w.fill_bar(&ctx, &bar, None, &mut data);
        data
    };
    let initial = read(NOW);
    assert_eq!(initial.note.as_deref(), Some("First"));
    assert!(!initial.lists.is_empty());
    {
        let _busy = lock(&lists);
        let next = read(NOW + 16);
        assert_eq!(next.lists, initial.lists);
    }
    lock(&db).set_setting(key, &"Edited").unwrap();
    lock(&lists).rename_list(id, "Changed").unwrap();
    let refreshed = read(NOW + 1_100);
    assert_eq!(refreshed.note.as_deref(), Some("Edited"));
    assert_eq!(refreshed.lists[0].1, "Changed");
}

#[test]
fn a_waking_footer_renews_its_lease_and_changes_picks_without_waiting() {
    use crate::service::watchlist_quotes::SIDEBAR_LEASE_MS;
    let mut w = workspace();
    let mut bar = Bar::default();
    let first = InstrumentId::new(DataSource::Yahoo, "LYNX");
    let next = InstrumentId::new(DataSource::Yahoo, "MESA");
    bar.get_mut(4).unwrap().picks = vec![first.clone()];
    let draw = |w: &mut ChartWorkspace, bar: &Bar, now| {
        let mut data = Snapshot {
            now,
            ..Default::default()
        };
        w.bar_quotes(bar, &mut data);
        w.bottom.ui.tray.shown = bar.blocks.iter().map(|b| b.id).collect();
        w.update_bar_demand(&egui::Context::default(), bar, &data);
    };
    draw(&mut w, &bar, NOW);
    assert_eq!(w.quote_coordinator.subscriber_count(&first), 1);
    // expire_hidden_views advances the engine's clock. The next visible
    // frame must see that same elapsed time, even without interim draws.
    w.quote_coordinator.expire_hidden_views();
    assert!(!w.quote_coordinator.has_subscriptions());
    let awake = NOW + SIDEBAR_LEASE_MS + 1;
    draw(&mut w, &bar, awake);
    assert_eq!(w.quote_coordinator.subscriber_count(&first), 1);
    bar.get_mut(4).unwrap().picks = vec![next.clone()];
    draw(&mut w, &bar, awake + 16);
    assert_eq!(w.quote_coordinator.subscriber_count(&first), 0);
    assert_eq!(w.quote_coordinator.subscriber_count(&next), 1);
    bar.hidden = true;
    draw(&mut w, &bar, awake + 32);
    assert!(!w.quote_coordinator.has_subscriptions());
    bar.hidden = false;
    draw(&mut w, &bar, awake + 48);
    assert_eq!(w.quote_coordinator.subscriber_count(&next), 1);
}

#[test]
fn a_footer_spark_follows_corrections_with_the_same_quote_and_candle_count() {
    let mut w = workspace();
    let mut bar = Bar::default();
    let market = InstrumentId::new(DataSource::Binance, "BTCUSDT");
    bar.get_mut(4).unwrap().toggle_quote(market.clone());
    w.quote_book
        .apply(std::collections::HashMap::from([(market.key(), price())]));
    let at = NOW - 1_000;
    w.charts[1].own_timeframe = Some(Timeframe::MINUTE_1);
    w.charts[1].candles = vec![
        candle(at - 60_000, 110.),
        candle(at, 121.),
        candle(at + 60_000, 999.),
    ]
    .into();
    let spark = |w: &mut ChartWorkspace| {
        let mut data = Snapshot {
            now: NOW,
            ..Default::default()
        };
        w.bar_quotes(&bar, &mut data);
        data.quotes[&4][0].spark.clone()
    };
    assert_eq!(spark(&mut w), [110., 121.]);
    assert_eq!(Arc::strong_count(w.charts[1].candles.shared()), 1);
    w.charts[1].candles[0] = candle(at - 60_000, 115.);
    assert_eq!(spark(&mut w), [115., 121.]);
    assert_eq!(Arc::strong_count(w.charts[1].candles.shared()), 1);
}

#[test]
fn the_footer_editor_refreshes_chart_titles_while_reusing_its_watchlists() {
    let mut w = workspace();
    let bar = Bar::default();
    w.bottom.ui.edit(4);
    let key = ChartWorkspace::chart_instrument(&w.charts[1]).key();
    let mut read = |title: &str, now| {
        w.charts[1].chart.set_title(Some(title.to_owned()));
        let mut data = Snapshot {
            now,
            ..Default::default()
        };
        w.bar_quotes(&bar, &mut data);
        assert_eq!(data.names[&key], title);
        assert!(!data.lists.is_empty());
        w.bottom.quotes.keep_editor_lists(data);
    };
    read("Before", NOW);
    read("After", NOW + 16);
}

#[test]
fn the_footer_shares_the_book_never_claims_a_gateway_line_and_releases_on_hide() {
    let mut w = workspace();
    let mut bar = Bar::default();
    bar.add(Kind::Sessions);
    let q = bar.get_mut(4).unwrap();
    q.toggle_quote(InstrumentId::new(DataSource::Ibkr, "ALDR"));
    q.toggle_quote(InstrumentId::new(DataSource::Formula, "IBKR:ALDR/2"));
    let read = |w: &mut ChartWorkspace, bar: &Bar, data: &mut Snapshot| {
        w.bar_quotes(bar, data);
        w.bottom.ui.tray.shown = bar.blocks.iter().map(|b| b.id).collect();
        w.update_bar_demand(&egui::Context::default(), bar, data);
    };
    read(&mut w, &bar, &mut Snapshot::default());
    assert!(!w.quote_coordinator.has_subscriptions());
    for n in 0..3 {
        let id = bar.add(Kind::Quotes).unwrap();
        for i in 0..MAX_PICKS {
            bar.get_mut(id)
                .unwrap()
                .toggle_quote(InstrumentId::new(DataSource::Yahoo, format!("AB{n}{i}")));
        }
    }
    let id = bar.add(Kind::Sectors).unwrap();
    bar.add(Kind::Sectors);
    let requested = quotes::wanted(bar.blocks.iter(), &Snapshot::default(), &[], &[]);
    assert_eq!(requested.len(), MAX_PICKS + 11);
    assert!(requested.iter().all(|i| i.source == DataSource::Yahoo));
    let mut data = Snapshot::default();
    read(&mut w, &bar, &mut data);
    assert_eq!(data.quotes[&id].len(), 11);
    let coverage = &data.lists_used[&id];
    assert_eq!(coverage.total, 11);
    assert!(!coverage.complete());
    assert!(w.quote_coordinator.has_subscriptions());
    bar.hidden = true;
    let mut next = Settings::default();
    next.library.shared = bar.clone();
    w.save_bar(&Settings::default(), next, 1, None);
    assert!(!w.quote_coordinator.has_subscriptions());
    read(&mut w, &bar, &mut Snapshot::default());
    assert!(!w.quote_coordinator.has_subscriptions());
    bar.hidden = false;
    for b in &mut bar.blocks {
        b.visible = false;
    }
    assert!(quotes::wanted(bar.blocks.iter(), &Snapshot::default(), &[], &[]).is_empty());
}

#[test]
fn spare_lines_only_serve_small_public_sets_and_never_expand_a_big_list() {
    use crate::model::bottom_bar::Block;
    let mut watch = Block::new(Kind::Watchlist, 1);
    watch.list = Some(1);
    let holdings = Block::new(Kind::Holdings, 2);
    let instrument = |symbol: &str| InstrumentId::new(DataSource::Yahoo, symbol);
    let mut picks = vec![instrument("LYNX"), instrument("ALDR")];
    let list = (0..1000).map(|i| instrument(&format!("A{i}"))).collect();
    let mut data = Snapshot {
        lists: vec![
            (1, "Big".into(), list),
            (
                2,
                "Small".into(),
                vec![instrument("LYNX"), instrument("MESA")],
            ),
        ],
        ..Default::default()
    };
    assert!(quotes::wanted([&watch].into_iter(), &data, &[], &[]).is_empty());
    watch.list = Some(2);
    let demand = quotes::wanted([&watch, &holdings].into_iter(), &data, &picks, &[]);
    assert_eq!(
        demand,
        vec![instrument("LYNX"), instrument("MESA"), instrument("ALDR")]
    );
    data.private = true;
    assert!(quotes::wanted([&holdings].into_iter(), &data, &picks, &[]).is_empty());
    data.private = false;
    picks.extend((0..MAX_PICKS).map(|i| instrument(&format!("B{i}"))));
    assert!(quotes::wanted([&holdings].into_iter(), &data, &picks, &[]).is_empty());
}

#[test]
fn status_bar_shortcut_ignores_altgr_and_follows_the_keyboard_settings() {
    use crate::ui::shortcut::{custom, is_mac};
    use egui::{Event, Key, Modifiers};

    let mut w = workspace();
    let mut screen = Screen::new(egui::vec2(900., 480.));
    let mut press = |key, modifiers| {
        for pressed in [true, false] {
            let event = Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers,
            };
            screen.run(vec![event], |ui| {
                w.reserve_status_keys(ui);
                w.handle_keyboard(ui);
                w.show_chart_status(ui, &mut Vec::new());
            });
        }
        w.bottom.inactive
    };
    let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
    assert!(!press(Key::B, ctrl | Modifiers::ALT), "AltGr is for typing");
    let entry = custom::entries()
        .into_iter()
        .find(|e| e.title == tr!("Status bar"))
        .expect("the status bar is listed in Keyboard shortcuts");
    let primary = if is_mac() {
        Modifiers::MAC_CMD | Modifiers::COMMAND
    } else {
        ctrl
    };
    assert!(press(Key::B, primary | Modifiers::SHIFT));
    let before = custom::current();
    let change = entry.record(Key::F8, Modifiers::NONE).unwrap();
    assert!(custom::install(change.bindings));
    assert!(press(Key::B, primary | Modifiers::SHIFT));
    assert!(!press(Key::F8, Modifiers::NONE));
    assert!(custom::install(entry.clear()));
    assert!(!press(Key::F8, Modifiers::NONE));
    assert!(custom::install(before));
}

#[test]
fn all_tools_can_restore_this_windows_status_bar_even_with_the_rail_hidden() {
    use crate::model::bottom_bar::WINDOWS;
    use crate::ui::render_tests::Clicker;

    for rail_hidden in [false, true] {
        let mut w = workspace();
        let window = egui::ViewportId::ROOT.0.value();
        let mut saved = Settings::default();
        let mut bar = Bar::default();
        bar.hidden = true;
        bar.group_ranges = false;
        saved.windows.insert(window, bar.clone());
        saved.windows.insert(window ^ 1, bar);
        {
            let db = lock(&w.store);
            db.set_setting(WINDOWS, &saved.windows).unwrap();
            db.set_setting(
                "workspace.quickAccess",
                &serde_json::json!({"hidden":rail_hidden}),
            )
            .unwrap();
        }
        let mut clicker = Clicker::new(egui::vec2(960., 620.));
        let mut frame = |ui: &mut Ui| {
            let mut actions = Vec::new();
            w.show_chart_status(ui, &mut actions);
            w.show_quick_access(ui, &mut actions);
        };
        for _ in 0..3 {
            clicker.frame(vec![], &mut frame);
        }
        clicker.click(tr!("All tools"), &mut frame);
        assert!(clicker.popup_open());
        assert!(
            clicker
                .words()
                .contains(&crate::ui::shortcut::STATUS_BAR.label())
        );
        clicker.save(&format!("restore-status-bar-{rail_hidden}"), &mut frame);
        clicker.click_text(tr!("Status bar"), &mut frame);
        assert!(!w.bottom.inactive);
        saved.windows.get_mut(&window).unwrap().hidden = false;
        assert_eq!(*settings::Cache::default().refresh(&w.store), saved);
    }
}

#[test]
fn hidden_stops_work_but_takes_a_stale_or_displaced_feed_seriously() {
    let mut w = workspace();
    let mut settings = Settings::default();
    settings.library.shared.hidden = true;
    let bar = &mut settings.library.shared;
    bar.get_mut(4)
        .unwrap()
        .toggle_quote(InstrumentId::new(DataSource::Yahoo, "MESA"));
    bar.blocks.retain(|b| b.kind != Kind::Feeds);
    lock(&w.store)
        .set_setting(crate::model::bottom_bar::KEY, &settings.library)
        .unwrap();
    let mut screen = Screen::new(egui::vec2(900., 480.));
    for (taken, stale, label) in [
        (false, false, None),
        (true, true, Some(tr!("Live data in use elsewhere"))),
        (false, true, Some(tr!("Stale"))),
        (false, false, None),
    ] {
        w.charts[0].chart.set_feed_taken(taken);
        w.charts[0].chart.set_stale(stale);
        screen.run(vec![], |ui| w.show_chart_status(ui, &mut Vec::new()));
        assert_eq!(w.bottom.inactive, label.is_none());
        assert!(!w.quote_coordinator.has_subscriptions());
        let mut data = Snapshot {
            now: NOW,
            ..Default::default()
        };
        w.bar_feeds(&mut data);
        assert_eq!(
            data.feeds.iter().find(|f| f.trouble).map(|f| f.label),
            label
        );
    }
    w.charts[1]
        .chart
        .set_feed_delay(Some(std::time::Duration::from_secs(900)));
    let mut data = Snapshot {
        now: NOW,
        ..Default::default()
    };
    w.bar_feeds(&mut data);
    assert!(data.feeds[1].delayed);
    assert_eq!(data.feeds[1].label, tr!("Delayed"));
}

#[test]
fn a_completed_scan_joins_only_the_selected_list_and_source_and_carries_its_time() {
    use crate::model::{bottom_bar::Block, watchlist::Watchlist};
    use local_charts_market_core::screener::{Candidate, Cap, Metrics, Row};
    let source = DataSource::Yahoo;
    let mut list = Watchlist::new("A");
    for (provider, symbol) in [
        (source, "ALDR"),
        (source, "LYNX"),
        (source, "SAGE"),
        (DataSource::Ibkr, "MESA"),
    ] {
        list.add(super::super::screener::instrument(provider, symbol), None)
            .unwrap();
    }
    let rows: Vec<_> = [
        ("ALDR", 6.),
        ("MESA", -100.),
        ("ALDR", 90.),
        ("WREN", 95.),
        ("SAGE", f64::NAN),
        ("LYNX", -9.),
    ]
    .into_iter()
    .map(|(symbol, percent)| {
        let mut data = Metrics::calculate(&workspace_candles(), 6).unwrap();
        data.change = Some(percent);
        Row {
            stock: Candidate {
                ticker: symbol.into(),
                name: String::new(),
                cap: Cap::Unknown,
            },
            data,
            extended: Default::default(),
        }
    })
    .collect();
    let mut cache = scan::Cache::default();
    let mut block = Block::new(Kind::Watchlist, 1);
    let (counts, quotes) = cache.read(&block, &list, source, NOW, &rows, false);
    assert_eq!(
        (counts.total, counts.up, counts.down, counts.at),
        (4, 1, 1, Some(NOW))
    );
    assert!(counts.scanned);
    assert_eq!(quotes.len(), 2);
    assert_eq!(quotes[0].instrument.symbol, "LYNX");
    assert!(quotes.iter().all(|q| q.delayed && q.as_of == Some(NOW)));
    block.direction = Direction::Up;
    let (_, quotes) = cache.read(&block, &list, source, NOW, &rows, false);
    assert_eq!(quotes.len(), 1);
    assert_eq!(quotes[0].percent, Some(6.));
    assert!(
        cache
            .read(&block, &list, source, NOW + 1, &[], false)
            .1
            .is_empty()
    );

    // The expanded list must be able to read past the small live-pick budget.
    let mut rows = Vec::new();
    for i in 0..75 {
        let symbol = format!("ROW{i}");
        list.add(super::super::screener::instrument(source, &symbol), None)
            .unwrap();
        let mut data = Metrics::calculate(&workspace_candles(), 6).unwrap();
        data.change = Some(i as f64 + 1.);
        rows.push(Row {
            stock: Candidate {
                ticker: symbol,
                name: String::new(),
                cap: Cap::Unknown,
            },
            data,
            extended: Default::default(),
        });
    }
    let (_, summary) = cache.read(&block, &list, source, NOW + 2, &rows, false);
    assert_eq!(summary.len(), MAX_PICKS);
    let (_, all) = cache.read(&block, &list, source, NOW + 2, &rows, true);
    assert_eq!(all.len(), 75);
    assert_eq!(all.last().unwrap().instrument.symbol, "ROW0");
    assert!(all.iter().all(|q| q.as_of == Some(NOW + 2) && q.delayed));

    // Returning to a strip with no such block should let the entire
    // resolved ranking go, even while the same watchlist stays configured.
    block.expanded_only = true;
    let held = Arc::downgrade(&all);
    drop(all);
    cache.retain(std::slice::from_ref(&block), Default::default());
    assert!(
        held.upgrade().is_none(),
        "the closed tray retained a full ranking"
    );

    fn workspace_candles() -> Vec<local_charts_market_core::Kline> {
        (0..20)
            .map(|n| candle(NOW - (20 - n) * DAY_MS, 10. + n as f64))
            .collect()
    }
}

#[test]
fn marking_read_is_atomic_and_does_not_swallow_a_new_alert_or_change_window_focus() {
    let mut w = workspace();
    let host = Arc::new(Mutex::new(AlertHost::load(&lock(&w.store), 1000)));
    w.set_status_alerts(&host);
    let fire = |id, at| lock(&host).receive_script(&lock(&w.store), id, at);
    fire(7, 2000);
    assert_eq!(w.bottom.alerts.read().unwrap().unseen, 1);
    fire(8, 3000);
    assert!(!w.bottom.alerts.mark_read(&w.store));
    assert_eq!(w.bottom.alerts.read().unwrap().unseen, 2);
    lock(&host).set_alerts_window_active(true, &lock(&w.store), 4000);
    lock(&host).set_alerts_window_active(false, &lock(&w.store), 5000);
    fire(9, 6000);
    fire(10, 7000);
    assert!(!w.bottom.alerts.mark_read(&w.store));
    assert_eq!(w.bottom.alerts.read().unwrap().unseen, 2);
    assert!(w.bottom.alerts.mark_read(&w.store));
    assert_eq!(w.bottom.alerts.read().unwrap().unseen, 0);
    assert!(!lock(&host).unseen().window_is_active());
}

#[test]
fn privacy_defaults_closed_if_the_store_cannot_be_read() {
    let mut w = workspace();
    let ctx = egui::Context::default();
    let mut data = Snapshot {
        now: NOW,
        ..Default::default()
    };
    let held = w.store.clone();
    let _guard = lock(&held);
    w.fill_bar(&ctx, &Bar::default(), None, &mut data);
    assert!(data.private);
}

#[test]
fn the_bar_uses_confirmed_ibkr_results_and_counts_only_open_rows_of_one_standing() {
    use crate::host::account::AccountHost;
    use crate::model::{bottom_bar::Preset, portfolio::format::MASK};
    use crate::trading::ibkr::{
        event::{OrderNews, PositionNews, Results},
        port::{AccountReader, Interest},
        snapshot::{Figures, Order, Position, Presence, Snapshot as Book, State, Status},
        standing::{AccountId, Standing},
    };

    struct Reader(Arc<Book>, Arc<Mutex<Interest>>);
    impl AccountReader for Reader {
        fn set_on(&self, _: bool) {}
        fn snapshot(&self) -> Arc<Book> {
            self.0.clone()
        }
        fn set_interest(&self, interest: Interest) {
            *lock(&self.1) = interest;
        }
        fn look_again(&self) {}
        fn follow(&self) {}
    }
    let paper = AccountId::new("example-paper");
    let live = AccountId::new("example-live");
    let position = |account: &AccountId, quantity| {
        let mut position = Position::new(PositionNews {
            account: account.clone(),
            quantity,
            ..Default::default()
        });
        position.news.contract.symbol = "ALDR".into();
        position.news.contract.id.currency = "CAD".into();
        position.results = Some(Results {
            quantity: Some(quantity),
            daily: Some(1.25),
            ..Default::default()
        });
        position.results_ms = Some(NOW);
        position
    };
    let order = |account: &AccountId, status| Order {
        news: OrderNews {
            account: account.clone(),
            status,
            ..Default::default()
        },
        filled: 0.,
        in_doubt: false,
        heard_ms: NOW,
        origin: Default::default(),
    };
    let figures = |daily| Figures {
        account: [(("NetLiquidation".into(), "CAD".into()), "100".into())].into(),
        results: Some(Results {
            daily: Some(daily),
            ..Default::default()
        }),
        results_ms: Some(NOW),
        ..Default::default()
    };
    let book = Book {
        presence: Presence::Found,
        state: State::Ready,
        confirmed_ms: Some(NOW),
        accounts: vec![paper.clone(), live.clone()],
        positions: Arc::new(vec![
            position(&paper, -0.25),
            position(&paper, 0.),
            position(&live, 5.),
        ]),
        orders: Arc::new(vec![
            order(&paper, Status::Working),
            order(&paper, Status::Filled),
            order(&live, Status::Working),
        ]),
        figures: Arc::new([(paper.clone(), figures(4.5)), (live.clone(), figures(-8.))].into()),
        ..Default::default()
    };
    let interest = Arc::new(Mutex::new(Interest::default()));
    let mut w = workspace();
    let host = AccountHost::new(
        w.store.clone(),
        Box::new(Reader(Arc::new(book), interest.clone())),
        crate::service::notify::counting::counter().0,
    );
    w.set_account_host(&host);
    let ctx = egui::Context::default();
    let read = |workspace: &mut ChartWorkspace, bar: &Bar| {
        let mut data = Snapshot {
            now: NOW,
            ..Default::default()
        };
        workspace.fill_bar(&ctx, bar, None, &mut data);
        workspace.bottom.ui.tray.shown = bar
            .blocks
            .iter()
            .filter(|b| b.shown(false))
            .map(|b| b.id)
            .collect();
        workspace.update_bar_demand(&ctx, bar, &data);
        data.account
    };

    assert!(read(&mut w, &Bar::default()).is_none());
    host.confirm(&paper, Standing::Paper);
    host.confirm(&live, Standing::Live);
    // Profit is enabled without Positions in the default bar.
    let shown = read(&mut w, &Bar::default()).expect("confirmed IBKR account");
    assert!(shown.paper);
    assert_eq!(shown.profit.as_deref(), Some("+4.50 CAD"));
    assert_eq!(shown.direction, 1);
    let mut actions = Vec::new();
    w.status_action(shown.destination().1, &mut actions, &ctx);
    assert!(matches!(
        actions.as_slice(),
        [WorkspaceAction::OpenAccount(
            crate::ui::account::Page::Positions
        )]
    ));
    assert!(lock(&interest).showing);
    assert!(lock(&interest).positions.is_none());

    let trading = Bar::preset(Preset::Trading);
    let shown = read(&mut w, &trading).unwrap();
    assert_eq!((shown.positions, shown.orders), (Some(1), Some(1)));
    assert!(shown.rows.is_empty());
    let open = |w: &mut ChartWorkspace| {
        let mut data = Snapshot {
            now: NOW,
            ..Default::default()
        };
        data.tray.open = true;
        w.fill_bar(&ctx, &trading, None, &mut data);
        data.account.unwrap()
    };
    let shown = open(&mut w);
    assert_eq!(shown.rows.len(), 1);
    let row = &shown.rows[0];
    assert_eq!(row.symbol, "ALDR");
    assert_eq!(row.quantity, "-0.25");
    assert_eq!(row.day, Some(("+1.25 CAD".into(), 1)));
    assert!(row.last.is_none());
    assert!(lock(&interest).positions.is_none());
    assert!(!w.quote_coordinator.has_subscriptions());

    lock(&w.store).set_setting(PRIVACY_KEY, &true).unwrap();
    let hidden = read(&mut w, &trading).unwrap();
    assert_eq!(hidden.profit.as_deref(), Some(MASK));
    assert_eq!(hidden.direction, 0);
    assert!(hidden.masked_orders && hidden.positions.is_none() && hidden.orders.is_none());
    assert!(open(&mut w).rows.is_empty());
    let mut tray_only = trading.clone();
    for b in &mut tray_only.blocks {
        b.expanded_only = true;
    }
    assert!(read(&mut w, &tray_only).is_none());
    assert!(!lock(&interest).showing);
    host.set_choices(crate::host::account::Choices {
        is_on: false,
        ..host.choices()
    });
    assert!(read(&mut w, &trading).is_none());
}

#[test]
#[ignore = "measure complete status panel and hidden path on an optimized build"]
fn bottom_bar_panel_cost() {
    let mut w = workspace();
    let mut screen = Screen::new(egui::vec2(1600., 640.));
    let mut bar = Bar::default();
    let q = bar.get_mut(4).unwrap();
    for ticker in ["LYNX", "MESA"] {
        let i = InstrumentId::new(DataSource::Yahoo, ticker);
        q.toggle_quote(i.clone());
        w.quote_book.apply(std::collections::HashMap::from([(
            i.key(),
            WatchlistQuote {
                timestamp_ms: Some(crate::clock::now_ms() - 1_000),
                ..price()
            },
        )]));
    }
    for hidden in [false, true] {
        bar.hidden = hidden;
        let mut settings = Settings::default();
        settings.library.shared = bar.clone();
        lock(&w.store)
            .set_setting(crate::model::bottom_bar::KEY, &settings.library)
            .unwrap();
        let mut samples = Vec::new();
        for frame in 0..4100 {
            screen.run(vec![], |ui| {
                let mut actions = Vec::new();
                let t = std::time::Instant::now();
                w.show_chart_status(ui, &mut actions);
                if frame >= 100 {
                    samples.push(t.elapsed().as_nanos() as u64);
                }
                assert!(actions.is_empty());
            });
        }
        samples.sort_unstable();
        let n = samples.len();
        eprintln!(
            "hidden={hidden} {n} panel frames, mean {:.2} µs, median {} µs, p95 {} µs, p99 {} µs",
            samples.iter().sum::<u64>() as f64 / n as f64 / 1000.,
            samples[n / 2] / 1000,
            samples[n * 95 / 100] / 1000,
            samples[n * 99 / 100] / 1000
        );
        assert_eq!(w.quote_coordinator.has_subscriptions(), !hidden);
    }
}
