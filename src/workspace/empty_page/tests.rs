//! Behavioral tests for the compact New tab launcher wired into `ChartWorkspace`.

use crate::host::paper::PaperHost;
use crate::model::SavedView;
use crate::model::chart::ib_desk;
use crate::ui::chart::picker_kit::recents::{self, RecentMarket};
use crate::ui::render_tests::Clicker;
use crate::ui::workspace::quick_access::Tool;
use crate::workspace::test_support::empty_workspace;
use crate::workspace::{ChartWorkspace, ReclaimPanel, WorkspaceAction};
use eframe::egui::{self, vec2};
use local_charts_market_core::lock::lock;
use local_charts_market_core::{DataSource, Timeframe};
use std::cell::RefCell;
use std::sync::{Arc, Mutex};

fn paper_host(store: &crate::store::SharedStore) -> Arc<Mutex<PaperHost>> {
    Arc::new(Mutex::new(PaperHost::load(store.clone())))
}

#[test]
fn symbol_search_works_without_choosing_a_provider_first() {
    // Clicking Search with an empty field opens the symbol picker immediately.
    {
        let mut ws = empty_workspace(1);
        let paper = paper_host(&ws.store);
        let mut screen = Clicker::new(vec2(1100.0, 760.0));
        let mut draw = |ui: &mut egui::Ui| {
            ws.ui(ui, &paper);
        };
        for _ in 0..3 {
            screen.frame(vec![], &mut draw);
        }
        screen.click("Search", &mut draw);
        assert!(ws.symbol_picker.is_open());
        assert_eq!(ws.symbol_picker.query(), "");
    }

    // Typing a ticker or provider-prefixed symbol submits intact without choosing a feed first.
    for query in ["NVDA", "IBKR:MESH7", "000660", "BINANCE:BTCUSDT"] {
        let mut ws = empty_workspace(1);
        let paper = paper_host(&ws.store);
        let mut screen = Clicker::new(vec2(1100.0, 760.0));
        ws.empty_page.state.query = query.to_owned();
        let mut draw = |ui: &mut egui::Ui| {
            ws.ui(ui, &paper);
        };
        for _ in 0..3 {
            screen.frame(vec![], &mut draw);
        }
        screen.click("Search", &mut draw);
        assert!(ws.symbol_picker.is_open(), "picker should open for {query}");
        assert_eq!(ws.symbol_picker.query(), query);
        assert!(ws.studies.pick_desk);
    }

    // Toggling 1D vs 1m · 15m · 1W controls the resolved stock desk pane count across
    // all three New tab search paths: empty Search (AddChart), SubmitSearch, and direct typing.
    for (label, expected_panes) in [("1D", 1), ("1m · 15m · 1W", 3)] {
        // 1. Empty Search button (AddChart) -> finish_market_pick honors the selected desk layout.
        {
            let mut ws = empty_workspace(1);
            let paper = paper_host(&ws.store);
            let mut screen = Clicker::new(vec2(1100.0, 760.0));
            ws.studies.single = expected_panes != 1;
            let mut draw = |ui: &mut egui::Ui| {
                ws.ui(ui, &paper);
            };
            for _ in 0..3 {
                screen.frame(vec![], &mut draw);
            }
            screen.click_top_text(label, &mut draw);
            screen.click("Search", &mut draw);
            assert_eq!(ws.studies.single, expected_panes == 1);
            assert!(ws.symbol_picker.is_open());
            assert!(ws.studies.pick_desk);
            let ctx = screen.context();
            ws.finish_market_pick(
                &local_charts_market::venue::search::SearchResult::new(
                    DataSource::Ibkr,
                    "NVIDIA Corp",
                    "NVDA",
                ),
                false,
                &ctx,
            );
            assert_eq!(ws.charts.len(), expected_panes);
        }

        // 2. Direct typing on a blank tab -> open_typed_picker honors the selected desk layout.
        {
            let mut ws = empty_workspace(1);
            let paper = paper_host(&ws.store);
            let mut screen = Clicker::new(vec2(1100.0, 760.0));
            ws.studies.single = expected_panes != 1;
            let mut draw = |ui: &mut egui::Ui| {
                ws.ui(ui, &paper);
            };
            for _ in 0..3 {
                screen.frame(vec![], &mut draw);
            }
            screen.click_top_text(label, &mut draw);
            assert_eq!(ws.studies.single, expected_panes == 1);
            ws.open_typed_picker("NVDA", false);
            assert!(ws.studies.pick_desk);
            let ctx = screen.context();
            ws.finish_market_pick(
                &local_charts_market::venue::search::SearchResult::new(
                    DataSource::Yahoo,
                    "NVIDIA Corp",
                    "NVDA",
                ),
                false,
                &ctx,
            );
            assert_eq!(ws.charts.len(), expected_panes);
        }
    }
}

#[test]
fn saved_layouts_render_and_open_on_click() {
    let mut ws = empty_workspace(1);
    let mut chart = ib_desk::chart(1, "BTCUSDT".into(), Timeframe::MINUTE_15, 220);
    chart.source = DataSource::Binance;
    let view = SavedView {
        id: 42,
        name: "Morning Desk".into(),
        timeframe: Timeframe::MINUTE_15,
        created_at_ms: 1_700_000_000_000,
        charts: vec![chart],
        columns: Some(vec![crate::workspace::ChartColumn::new(1, vec![1])]),
        candle_count: 220,
        last_opened_at_ms: None,
        autosave: None,
        sync: Default::default(),
        panels: None,
    };
    lock(&ws.store)
        .put_layout(view)
        .expect("save view in memory store");

    let paper = paper_host(&ws.store);
    let mut screen = Clicker::new(vec2(1100.0, 760.0));
    assert!(ws.charts.is_empty());
    let mut draw = |ui: &mut egui::Ui| {
        ws.ui(ui, &paper);
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    screen.click_text("Morning Desk", &mut draw);
    screen.frame(vec![], &mut draw);
    assert_eq!(ws.charts.len(), 1);
    assert_eq!(ws.charts[0].symbol, "BTCUSDT");
    assert_eq!(ws.layout.active_view_id(), Some(42));
}

#[test]
fn every_visible_tool_shortcut_invokes_its_real_working_action() {
    let ws = RefCell::new(empty_workspace(1));
    let paper = paper_host(&ws.borrow().store);
    let actions = RefCell::new(Vec::<WorkspaceAction>::new());
    let mut screen = Clicker::new(vec2(1180.0, 780.0));
    let mut draw = |ui: &mut egui::Ui| {
        actions.borrow_mut().extend(ws.borrow_mut().ui(ui, &paper));
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }

    // Watchlists: opens sidebar, emits reclaim, and toggles cleanly back off.
    screen.click_top_text("Watchlists", &mut draw);
    assert!(ws.borrow().watchlist_pane.is_visible());
    assert!(
        ws.borrow_mut()
            .take_reclaim_panels()
            .contains(&ReclaimPanel::Watchlist { shortcut: None })
    );
    screen.click_top_text("Watchlists", &mut draw);
    assert!(!ws.borrow().watchlist_pane.is_visible());

    // Stock screener: docks Screener sidebar in place on this tab and toggles back off.
    screen.click_top_text("Stock screener", &mut draw);
    assert!(ws.borrow().screener.docked_in(1));
    screen.click_top_text("Stock screener", &mut draw);
    assert!(!ws.borrow().screener.docked_in(1));

    // News: emits ToggleNewsDock.
    actions.borrow_mut().clear();
    screen.click_top_text("News", &mut draw);
    assert!(actions.borrow().contains(&WorkspaceAction::ToggleNewsDock));

    // Alerts: opens alert dock, emits reclaim, and toggles back off.
    screen.click_top_text("Alerts", &mut draw);
    assert!(ws.borrow().alert_dock.is_open());
    assert!(
        ws.borrow_mut()
            .take_reclaim_panels()
            .contains(&ReclaimPanel::Alerts)
    );
    screen.click_top_text("Alerts", &mut draw);
    assert!(!ws.borrow().alert_dock.is_open());

    // Economic calendar: opens calendar sidebar, emits reclaim, and toggles back off.
    screen.click_top_text("Economic calendar", &mut draw);
    assert!(ws.borrow().calendar_panel.is_some());
    assert!(
        ws.borrow_mut()
            .take_reclaim_panels()
            .contains(&ReclaimPanel::Calendar {
                preserve_state: true,
            })
    );
    screen.click_top_text("Economic calendar", &mut draw);
    assert!(ws.borrow().calendar_panel.is_none());

    // Portfolio Tracker: emits OpenPortfolio.
    actions.borrow_mut().clear();
    screen.click_top_text("Portfolio Tracker", &mut draw);
    assert!(actions.borrow().contains(&WorkspaceAction::OpenPortfolio));

    // Pine Studio: emits OpenPineScripts.
    actions.borrow_mut().clear();
    screen.click_top_text("Pine Studio", &mut draw);
    assert!(actions.borrow().contains(&WorkspaceAction::OpenPineScripts));

    // Indicator templates: opens the template editor.
    screen.click_top_text("Indicator templates", &mut draw);
    assert!(ws.borrow().studies.editor.is_some());
}

#[test]
fn setup_and_settings_are_accessible_as_secondary_actions() {
    let ws = RefCell::new(empty_workspace(1));
    let paper = paper_host(&ws.borrow().store);
    let actions = RefCell::new(Vec::<WorkspaceAction>::new());
    let mut screen = Clicker::new(vec2(1180.0, 780.0));
    let mut draw = |ui: &mut egui::Ui| {
        actions.borrow_mut().extend(ws.borrow_mut().ui(ui, &paper));
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }

    // Secondary setup sits below Search, Saved layouts, and Available tools.
    let search_top = screen.rect_of("Search").top();
    let tools_top = screen.rect_of("Available tools").top();
    let settings_top = screen.rect_of("Settings").top();
    assert!(search_top < tools_top);
    assert!(tools_top < settings_top);

    actions.borrow_mut().clear();
    screen.click("Settings", &mut draw);
    assert!(actions.borrow().contains(&WorkspaceAction::OpenSettings));

    actions.borrow_mut().clear();
    screen.click("Market Data", &mut draw);
    assert!(
        actions
            .borrow()
            .contains(&WorkspaceAction::OpenStockSettings(DataSource::Yahoo))
    );

    actions.borrow_mut().clear();
    screen.click("Setup Assistant", &mut draw);
    assert!(
        actions
            .borrow()
            .contains(&WorkspaceAction::OpenSetupAssistant)
    );
}

#[test]
fn right_rail_works_seamlessly_on_the_new_tab_launcher() {
    let ws = RefCell::new(empty_workspace(1));
    let paper = paper_host(&ws.borrow().store);
    let actions = RefCell::new(Vec::<WorkspaceAction>::new());
    let mut screen = Clicker::new(vec2(1180.0, 780.0));
    let mut draw = |ui: &mut egui::Ui| {
        actions.borrow_mut().extend(ws.borrow_mut().ui(ui, &paper));
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }

    for (label, tool) in [
        ("Watchlists", Tool::Watchlist),
        ("Alerts", Tool::Alerts),
        ("Economic calendar", Tool::Calendar),
        ("Stock screener", Tool::Screener),
    ] {
        let center = screen.rightmost_rect_of(label).center();
        screen.click_at(center, &mut draw);
        assert!(ws.borrow().rail_tool_open(tool), "rail tool {label}");
    }
    actions.borrow_mut().clear();
    let center = screen.rightmost_rect_of("News").center();
    screen.click_at(center, &mut draw);
    assert!(actions.borrow().contains(&WorkspaceAction::ToggleNewsDock));
}

#[test]
fn recent_markets_open_and_clear_from_the_launcher() {
    let make_recent = || RecentMarket {
        symbol: "ETHUSDT".into(),
        full_symbol: "ETHUSDT".into(),
        source: DataSource::Binance,
        base: None,
        quote: None,
        names: Default::default(),
        etf: false,
    };

    // Clicking a recent chip opens a chart directly on the tab.
    {
        let mut ws: ChartWorkspace = empty_workspace(1);
        recents::store_recents(&lock(&ws.store), &[make_recent()]);
        let paper = paper_host(&ws.store);
        let mut screen = Clicker::new(vec2(1100.0, 760.0));
        let mut draw = |ui: &mut egui::Ui| {
            ws.ui(ui, &paper);
        };
        for _ in 0..3 {
            screen.frame(vec![], &mut draw);
        }
        screen.click_text("ETHUSDT", &mut draw);
        assert_eq!(ws.charts.len(), 1);
        assert_eq!(ws.charts[0].symbol, "ETHUSDT");
    }

    // Clicking Clear removes remembered recents.
    {
        let mut ws: ChartWorkspace = empty_workspace(1);
        recents::store_recents(&lock(&ws.store), &[make_recent()]);
        let paper = paper_host(&ws.store);
        let mut screen = Clicker::new(vec2(1100.0, 760.0));
        let mut draw = |ui: &mut egui::Ui| {
            ws.ui(ui, &paper);
        };
        for _ in 0..3 {
            screen.frame(vec![], &mut draw);
        }
        screen.click_text("Clear", &mut draw);
        screen.frame(vec![], &mut draw);
        assert!(recents::load_recents(&lock(&ws.store)).is_empty());
    }
}
