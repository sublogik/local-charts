use super::*;
use crate::model::{
    alert::{AlertCondition, AlertPersistenceSnapshot, AlertRuntimeOwner, AlertState, PriceUnit},
    chart::ib_desk::{self, CandlePreset},
    watchlist::quote::{Freshness, WatchlistQuote},
};
use crate::service::watchlist_quotes::WatchlistQuoteCoordinator;
use crate::ui::{
    alert::center::Destination,
    render_tests::{Clicker, Screen},
    theme,
    workspace::quick_access::Tool,
};
use crate::workspace::{Chart, ChartColumn, test_support::empty_workspace};
use local_charts_market_core::{DataSource, Kline, Timeframe, lock::lock};

fn synthetic_chart(id: u64, symbol: &str, last: f64, now: i64) -> Chart {
    let tf = Timeframe::MINUTE_1;
    let mut saved = ib_desk::stock_chart(
        id,
        DataSource::Binance,
        symbol,
        tf,
        80,
        CandlePreset::Classic,
    );
    saved.pine_instances.clear();
    saved.indicators = Default::default();
    saved.indicators.show_volume = false;
    saved.appearance = Default::default();
    let mut chart = Chart::from_session(saved, tf);
    let mut bars = Vec::new();
    for i in 0..80 {
        let time = now - (80 - i) * 60_000;
        let price = |n: i64| {
            let t = (n - 80) as f64;
            last + t * 0.05 + (t * (0.25 + id as f64 * 0.06)).sin() * 0.6 + (t * 2.5).sin() * 0.15
        };
        let (open, close) = (price(i), price(i + 1));
        bars.push(Kline {
            open_time: time,
            close_time: time + 59_999,
            open,
            close,
            high: open.max(close) + 0.12,
            low: open.min(close) - 0.14,
            volume: 200.,
        });
    }
    chart.candles = bars.into();
    chart.loading = false;
    chart
}

fn workspace(count: usize) -> ChartWorkspace {
    let mut tab = empty_workspace(13);
    tab.quote_coordinator = WatchlistQuoteCoordinator::offline(tab.quote_book.clone());
    let now = now_ms();
    let tf = Timeframe::MINUTE_1;
    tab.shared_timeframe = tf;
    tab.charts.push(synthetic_chart(2, "ALDRUSDT", 128.03, now));
    tab.solo_chart = true;
    tab.focused = Some(2);

    let mut snapshot = AlertPersistenceSnapshot::default();
    snapshot.health.owner = AlertRuntimeOwner::App;
    snapshot.health.heartbeat_ms = Some(now);
    let mut quotes = std::collections::HashMap::new();
    for i in 0..count {
        let (symbol, last, target, state) = match i {
            0 => ("ALDR".to_owned(), 128.03, 128.40, AlertState::Active),
            1 => ("SYLO".to_owned(), 82.94, 83.20, AlertState::Active),
            2 => ("LYNX".to_owned(), 35.83, 36.50, AlertState::Paused),
            3 => ("BRCH".to_owned(), 123.65, 123.50, AlertState::Triggered),
            _ => (format!("TEST{i}"), 28., 27., AlertState::Paused),
        };
        let asset = ChartWorkspace::alert_asset_for(&format!("{symbol}USDT"), DataSource::Binance);
        if i == 0 {
            snapshot.health.live_trades.insert(asset.key(), now);
        } else if i < 4 {
            tab.charts.push(synthetic_chart(
                i as u64 + 2,
                &asset.instrument.symbol,
                last,
                now,
            ));
        }
        quotes.insert(
            asset.key(),
            WatchlistQuote {
                last: Some(last),
                timestamp_ms: Some(now),
                freshness: Freshness::Live,
                ..Default::default()
            },
        );
        let condition = if i < 3 {
            AlertCondition::CrossesAbove { target }
        } else {
            AlertCondition::CrossesBelow { target }
        };
        let mut alert = PriceAlert::new(asset, condition, now - 60_000 - i as i64);
        alert.id = i as u64 + 10;
        alert.previous_value = Some(last);
        alert.previous_at_ms = Some(now);
        alert.state = state;
        snapshot.alerts.push(alert);
    }
    tab.columns.push(ChartColumn::new(
        7,
        tab.charts.iter().map(|c| c.id).collect(),
    ));
    tab.quote_book.apply(quotes);
    let (host, scripts) = {
        let store = lock(&tab.store);
        store
            .save_alert_snapshot_and_acknowledge(&snapshot, &[])
            .unwrap();
        (
            AlertHost::load(&store, now),
            PineSubscriptionHost::load(&store),
        )
    };
    tab.share_price_alerts(host.chart_rules());
    tab.set_alert_dock_sources(&Arc::new(Mutex::new(host)), &Arc::new(Mutex::new(scripts)));
    tab.launch_tool(Tool::Alerts, &mut Vec::new());
    tab
}

#[test]
fn the_empty_dock_opens_real_creators_and_history_without_creating_anything() {
    let mut tab = workspace(0);
    let mut screen = Clicker::new(egui::vec2(800., 300.));
    let mut actions = Vec::new();
    let mut draw = |ui: &mut egui::Ui| tab.show_alert_dock(ui, &mut actions);
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    assert!(screen.words().iter().any(|s| s == "No alerts yet"));
    screen.click_text("History", &mut draw);
    screen.click_text("Create Script Alert", &mut draw);
    screen.click_text("Create Alert", &mut draw);
    assert_eq!(
        actions,
        [
            WorkspaceAction::ShowAlertCenter(Destination::History),
            WorkspaceAction::ShowAlertCenter(Destination::CreateScript)
        ]
    );
    assert!(!tab.quote_coordinator.has_subscriptions());
    screen.frame(vec![], &mut |ui| {
        tab.show_alert_editor(ui.ctx());
    });
    let draft = &tab.alerts.editor().unwrap().draft;
    assert!(draft.is_new());
    assert_eq!(draft.asset().instrument.symbol, "ALDRUSDT");
    assert!(tab.context.alerts.is_empty());
}

#[test]
fn replay_blocks_new_chart_alerts_but_leaves_history_available() {
    let mut tab = workspace(0);
    let bars: Vec<_> = tab.charts[0]
        .candles
        .iter()
        .map(|bar| bar.open_time)
        .collect();
    tab.replay.start(bars[10], "ALDRUSDT", bars, None);
    let mut screen = Clicker::new(egui::vec2(740., 340.));
    let mut actions = Vec::new();
    let mut draw = |ui: &mut egui::Ui| tab.show_alert_dock(ui, &mut actions);
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    assert!(
        screen
            .words()
            .iter()
            .any(|s| s == "Alerts are not available during replay.")
    );
    screen.click_text("Create Alert", &mut draw);
    screen.click("Create Alert", &mut draw);
    screen.click_text("History", &mut draw);
    assert!(!tab.alerts.has_draft());
    assert_eq!(
        actions,
        [WorkspaceAction::ShowAlertCenter(Destination::History)]
    );
    assert!(!tab.quote_coordinator.has_subscriptions());
}

#[test]
fn both_creators_work_in_the_small_panel_in_every_language() {
    use crate::i18n::{Locale, with_locale};
    for language in Locale::all() {
        with_locale(language, || {
            let mut tab = workspace(0);
            // A docked panel shares the height of a small window with the chart controls.
            let mut screen = Clicker::new(egui::vec2(500., 200.));
            let mut actions = Vec::new();
            let mut draw = |ui: &mut egui::Ui| tab.show_alert_dock(ui, &mut actions);
            for _ in 0..3 {
                screen.frame(vec![], &mut draw);
            }
            screen.save(&format!("alerts-small-empty-{}", language.tag()), &mut draw);
            screen.click_text(tr!("Create Script Alert"), &mut draw);
            screen.click_text(tr!("Create Alert"), &mut draw);
            assert_eq!(
                actions,
                [WorkspaceAction::ShowAlertCenter(Destination::CreateScript)],
                "{}",
                language.tag()
            );
            assert_eq!(
                tab.alerts.take_request().unwrap().asset.instrument.symbol,
                "ALDRUSDT"
            );
        });
    }
}

#[test]
fn filter_then_edit_the_saved_rule_and_close_without_subscribing() {
    let mut tab = workspace(25);
    let mut screen = Clicker::new(egui::vec2(960., 300.));
    let mut actions = Vec::new();
    let mut draw = |ui: &mut egui::Ui| tab.show_alert_dock(ui, &mut actions);
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    let words = screen.words();
    assert!(words.iter().any(|w| w == "ALDR"));
    assert!(!words.iter().any(|w| w == "TEST24"));
    screen.click("Manage alerts", &mut draw);
    screen.click("Search asset or name", &mut draw);
    screen.click_text("All", &mut draw);
    assert!(screen.popup_open());
    screen.save("alerts-filter", &mut draw);
    screen.click_top_text("Paused", &mut draw);
    assert!(!screen.words().iter().any(|w| w == "ALDR"));
    screen.click_text("LYNX", &mut draw);
    screen.click("Close", &mut draw);
    assert!(!tab.alert_dock.is_open());
    assert_eq!(
        actions,
        [
            WorkspaceAction::ShowAlertCenter(Destination::All),
            WorkspaceAction::ShowAlertCenter(Destination::Search)
        ]
    );
    let draft = &tab.alerts.editor().unwrap().draft;
    assert_eq!(draft.existing().unwrap().id, 12);
    assert_eq!(draft.asset().instrument.symbol, "LYNXUSDT");
    assert!(!tab.quote_coordinator.has_subscriptions());
}

#[test]
fn arrow_keys_follow_rules_past_the_visible_rows_and_enter_opens_that_editor() {
    use egui::{Event, Key, Modifiers, accesskit};
    let mut screen = Screen::new(egui::vec2(740., 230.));
    screen.ctx.enable_accesskit();
    let mut tab = workspace(12);
    let mut actions = Vec::new();
    let mut frame = |events| {
        screen.run(events, |ui| {
            tab.handle_keyboard(ui);
            tab.show_alert_dock(ui, &mut actions);
        })
    };
    for _ in 0..3 {
        frame(vec![]);
    }
    // Focus the first real row without a mouse click, which would start an edit.
    let output = frame(vec![]);
    let tree = output.platform_output.accesskit_update.unwrap();
    let first = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label().is_some_and(|name| name.starts_with("ALDR · ")))
        .unwrap()
        .0;
    frame(vec![Event::AccessKitActionRequest(
        accesskit::ActionRequest {
            action: accesskit::Action::Focus,
            target_tree: accesskit::TreeId::ROOT,
            target_node: first,
            data: None,
        },
    )]);
    for key in [
        Key::ArrowDown,
        Key::ArrowDown,
        Key::ArrowDown,
        Key::ArrowDown,
        Key::ArrowDown,
        Key::ArrowUp,
        Key::Enter,
    ] {
        for pressed in [true, false] {
            frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
        }
        frame(vec![]);
    }
    assert!(
        actions.is_empty(),
        "row navigation must stay in the list: {actions:?}"
    );
    let draft = &tab
        .alerts
        .editor()
        .expect("Enter edits the focused rule")
        .draft;
    assert_eq!(draft.existing().unwrap().id, 14);
    assert_eq!(draft.asset().instrument.symbol, "TEST4USDT");
}

#[test]
fn search_in_the_narrow_translated_menu_reaches_the_existing_manager() {
    use crate::i18n::{Locale, with_locale};
    with_locale(Locale::from_tag("ru").unwrap(), || {
        let mut tab = workspace(4);
        let mut actions = Vec::new();
        let mut screen = Clicker::new(egui::vec2(500., 300.));
        let mut draw = |ui: &mut egui::Ui| tab.show_alert_dock(ui, &mut actions);
        for _ in 0..3 {
            screen.frame(vec![], &mut draw);
        }
        screen.click(tr!("All"), &mut draw);
        assert!(screen.popup_open());
        screen.save("alerts-compact-search-ru", &mut draw);
        screen.click_top_text(tr!("Search asset or name"), &mut draw);
        assert!(!screen.popup_open());
        assert_eq!(
            actions,
            [WorkspaceAction::ShowAlertCenter(Destination::Search)]
        );
    });
}

fn draw_with_chart(
    ui: &mut egui::Ui,
    tab: &mut ChartWorkspace,
    paper: &mut crate::host::paper::PaperHost,
    actions: &mut Vec<WorkspaceAction>,
) {
    theme::sync(ui.ctx());
    let window = ui.max_rect();
    tab.show_alert_dock(ui, actions);
    egui::CentralPanel::default()
        .frame(frame::chrome())
        .show(ui, |ui| {
            tab.render_grid(ui, paper, window);
        });
}

#[test]
fn a_filtered_list_follows_the_shared_panel_controls_back_to_its_chart() {
    let mut tab = workspace(4);
    let mut screen = Clicker::new(egui::vec2(980., 740.));
    egui_extras::install_image_loaders(&screen.context());
    let mut actions = Vec::new();
    let mut paper = crate::host::paper::PaperHost::load(tab.store.clone());
    let mut detached: Option<dock::State> = None;
    let is_detached = std::cell::Cell::new(false);
    let is_dock_open = std::cell::Cell::new(true);
    let mut draw = |ui: &mut egui::Ui| {
        if let Some(state) = detached.as_mut() {
            theme::sync(ui.ctx());
            let sources = tab.alert_dock.sources.as_ref().unwrap();
            let outcome = frame::window(ui, egui::Id::unique("alerts-detached"), |ui| {
                show_detached_alert_dock(
                    ui,
                    state,
                    &sources.prices,
                    &sources.scripts,
                    &tab.store,
                    &tab.quote_book,
                    tab.alerts.fx_rates(),
                    Some(&tab),
                )
            });
            let (action, dock_back) = match outcome {
                frame::WindowOutcome::Shown(action) => (action, false),
                frame::WindowOutcome::Dock(action) => (action, true),
            };
            match action {
                Some(Action::Close) => detached = None,
                Some(Action::Create) => tab.open_alert_creator(),
                Some(Action::Edit(id)) => {
                    if let Some(alert) = tab.context.alerts.iter().find(|a| a.id == id).cloned() {
                        tab.edit_price_alert(&alert);
                    }
                }
                Some(Action::Open(target)) => {
                    actions.push(WorkspaceAction::ShowAlertCenter(target))
                }
                None => {}
            }
            if dock_back && let Some(state) = detached.take() {
                tab.dock_alerts(state);
            }
            is_detached.set(detached.is_some());
            is_dock_open.set(tab.alert_dock.is_open());
            return;
        }
        draw_with_chart(ui, &mut tab, &mut paper, &mut actions);
        for panel in tab.take_detached_panels() {
            if let crate::workspace::DetachedPanel::Alerts(state) = panel {
                detached = Some(*state);
            }
        }
        is_detached.set(detached.is_some());
        is_dock_open.set(tab.alert_dock.is_open());
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    screen.click_text("All", &mut draw);
    screen.click_top_text("Paused", &mut draw);
    for placement in ["Show over chart", "Open in a window", "Dock in sidebar"] {
        screen.click(placement, &mut draw);
        screen.frame(vec![], &mut draw);
        let words = screen.words();
        assert!(
            words.iter().any(|word| word == "LYNX"),
            "{placement}: {words:?}"
        );
        assert!(
            !words.iter().any(|word| word == "ALDR"),
            "{placement}: {words:?}"
        );
        if placement == "Show over chart" {
            screen.save("alerts-dock-overlay", &mut draw);
        }
        if placement == "Open in a window" {
            assert!(!is_dock_open.get(), "detaching clears the sidebar state");
            assert!(is_detached.get());
            screen.save("alerts-dock-window", &mut draw);
            screen.click_text("History", &mut draw);
            screen.click_text("LYNX", &mut draw);
        }
    }
    assert!(detached.is_none());
    assert_eq!(
        actions,
        [WorkspaceAction::ShowAlertCenter(Destination::History)]
    );
    assert_eq!(
        tab.alerts.editor().unwrap().draft.existing().unwrap().id,
        12
    );
    assert!(!tab.quote_coordinator.has_subscriptions());
    let mut editor = |ui: &mut egui::Ui| {
        draw_with_chart(ui, &mut tab, &mut paper, &mut actions);
        actions.extend(tab.show_alert_editor(ui.ctx()));
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut editor);
    }
    screen.save("alerts-dock-open-editor", &mut editor);
    // The target field takes the first Escape. The next dismisses the sheet.
    assert!(screen.context().text_edit_focused());
    screen.press_key(egui::Key::Escape, &mut editor);
    assert!(!screen.context().text_edit_focused());
    assert!(screen.words().iter().any(|word| word == "Edit Price Alert"));
    screen.press_key(egui::Key::Escape, &mut editor);
    assert!(!tab.alerts.has_draft());
    assert!(!tab.quote_coordinator.has_subscriptions());
    assert!(tab.alert_dock.is_open());
    assert_eq!(actions.len(), 1);
}

#[test]
fn another_panel_click_cannot_discard_a_price_draft() {
    let mut tab = workspace(4);
    let mut screen = Clicker::new(egui::vec2(500., 300.));
    // A detached panel still receives clicks while the chart has an editor.
    let mut draw = |ui: &mut egui::Ui| tab.show_alert_dock(ui, &mut Vec::new());
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    screen.click("All", &mut draw);
    assert!(screen.popup_open());
    screen.save("alerts-compact-filter", &mut draw);
    screen.click_top_text("Paused", &mut draw);
    screen.click_text("LYNX", &mut draw);
    screen.click("Paused", &mut draw);
    screen.click_top_text("Live", &mut draw);
    screen.click_text("ALDR", &mut draw);
    screen.click("Create Alert", &mut draw);
    assert_eq!(
        tab.alerts.editor().unwrap().draft.existing().unwrap().id,
        12
    );
    assert!(tab.alerts.take_request().is_none());
}

#[test]
fn a_saved_script_opens_the_manager_editor_with_its_own_id() {
    use crate::model::alert::pine::{PineAlertSnapshot, PineAlertSubscription};
    let mut tab = workspace(1);
    let script = PineAlertSubscription {
        id: 10, // Same number as the price alert.
        workspace_id: None,
        chart_id: 0,
        instance_id: None,
        script_id: None,
        script_name: "Signal".into(),
        source: String::new(),
        inputs: Default::default(),
        symbol_key: "BINANCE:ALDRUSDT".into(),
        timeframe: "1m".into(),
        source_hash: String::new(),
        note: String::new(),
        state: Default::default(),
        created_at_ms: now_ms(),
        webhook_endpoint_ids: vec![],
        snapshot: Some(PineAlertSnapshot {
            name: "Crossing".into(),
            revision: 1,
            ..Default::default()
        }),
    };
    let store = tab.store.clone();
    let mut screen = Clicker::new(egui::vec2(800., 300.));
    let mut actions = Vec::new();
    let mut draw = |ui: &mut egui::Ui| tab.show_alert_dock(ui, &mut actions);
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    assert!(!screen.words().iter().any(|s| s == "Crossing"));
    lock(&store).replace_pine_subscriptions(&[script]).unwrap();
    screen.frame(vec![], &mut draw);
    screen.click_text("Crossing", &mut draw);
    lock(&store).replace_pine_subscriptions(&[]).unwrap();
    screen.frame(vec![], &mut draw);
    assert!(!screen.words().iter().any(|s| s == "Crossing"));
    assert_eq!(
        actions,
        [WorkspaceAction::ShowAlertCenter(Destination::EditScript(
            10
        ))]
    );
    assert!(tab.alerts.editor().is_none());
    assert!(!tab.quote_coordinator.has_subscriptions());
}

#[test]
fn a_visible_rule_stops_reporting_live_as_soon_as_this_device_stops_watching() {
    let tab = workspace(1);
    let mut screen = Screen::new(egui::vec2(420., 300.));
    screen.run(vec![], |_| {});
    let source = tab.alert_dock.sources.as_ref().unwrap();
    let now = now_ms();
    let mut state = dock::State::default();
    let mut status = || {
        let list = source.read(&screen.ctx, &tab.store, now).unwrap().unwrap();
        let output = screen.run(vec![], |ui| {
            let input = dock::Input {
                list: Ok(Some(&list)),
                unavailable: None,
                candles: &[],
                now,
            };
            dock::show(ui, &mut state, input, |_, _| None);
        });
        Screen::words(&output)
    };
    assert!(status().iter().any(|s| s == "Live"));
    lock(&tab.store)
        .set_alert_local("10", false, "fixture")
        .unwrap();
    assert!(status().iter().any(|s| s == "Not watching here"));
    lock(&tab.store)
        .set_alert_local("10", true, "fixture")
        .unwrap();
    assert!(status().iter().any(|s| s == "Live"));
    lock(&source.prices).update_health(Default::default());
    assert!(status().iter().any(|s| s == "Not watching"));
}

#[test]
fn a_hidden_panel_drops_its_list_and_wakes_on_the_new_snapshot() {
    let mut tab = workspace(4);
    let mut screen = Screen::new(egui::vec2(900., 450.));
    let source = tab.alert_dock.sources.as_ref().unwrap().prices.clone();
    let key = Arc::as_ptr(&source) as usize;
    let mut draw = |ui: &mut egui::Ui| tab.show_alert_dock(ui, &mut Vec::new());
    for _ in 0..3 {
        screen.run(vec![], &mut draw);
    }
    let weak = screen
        .ctx
        .memory_mut(|m| Arc::downgrade(&m.caches.cache::<Published>().get(&key).unwrap().list));
    for _ in 0..2 {
        screen.run(vec![], |_| {});
    }
    assert!(weak.upgrade().is_none());
    lock(&source).report_error("unreadable".into());
    let output = screen.run(vec![], &mut draw);
    let words = Screen::words(&output);
    assert!(words.iter().any(|s| s.contains("unreadable")));
    assert!(!words.iter().any(|s| s == "No alerts yet" || s == "ALDR"));
    assert!(!tab.quote_coordinator.has_subscriptions());
}

#[test]
fn redraws_read_quotes_only_for_visible_rows_and_never_for_a_closed_dock() {
    let mut tab = workspace(100);
    let mut screen = Screen::new(egui::vec2(420., 300.));
    // Let egui apply the offscreen renderer’s scale before measuring the viewport.
    screen.run(vec![], |_| {});
    let now = now_ms();
    let source = tab.alert_dock.sources.as_ref().unwrap();
    let list = source.read(&screen.ctx, &tab.store, now).unwrap().unwrap();
    for (width, expect_today) in [(420., true), (280., false)] {
        screen.size.x = width;
        let mut visible = std::collections::HashSet::new();
        screen.run(vec![], |ui| {
            let input = dock::Input {
                list: Ok(Some(&list)),
                unavailable: None,
                candles: &[],
                now,
            };
            dock::show(
                ui,
                tab.alert_dock.panel.as_mut().unwrap(),
                input,
                |alert, show_today| {
                    assert_eq!(show_today, expect_today, "candle sampling at width {width}");
                    visible.insert(alert.id);
                    None
                },
            );
        });
        assert!(visible.contains(&10));
        assert!(!visible.contains(&109), "quoted rows: {visible:?}");
        assert!(visible.len() < tab.context.alerts.len());
    }
    tab.alert_dock.toggle();
    let output = screen.run(vec![], |ui| tab.show_alert_dock(ui, &mut Vec::new()));
    assert!(Screen::words(&output).is_empty());
    assert!(!tab.quote_coordinator.has_subscriptions());
}

#[test]
fn last_and_trail_require_current_matching_data() {
    use crate::model::alert::AlertCurrency;
    use local_charts_market_core::market::session::SessionMode;
    let tab = workspace(1);
    let mut alert = tab.context.alerts[0].clone();
    // Five completed one-minute bars today, with yesterday's session before
    // them and two candles after the last trade already on the chart.
    let midnight = 1_700_006_400_000;
    let now = midnight + 5 * 60_000;
    let chart = synthetic_chart(2, "ALDRUSDT", 128.03, now + 2 * 60_000);
    let trade = WatchlistQuote {
        last: Some(128.03),
        timestamp_ms: Some(now),
        freshness: Freshness::Live,
        ..Default::default()
    };
    let publish = |trade| tab.quote_book.apply([(alert.asset.key(), trade)].into());
    publish(trade.clone());
    let charts = &[chart];
    let read = |alert: &PriceAlert, now| {
        quote(
            &tab.quote_book,
            tab.alerts.fx_rates(),
            alert,
            now,
            charts,
            tab.shared_timeframe,
        )
    };
    let reported = read(&alert, now).unwrap();
    assert_eq!(reported.last, 128.03);
    let mut expected = charts[0]
        .candles
        .iter()
        .filter(|bar| (midnight..now).contains(&bar.open_time))
        .map(|bar| bar.close)
        .collect::<Vec<_>>();
    assert_eq!(expected.len(), 5);
    expected.push(128.03);
    assert_eq!(reported.trail, expected);
    assert!(read(&alert, now + 86_400_000).is_none());
    assert!(read(&alert, now - 1).is_none());
    publish(WatchlistQuote {
        delayed: true,
        ..trade.clone()
    });
    assert!(read(&alert, now).is_none());
    publish(trade);
    alert.watch.session = Some(SessionMode::Extended);
    assert!(read(&alert, now).unwrap().trail.is_empty());
    alert.watch.session = None;
    alert.unit = PriceUnit::Converted(AlertCurrency::Eur);
    assert!(read(&alert, now).is_none());
    let converted = quote(
        &tab.quote_book,
        &[(AlertCurrency::Eur, 0.8)].into(),
        &alert,
        now,
        charts,
        tab.shared_timeframe,
    )
    .unwrap();
    assert_eq!(converted.last, 128.03 * 0.8);
    assert!(converted.trail.is_empty());
    alert.unit = PriceUnit::Quote;
    alert.watch.list = Some(1);
    assert!(read(&alert, now).is_none());
    alert.watch.list = None;
    alert.watch.measure = Measure::Volume;
    assert!(read(&alert, now).is_none());
}

#[test]
#[ignore = "Writes synthetic alert panel screenshots to DEGENVIEW_GALLERY_DIR"]
fn gallery_alert_dock() {
    if crate::ui::render_tests::gallery_dir().is_none() {
        return;
    }
    for (mode, name) in [
        (theme::AppTheme::Light, "light"),
        (theme::AppTheme::Dark, "dark"),
    ] {
        for (w, h, scale, n, locale) in [
            (1520., 300., 1., 4, "en"),
            (1520., 860., 1., 10, "en"),
            (1280., 720., 1.5, 0, "en"),
            (500., 200., 1., 0, "de"),
            (960., 620., 1., 0, "en"),
            (530., 220., 1., 8, "en"),
            (530., 300., 1.5, 0, "en"),
            (960., 480., 2., 10, "en"),
            (530., 300., 1., 0, "en-XA"),
            (530., 300., 1., 4, "ru"),
            (500., 300., 1., 4, "ru"),
            (500., 220., 1., 0, "de"),
            (960., 400., 1.5, 4, "en-XA"),
        ] {
            let language = if locale == "en-XA" {
                crate::i18n::Locale::PSEUDO
            } else {
                crate::i18n::Locale::from_tag(locale).unwrap()
            };
            crate::i18n::with_locale(language, || {
                let mut screen = Screen::new(egui::vec2(w, h));
                egui_extras::install_image_loaders(&screen.ctx);
                screen.run(vec![], |_| {});
                screen.ctx.set_pixels_per_point(scale);
                screen.run(vec![], |_| {});
                theme::apply(&screen.ctx, mode);
                let mut tab = workspace(n);
                let mut paper = crate::host::paper::PaperHost::load(tab.store.clone());
                let mut draw = |ui: &mut egui::Ui| {
                    draw_with_chart(ui, &mut tab, &mut paper, &mut Vec::new());
                };
                for _ in 0..3 {
                    screen.run(vec![], &mut draw);
                }
                let output = screen.run(vec![], &mut draw);
                let title = format!("alerts-{name}-{w}x{h}-{n}-{locale}");
                screen.save(&title, output);
            });
        }
    }
}
