use super::*;
use crate::model::chart;
use crate::model::chart::context::{QuickOrder, Target};
use crate::model::paper::{PaperOrderSide, PaperOrderType};
use crate::model::pine::command::NewScript;
use crate::model::{Anchor, IndicatorKey, Tool};
use crate::ui::chart::scope::strip::{Destination, Reach};
use eframe::egui::{OutputCommand, pos2, vec2};
use local_charts_market_core::Kline;
use local_charts_market_core::lock::lock;
use local_charts_pine::compiler::program::InputValue;

struct Rig {
    workspace: ChartWorkspace,
    host: PaperHost,
    ctx: Context,
}

fn kline(index: i64, close: f64) -> Kline {
    Kline {
        open_time: index * 86_400_000,
        close_time: (index + 1) * 86_400_000 - 1,
        open: close,
        high: close + 5.0,
        low: close - 5.0,
        close,
        volume: 10.0,
    }
}

impl Rig {
    fn new() -> Self {
        let store: SharedStore = Arc::new(Mutex::new(
            crate::store::Store::open_in_memory().expect("in-memory store"),
        ));
        let book = WatchlistQuoteBook::default();
        let workspace = ChartWorkspace::empty(
            1,
            Timeframe::DAY_1,
            Arc::new(Mutex::new(WatchlistStore::new(store.clone()))),
            book.clone(),
            WatchlistQuoteCoordinator::new(book, Arc::new(|| {})),
            store.clone(),
        );
        Self {
            workspace,
            host: PaperHost::load(store),
            ctx: Context::default(),
        }
    }

    /// A chart of `symbol` whose last close is `last`.
    fn chart(&mut self, symbol: &str, last: f64) -> u64 {
        let id = self
            .workspace
            .add_chart_for(&InstrumentId::new(DataSource::Binance, symbol), &self.ctx)
            .chart_id;
        let chart = self.chart_mut(id);
        chart.candles = (0..10).map(|index| kline(index, last)).collect();
        id
    }

    /// A second chart of a market a chart already shows.
    fn another_chart(&mut self, symbol: &str, last: f64) -> u64 {
        self.workspace
            .add_chart_with_symbol(symbol, DataSource::Binance, &self.ctx);
        let id = self.workspace.charts.last().expect("added").id;
        self.chart_mut(id).candles = (0..10).map(|index| kline(index, last)).collect();
        id
    }

    fn chart_mut(&mut self, id: u64) -> &mut Chart {
        self.workspace
            .charts
            .iter_mut()
            .find(|chart| chart.id == id)
            .expect("chart")
    }

    fn request(price: Option<f64>, time_ms: Option<i64>) -> ContextRequest {
        ContextRequest {
            at: pos2(300.0, 200.0),
            time_ms,
            price,
            target: Target::Background,
            button: None,
        }
    }

    /// Opens the menu on `chart` and returns its snapshot.
    fn open(&mut self, chart: u64, price: f64) -> ChartContext {
        self.workspace
            .open_context_menu(chart, Self::request(Some(price), Some(5 * 86_400_000)));
        self.workspace
            .context
            .menu
            .as_ref()
            .expect("menu opened")
            .context
            .clone()
    }

    fn run(&mut self, context: ChartContext, command: Command) -> Vec<WorkspaceAction> {
        self.workspace
            .run_context_command(&self.ctx, &mut self.host, context, command)
    }

    fn copied(&self) -> Vec<String> {
        self.ctx.output(|output| {
            output
                .commands
                .iter()
                .filter_map(|command| match command {
                    OutputCommand::CopyText(text) => Some(text.clone()),
                    _ => None,
                })
                .collect()
        })
    }

    fn drawing_ids(&self, chart: u64) -> Vec<u64> {
        self.workspace
            .charts
            .iter()
            .find(|candidate| candidate.id == chart)
            .expect("chart")
            .drawings
            .iter()
            .map(Drawing::id)
            .collect()
    }

    fn message(&self) -> Option<(String, bool)> {
        self.workspace
            .context
            .notice
            .as_ref()
            .map(|notice| (notice.text.clone(), notice.error))
    }

    fn with_account(mut self) -> Self {
        self.host.ensure_default_account().expect("account");
        self
    }
}

fn rectangle(id: u64, time_ms: i64) -> Drawing {
    Drawing::build(
        Tool::Rectangle,
        id,
        &[
            Anchor {
                time_ms,
                price: 100.0,
            },
            Anchor {
                time_ms: time_ms + 10,
                price: 110.0,
            },
        ],
        Tool::Rectangle.default_style(),
    )
    .expect("rectangle")
}

#[test]
fn the_snapshot_keeps_the_chart_the_price_and_the_time_of_the_click() {
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.0);
    let second = rig.chart("ETHUSDT", 50.0);
    let context = rig.open(first, 118_150.99);
    assert_eq!(context.chart_id, first);
    assert_eq!(context.symbol, "BTCUSDT");
    assert_eq!(context.price, Some(118_150.99));
    assert_eq!(context.time_ms, Some(5 * 86_400_000));
    assert_ne!(context.chart_id, second);
    // The right-clicked chart takes focus.
    assert_eq!(rig.workspace.focused, Some(first));
    assert!(rig.workspace.context_menu_open());
}

#[test]
fn status_menu_edits_the_clicked_chart_then_copies_only_to_selected_markets() {
    use crate::model::chart::canvas::{StatusItem, TitleFormat};
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.);
    let second = rig.chart("ETHUSDT", 50.);
    let third = rig.another_chart("BTCUSDT", 100.);
    rig.workspace
        .open_context_menu(first, ContextRequest::status_line(pos2(10., 10.)));
    let context = rig.workspace.context.menu.take().unwrap().context;
    assert_eq!(context.target, Target::StatusLine);
    // Symbol actions use this chart's last displayed close. A header
    // click still has no chart coordinate or candle time.
    assert_eq!((context.price, context.time_ms), (Some(100.), None));
    rig.run(
        context.clone(),
        Command::SetTitleFormat(TitleFormat::SymbolAndName),
    );
    rig.run(
        context.clone(),
        Command::ToggleStatus(StatusItem::SymbolTitle),
    );
    assert!(
        !rig.chart_mut(first)
            .chart
            .appearance()
            .canvas
            .status_line
            .symbol_title
    );
    assert!(
        rig.chart_mut(second)
            .chart
            .appearance()
            .canvas
            .status_line
            .symbol_title
    );
    rig.chart_mut(second).chart.appearance_mut().axis_decimals = Some(7);
    rig.run(context.clone(), Command::ApplyStatusLine);
    let (origin, setting, initial) = rig.workspace.context.apply_targets.take().unwrap();
    assert_eq!(initial.selected(), [first]);
    let mut subset = rig
        .workspace
        .chart_selection(first, |chart| chart.id != third);
    subset.select_all();
    rig.workspace
        .apply_preference(origin, setting, &subset.selected());
    let other = rig.chart_mut(second).chart.appearance();
    assert!(!other.canvas.status_line.symbol_title);
    assert_eq!(
        other.canvas.status_line.title_format,
        TitleFormat::SymbolAndName
    );
    assert_eq!(
        rig.chart_mut(third)
            .chart
            .appearance()
            .canvas
            .status_line
            .title_format,
        TitleFormat::Name
    );
    assert_eq!(other.axis_decimals, Some(7));
    assert!(
        rig.chart_mut(third)
            .chart
            .appearance()
            .canvas
            .status_line
            .symbol_title
    );
    let mut all = initial;
    all.select_all();
    rig.workspace
        .finish_preference_targets(origin, setting, &all);
    assert!(
        !rig.chart_mut(third)
            .chart
            .appearance()
            .canvas
            .status_line
            .symbol_title
    );
    rig.run(context, Command::OpenStatusSettings);
    assert_eq!(rig.workspace.settings_chart, Some(first));
    assert_eq!(
        rig.workspace.settings_state.tab,
        chart_settings::Tab::StatusLine
    );
}

#[test]
fn a_new_right_click_replaces_the_open_menu() {
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.0);
    let second = rig.chart("ETHUSDT", 50.0);
    rig.open(first, 1.0);
    let serial = rig.workspace.context.menu.as_ref().unwrap().serial;
    let context = rig.open(second, 2.0);
    assert_eq!(context.chart_id, second);
    assert!(rig.workspace.context.menu.as_ref().unwrap().serial > serial);
}

#[test]
fn a_click_on_a_missing_chart_opens_nothing() {
    let mut rig = Rig::new();
    rig.workspace
        .open_context_menu(99, Rig::request(Some(1.0), None));
    assert!(!rig.workspace.context_menu_open());
}

#[test]
fn copy_price_copies_a_bare_number_from_the_click_not_the_pointer() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    let context = rig.open(chart, 118_150.99);
    rig.run(context, Command::CopyPrice);
    assert_eq!(rig.copied(), ["118150.99"]);
}

#[test]
fn a_closed_chart_is_refused_with_a_message_and_nothing_changes() {
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.0);
    let second = rig.chart("ETHUSDT", 50.0);
    let context = rig.open(first, 100.0);
    rig.workspace.charts.retain(|chart| chart.id != first);
    rig.run(context, Command::RemoveDrawings);
    assert_eq!(rig.workspace.tools.removal_asked(), None);
    let (text, error) = rig.message().expect("a message");
    assert!(error);
    assert!(text.contains("closed"), "{text}");
    assert!(rig.workspace.charts.iter().any(|chart| chart.id == second));
}

#[test]
fn a_chart_that_switched_market_is_refused() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    let context = rig.open(chart, 100.0);
    rig.chart_mut(chart).symbol = "ETHUSDT".to_owned();
    rig.run(context, Command::CopyPrice);
    assert!(rig.copied().is_empty());
    assert!(rig.message().is_some_and(|(_, error)| error));
}

#[test]
fn add_alert_prefills_the_editor_and_creates_nothing() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    let context = rig.open(chart, 118_150.99);
    let actions = rig.run(context, Command::AddAlert);
    assert!(actions.is_empty(), "opening the editor saves nothing");
    let mut saved = Vec::new();
    let mut output = rig.ctx.run_ui(egui::RawInput::default(), |ui| {
        saved = rig.workspace.show_alert_editor(ui.ctx());
    });
    output.textures_delta.clear();
    assert!(
        saved
            .iter()
            .all(|action| !matches!(action, WorkspaceAction::SavePriceAlert { .. }))
    );
    let editor = rig.workspace.alerts.editor().expect("editor open");
    assert_eq!(editor.draft.target, "118150.99");
    assert_eq!(
        editor.draft.direction,
        crate::model::alert::draft::Direction::Above
    );
    assert_eq!(editor.draft.asset().symbol, "BTC");
}

#[test]
fn an_alert_below_the_market_crosses_downward() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    let context = rig.open(chart, 80.0);
    rig.run(context, Command::AddAlert);
    let mut output = rig.ctx.run_ui(egui::RawInput::default(), |ui| {
        rig.workspace.show_alert_editor(ui.ctx());
    });
    output.textures_delta.clear();
    let editor = rig.workspace.alerts.editor().expect("editor open");
    assert_eq!(
        editor.draft.direction,
        crate::model::alert::draft::Direction::Below
    );
    assert_eq!(editor.draft.target, "80.00");
}

#[test]
fn add_alert_is_refused_for_a_market_without_alerts() {
    let mut rig = Rig::new();
    let id = rig
        .workspace
        .add_chart_for(
            &InstrumentId::new(DataSource::CoinMarketCap, "fear-greed"),
            &rig.ctx,
        )
        .chart_id;
    rig.chart_mut(id).candles = vec![kline(0, 50.0)].into();
    let context = rig.open(id, 50.0);
    rig.run(context, Command::AddAlert);
    assert!(rig.workspace.alerts.take_request().is_none());
    assert!(rig.message().is_some_and(|(_, error)| error));
}

#[test]
fn a_quick_order_starts_the_order_in_the_sheet_and_places_no_order() {
    let mut rig = Rig::new().with_account();
    let chart = rig.chart("BTCUSDT", 100.0);
    let context = rig.open(chart, 120.0);
    rig.run(
        context,
        Command::QuickOrder(QuickOrder {
            side: PaperOrderSide::Sell,
            kind: PaperOrderType::Limit,
        }),
    );
    assert!(
        rig.workspace.trade.is_panel_open(),
        "the panel opens for it"
    );
    assert!(rig.workspace.trade.is_sheet_open(), "and so does the sheet");
    let draft = &rig.workspace.trade.sheet().draft;
    assert_eq!(draft.side, degenview_brokers::Side::Sell);
    assert_eq!(draft.class, crate::trading::model::OrderClass::Limit);
    assert_eq!(draft.price_text, "120");
    assert!(
        rig.host.snapshot().orders.is_empty(),
        "nothing is submitted"
    );
}

#[test]
fn add_order_suggests_the_type_the_price_implies() {
    let mut rig = Rig::new().with_account();
    let chart = rig.chart("BTCUSDT", 100.0);
    let context = rig.open(chart, 90.0);
    rig.run(context, Command::AddOrder);
    let draft = &rig.workspace.trade.sheet().draft;
    assert_eq!(draft.side, degenview_brokers::Side::Buy);
    assert_eq!(draft.class, crate::trading::model::OrderClass::Limit);
    assert_eq!(draft.price_text, "90");
    assert!(rig.host.snapshot().orders.is_empty());
}

#[test]
fn order_entries_work_before_any_paper_account_exists() {
    // Paper is switched on by the user, so no account exists yet; the menu must not wait for one,
    // or its order entries would be dead until the sheet had been opened once.
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    assert!(rig.host.snapshot().accounts.is_empty());
    let context = rig.open(chart, 120.0);
    let items = menu_items(&rig, &context);
    for label in [
        "Sell BTCUSDT @ 120.00 limit",
        "Buy BTCUSDT @ 120.00 stop",
        "Add order on BTCUSDT at 120.00…",
    ] {
        let enabled = items
            .iter()
            .find(|(candidate, _)| candidate.starts_with(&label[..label.len() - 3]))
            .map(|(_, enabled)| *enabled);
        assert_eq!(enabled, Some(true), "{label}: {items:?}");
    }
    assert!(!rig.workspace.trade.is_panel_open());

    rig.run(
        context,
        Command::QuickOrder(QuickOrder {
            side: PaperOrderSide::Sell,
            kind: PaperOrderType::Limit,
        }),
    );
    assert!(
        rig.workspace.trade.is_panel_open(),
        "the panel opens for it"
    );
    assert!(
        rig.host.snapshot().selected_account_id.is_none(),
        "no account is made behind the user's back"
    );
    let draft = &rig.workspace.trade.sheet().draft;
    assert_eq!(draft.side, degenview_brokers::Side::Sell);
    assert_eq!(draft.class, crate::trading::model::OrderClass::Limit);
    assert!(
        rig.host.snapshot().orders.is_empty(),
        "nothing is submitted"
    );
}

#[test]
fn add_order_opens_the_panel_and_the_sheet_and_makes_no_account() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    let context = rig.open(chart, 90.0);
    rig.run(context, Command::AddOrder);
    assert!(rig.workspace.trade.is_panel_open());
    assert!(rig.workspace.trade.is_sheet_open());
    assert!(rig.host.snapshot().selected_account_id.is_none());
    assert!(rig.host.snapshot().orders.is_empty());
}

#[test]
fn replay_blocks_alerts_and_orders() {
    let mut rig = Rig::new().with_account();
    let chart = rig.chart("BTCUSDT", 100.0);
    rig.workspace.replay.start(
        3 * 86_400_000,
        "BTCUSDT",
        (0..10).map(|i| i * 86_400_000).collect(),
        None,
    );
    assert!(rig.workspace.replay.is_active());
    let context = rig.open(chart, 120.0);
    rig.run(context.clone(), Command::AddAlert);
    rig.run(context, Command::AddOrder);
    assert!(rig.workspace.alerts.take_request().is_none());
    assert!(
        !rig.workspace.trade.is_sheet_open(),
        "no order starts in a replay"
    );
}

#[test]
fn the_time_lock_toggles_on_the_clicked_chart_only() {
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.0);
    let second = rig.chart("ETHUSDT", 50.0);
    let context = rig.open(first, 100.0);
    rig.run(context.clone(), Command::ToggleTimeLock);
    assert_eq!(rig.chart_mut(first).chart.time_lock(), Some(5 * 86_400_000));
    assert_eq!(rig.chart_mut(second).chart.time_lock(), None);
    rig.run(context, Command::ToggleTimeLock);
    assert_eq!(rig.chart_mut(first).chart.time_lock(), None);
}

#[test]
fn the_countdown_toggles_on_the_clicked_chart_only() {
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.0);
    let second = rig.chart("ETHUSDT", 50.0);
    let on = |rig: &mut Rig, id| rig.chart_mut(id).chart.appearance().canvas.bar_countdown;
    assert!(on(&mut rig, first) && on(&mut rig, second));
    let context = rig.open(first, 100.0);
    rig.run(context.clone(), Command::ToggleBarCountdown);
    assert!(!on(&mut rig, first));
    assert!(on(&mut rig, second), "another chart keeps its own setting");
    rig.run(context, Command::ToggleBarCountdown);
    assert!(on(&mut rig, first));
}

#[test]
fn the_last_prices_label_and_line_toggle_apart_on_the_clicked_chart_only() {
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.0);
    let second = rig.chart("ETHUSDT", 50.0);
    let shown = |rig: &mut Rig, id| {
        let canvas = rig.chart_mut(id).chart.appearance().canvas;
        (canvas.last_price_label, canvas.last_price_line)
    };
    let context = rig.open(first, 100.0);
    rig.run(context.clone(), Command::ToggleLastPriceLabel);
    assert_eq!(shown(&mut rig, first), (false, true));
    rig.run(context.clone(), Command::ToggleLastPriceLine);
    assert_eq!(shown(&mut rig, first), (false, false));
    assert_eq!(shown(&mut rig, second), (true, true));
    rig.run(context, Command::ToggleLastPriceLabel);
    assert_eq!(shown(&mut rig, first), (true, false));
}

#[test]
fn panning_targets_only_the_selected_charts_and_undo_keeps_their_scales() {
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.);
    let second = rig.chart("ETHUSDT", 50.);
    let third = rig.another_chart("BTCUSDT", 80.);
    let mut context = rig.open(first, 100.);
    context.target = Target::PriceAxis;
    let free = |rig: &mut Rig, id| rig.chart_mut(id).chart.appearance().canvas.always_free_pan;
    rig.run(context.clone(), Command::SetFreePan(true));
    assert!(free(&mut rig, first) && !free(&mut rig, second) && !free(&mut rig, third));
    rig.run(context.clone(), Command::ApplyAxis(AxisOption::FreePan));
    let (origin, change, mut selection) = rig.workspace.context.apply_targets.take().unwrap();
    assert_eq!(selection.len(), 3);
    let steps = rig.workspace.history.steps();
    selection.set_selected(third, false);
    rig.workspace
        .finish_preference_targets(origin, change, &selection);
    assert_eq!(rig.workspace.history.steps(), steps + 1);
    assert!(free(&mut rig, first) && free(&mut rig, second) && !free(&mut rig, third));
    let saved = rig.chart_mut(second).persisted();
    assert!(
        Chart::from_session(saved, Timeframe::DAY_1)
            .chart
            .appearance()
            .canvas
            .always_free_pan
    );
    rig.workspace.undo(&rig.ctx);
    assert!(free(&mut rig, first) && !free(&mut rig, second) && !free(&mut rig, third));
    rig.chart_mut(second)
        .chart
        .appearance_mut()
        .canvas
        .scale_left = true;
    selection.select_all();
    rig.workspace
        .finish_preference_targets(origin, change, &selection);
    assert!(free(&mut rig, first) && free(&mut rig, second) && free(&mut rig, third));
    assert!(rig.chart_mut(second).chart.appearance().canvas.scale_left);
    rig.run(context.clone(), Command::ToggleAxis(AxisOption::ScaleLeft));
    rig.run(
        context.clone(),
        Command::ToggleAxis(AxisOption::HighLowLine),
    );
    assert!(rig.chart_mut(first).chart.appearance().canvas.high_low_line);
    rig.run(context, Command::OpenAxisSettings);
    assert_eq!(rig.workspace.settings_chart, Some(first));
    assert_eq!(
        rig.workspace.settings_state.tab,
        chart_settings::Tab::Scales
    );
}

#[test]
fn scale_price_chart_only_toggles_on_the_clicked_chart_only() {
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.0);
    let second = rig.chart("ETHUSDT", 50.0);
    let only = |rig: &mut Rig, id| rig.chart_mut(id).chart.appearance().canvas.scale_chart_only;
    assert!(!only(&mut rig, first) && !only(&mut rig, second));
    let context = rig.open(first, 100.0);
    rig.run(context.clone(), Command::ToggleScaleChartOnly);
    assert!(only(&mut rig, first));
    assert!(
        !only(&mut rig, second),
        "another chart keeps its own setting"
    );
    rig.run(context, Command::ToggleScaleChartOnly);
    assert!(!only(&mut rig, first));
}

#[test]
fn settings_open_for_the_clicked_chart_not_the_focused_one() {
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.0);
    let second = rig.chart("ETHUSDT", 50.0);
    let context = rig.open(first, 100.0);
    rig.workspace.focused = Some(second);
    rig.run(context, Command::OpenSettings);
    assert_eq!(rig.workspace.settings_chart, Some(first));
    assert_eq!(
        rig.workspace.settings_state.tab,
        chart_settings::Tab::Appearance
    );
}

#[test]
fn table_and_tree_follow_their_chart_and_close_with_it() {
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.0);
    let second = rig.chart("ETHUSDT", 50.0);
    let context = rig.open(second, 1.0);
    rig.run(context.clone(), Command::ToggleTable);
    rig.run(context.clone(), Command::ToggleObjectTree);
    assert_eq!(rig.workspace.context.table_chart, Some(second));
    assert_eq!(rig.workspace.context.tree_chart, Some(second));
    rig.workspace.sync_context_panels();
    assert!(rig.workspace.charts.iter().any(|chart| chart.id == first));
    // Choosing it again closes it.
    rig.run(context, Command::ToggleTable);
    assert_eq!(rig.workspace.context.table_chart, None);
    // Removing the chart closes the tree.
    rig.workspace.charts.retain(|chart| chart.id != second);
    rig.workspace.sync_context_panels();
    assert_eq!(rig.workspace.context.tree_chart, None);
}

#[test]
fn hiding_the_apps_name_from_one_chart_hides_it_everywhere_and_is_remembered() {
    use crate::model::chart::name_mark;
    let _shown = name_mark::set_for_test(true);
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    let context = rig.open(chart, 1.0);
    let store = rig.workspace.store.clone();
    lock(&store).set_name_mark(true).unwrap();
    let seen = name_mark::revision();
    rig.run(context, Command::HideNameMark);
    assert!(!name_mark::shown());
    assert_ne!(name_mark::revision(), seen, "every window repaints");
    assert!(!lock(&store).name_mark());
}

#[test]
fn session_statistics_follow_their_chart_and_close_with_it() {
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.0);
    let second = rig.chart("ETHUSDT", 50.0);
    let context = rig.open(second, 1.0);
    rig.run(context.clone(), Command::ToggleSessionStats);
    assert_eq!(rig.workspace.context.stats_chart, Some(second));
    rig.workspace.sync_context_panels();
    assert!(rig.workspace.charts.iter().any(|chart| chart.id == first));
    assert_eq!(rig.workspace.context.stats_chart, Some(second));
    // Choosing it again closes it.
    rig.run(context.clone(), Command::ToggleSessionStats);
    assert_eq!(rig.workspace.context.stats_chart, None);
    // Removing the chart closes it.
    rig.run(context, Command::ToggleSessionStats);
    rig.workspace.charts.retain(|chart| chart.id != second);
    rig.workspace.sync_context_panels();
    assert_eq!(rig.workspace.context.stats_chart, None);
}

#[test]
fn removing_drawings_asks_first_then_is_one_undo_step() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    *rig.chart_mut(chart).drawings.shown_mut() =
        (1..=4).map(|id| rectangle(id, id as i64 * 100)).collect();
    let context = rig.open(chart, 100.0);
    rig.run(context, Command::RemoveDrawings);
    assert_eq!(rig.workspace.tools.removal_asked(), Some(chart));
    assert_eq!(rig.drawing_ids(chart), [1, 2, 3, 4], "nothing yet");
}

#[test]
fn paste_from_the_menu_adds_new_drawings_as_one_undoable_step() {
    let mut rig = Rig::new();
    let source = rig.chart("BTCUSDT", 100.0);
    let target = rig.chart("ETHUSDT", 50.0);
    *rig.chart_mut(source).drawings.shown_mut() = vec![rectangle(1, 1_000), rectangle(2, 2_000)];
    rig.workspace.tools.select(source, vec![1, 2]);
    rig.workspace.copy_selection(&rig.ctx);
    assert_eq!(rig.copied().len(), 1);
    assert!(rig.copied()[0].starts_with("degenview-clipboard/v1\n"));

    let context = rig.open(target, 200.0);
    let indicator = IndicatorKey::Script(1);
    rig.workspace.select_indicator(target, indicator);
    rig.run(context, Command::Paste);
    assert_eq!(
        rig.workspace.selected_on(target),
        None,
        "what was pasted is the selection"
    );
    let pasted = rig.drawing_ids(target);
    assert_eq!(pasted.len(), 2);
    assert_eq!(rig.drawing_ids(source), [1, 2], "the source is untouched");
    // Not at the click: neither chart has been drawn, so the anchors are the copied ones.
    let chart = rig.chart_mut(target);
    assert_eq!(chart.drawings[0].anchors(), rectangle(1, 1_000).anchors());
    assert_eq!(chart.drawings[1].anchors(), rectangle(2, 2_000).anchors());
    assert_eq!(
        rig.workspace.tools.selection().cloned(),
        Some((target, pasted))
    );
    assert_eq!(
        rig.workspace.history.steps(),
        1,
        "one step for the whole paste"
    );
    rig.workspace.undo(&rig.ctx);
    assert!(rig.drawing_ids(target).is_empty());
}

#[test]
fn paste_with_nothing_copied_says_so() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    let context = rig.open(chart, 100.0);
    rig.run(context, Command::Paste);
    assert!(rig.drawing_ids(chart).is_empty());
    assert!(rig.message().is_some_and(|(_, error)| error));
}

#[test]
fn pasting_text_adds_one_editable_note_and_damaged_drawings_are_still_reported() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    rig.workspace.paste_text(&rig.ctx, "just some words");
    assert!(rig.message().is_none());
    assert_eq!(rig.drawing_ids(chart).len(), 1);
    let note = rig.chart_mut(chart).drawings.iter().next().unwrap();
    assert_eq!(note.tool(), Some(Tool::Text));
    assert_eq!(note.text(), "just some words");
    rig.workspace.undo(&rig.ctx);
    assert!(rig.drawing_ids(chart).is_empty());
    rig.workspace
        .paste_text(&rig.ctx, "degenview-clipboard/v1\n{broken");
    assert!(rig.message().is_some_and(|(_, error)| error));
    assert!(rig.drawing_ids(chart).is_empty());
}

#[test]
fn paste_range_lands_in_hovered_chart_survives_storage_and_undoes_in_one_step() {
    use crate::model::Geometry;
    let mut rig = Rig::new();
    let chart = rig.chart("NVDA", 140.0);
    let other = rig.chart("AMD", 200.0);
    draw_plot(&mut rig, chart, (0.0, 300.0));
    rig.workspace.note_hover(
        chart,
        Some(Anchor {
            time_ms: 3 * DAY,
            price: 137.0,
        }),
    );
    rig.workspace.paste_text(
        &rig.ctx,
        "Symbol\tCost\tReturn\r\nNVDA\t$140.86\t+3.12%\r\n",
    );
    assert_eq!(rig.drawing_ids(chart).len(), 1);
    assert!(rig.drawing_ids(other).is_empty());
    let original = rig.chart_mut(chart).drawings.iter().next().unwrap();
    let mut restored: Drawing =
        serde_json::from_str(&serde_json::to_string(original).unwrap()).unwrap();
    let Some(Geometry::Table(table)) = restored.geometry() else {
        panic!("missing table")
    };
    assert_eq!(table.cell(1, 1), "$140.86");
    assert_eq!(table.cell(1, 2), "+3.12%");
    assert_eq!((table.row_count(), table.column_count()), (2, 3));
    assert!(restored.set_table_cell(1, 2, "4%"));
    rig.workspace.undo(&rig.ctx);
    assert!(rig.drawing_ids(chart).is_empty());
}

#[test]
fn explicit_image_paste_uses_the_original_pane_and_an_open_dialog_owns_paste() {
    use crate::model::annotation::image_content::Content;
    let mut rig = Rig::new();
    let dest = rig.chart("NVDA", 130.50);
    let other = rig.chart("AMD", 134.60);
    let input = |event| egui::RawInput {
        events: vec![event],
        ..Default::default()
    };
    rig.workspace.note_hover(
        dest,
        Some(Anchor {
            time_ms: 3 * DAY,
            price: 130.50,
        }),
    );
    let image = Arc::new(egui::ColorImage::filled([14, 9], egui::Color32::WHITE));
    let mut frame = rig.ctx.run_ui(input(egui::Event::PasteImage(image)), |ui| {
        rig.workspace.handle_clipboard(ui);
    });
    frame.textures_delta.clear();
    rig.workspace.focused = Some(other);
    let start = Instant::now();
    loop {
        rig.workspace.tick_content(&rig.ctx);
        if rig.workspace.content.pending.is_some() {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "image not stored: {:?}",
            rig.message()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let work = rig.workspace.content.work_snapshot(Some(other));
    assert!(matches!(
        work.for_chart(dest),
        (Some(Content::Image(_)), true, _)
    ));
    assert!(!work.for_chart(other).1);
    rig.workspace.picture_used();
    rig.workspace.help.open();
    let mut frame = rig
        .ctx
        .run_ui(input(egui::Event::Paste("secret".into())), |ui| {
            rig.workspace.handle_clipboard(ui);
        });
    frame.textures_delta.clear();
    assert!(rig.drawing_ids(dest).is_empty());
    assert!(rig.drawing_ids(other).is_empty());
}

#[test]
fn oversized_content_and_schwab_sign_in_codes_never_leave_partial_notes() {
    let mut rig = Rig::new();
    let chart = rig.chart("NVDA", 139.48);
    for text in [
        "hi\tx\n".repeat(31),
        "€".repeat(2001),
        "https://127.0.0.1:8182/?code=test".into(),
        "http://127.0.0.1:8182/?code=test".into(),
        "HTTPS://LOCALHOST:8182/?CODE=test".into(),
        "http://[::1]:8182/?state=abc&code=xyz".into(),
    ] {
        rig.workspace.paste_text(&rig.ctx, &text);
        assert!(rig.message().is_some_and(|(_, error)| error));
        assert!(rig.drawing_ids(chart).is_empty());
        assert!(!rig.workspace.history.can_undo());
    }
}

/// A day's worth of milliseconds: the rig's candles are daily.
const DAY: i64 = 86_400_000;

/// Draws `rig`'s chart as a plot 400 by 300 points over 100 bars, so a point is one price unit
/// when `prices` spans 300.
fn draw_plot(rig: &mut Rig, chart: u64, prices: (f64, f64)) {
    let plot = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0));
    rig.chart_mut(chart).chart.pretend_drawn(plot, 100, prices);
}

/// Copies the one drawing of `source` and pastes it on the chart the pointer is over.
fn copy_and_paste(rig: &mut Rig, source: u64, over: u64) {
    rig.workspace.tools.select(source, vec![1]);
    rig.workspace.copy_selection(&rig.ctx);
    let text = rig.copied().remove(0);
    // Wherever on the chart the pointer is, a paste does not go there.
    rig.workspace.note_hover(
        over,
        Some(Anchor {
            time_ms: 7_000,
            price: 55.0,
        }),
    );
    rig.workspace.paste_text(&rig.ctx, &text);
}

fn anchors_of(rig: &mut Rig, chart: u64) -> Vec<Anchor> {
    let pasted = rig.chart_mut(chart).drawings.last().expect("a drawing");
    pasted.anchors().to_vec()
}

#[test]
fn pasting_on_another_chart_of_the_same_market_keeps_time_and_price() {
    let mut rig = Rig::new();
    let source = rig.chart("BTCUSDT", 100.0);
    let target = rig.another_chart("BTCUSDT", 100.0);
    draw_plot(&mut rig, source, (0.0, 300.0));
    draw_plot(&mut rig, target, (0.0, 600.0));
    *rig.chart_mut(source).drawings.shown_mut() = vec![rectangle(1, 3 * DAY)];

    copy_and_paste(&mut rig, source, target);

    assert_eq!(rig.drawing_ids(source), [1]);
    let original = rectangle(1, 3 * DAY).anchors().to_vec();
    assert_eq!(anchors_of(&mut rig, target), original);
}

#[test]
fn pasting_on_the_chart_it_came_from_keeps_the_times_and_lands_a_little_higher() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    draw_plot(&mut rig, chart, (0.0, 300.0));
    *rig.chart_mut(chart).drawings.shown_mut() = vec![rectangle(1, 3 * DAY)];

    copy_and_paste(&mut rig, chart, chart);

    let pasted = anchors_of(&mut rig, chart);
    let original = rectangle(1, 3 * DAY).anchors().to_vec();
    for (new, old) in pasted.iter().zip(&original) {
        assert!((new.time_ms - old.time_ms).abs() <= 100, "{new:?} {old:?}");
        assert!((new.price - old.price - 40.0).abs() < 0.01, "{new:?}");
    }
}

#[test]
fn cross_feed_paste_keeps_amd_anchors_and_both_placements_can_be_chosen() {
    let mut rig = Rig::new();
    let source = rig.chart("BTCUSDT", 100.);
    let target = rig.chart("ETHUSDT", 100.);
    for (id, feed) in [(source, DataSource::Yahoo), (target, DataSource::Ibkr)] {
        let chart = rig.chart_mut(id);
        chart.source = feed;
        chart.symbol = "AMD".to_owned();
    }
    draw_plot(&mut rig, source, (0., 300.));
    draw_plot(&mut rig, target, (1000., 1600.));
    *rig.chart_mut(source).drawings.shown_mut() = vec![rectangle(1, 3 * DAY)];
    let original = rectangle(1, 3 * DAY).anchors().to_vec();
    copy_and_paste(&mut rig, source, target);
    assert_eq!(anchors_of(&mut rig, target), original);
    let context = rig.open(target, 1200.);
    rig.run(context, Command::PasteScreen);
    assert!((anchors_of(&mut rig, target)[0].price - 1200.).abs() < 0.01);
    rig.chart_mut(target).symbol = "TSLA".to_owned();
    let context = rig.open(target, 1200.);
    rig.run(context, Command::PasteOriginal);
    assert_eq!(anchors_of(&mut rig, target), original);
}

#[test]
fn pane_drawings_follow_matching_studies_without_leaking_their_source_on_copy() {
    let mut rig = Rig::new();
    let a = rig.chart("AAPL", 100.);
    let b = rig.chart("AMD", 100.);
    let private_source = "//@version=6\nindicator('Private calculation')\nplot(close)";
    let src = rig
        .chart_mut(a)
        .chart
        .add_pine_instance(None, "Test", private_source);
    rig.chart_mut(b).chart.add_pine_instance(
        None,
        "Other",
        "//@version=6\nindicator('other')\nplot(1)",
    );
    let mut tagged = rectangle(1, 3 * DAY);
    tagged.set_pane(Some(src));
    let main = rectangle(2, 4 * DAY);
    let clip = DrawingClip::copy("AAPL", [&tagged, &main])
        .unwrap()
        .with_panes(rig.chart_mut(a).chart.pine_instances());
    let text = clip.encode().unwrap();
    assert!(!text.contains("Private calculation"));
    let decoded = DrawingClip::decode(&text).unwrap();
    let (partial, missing) = decoded
        .match_panes(rig.chart_mut(b).chart.pine_instances(), false)
        .unwrap();
    assert_eq!((partial.count(), missing), (1, 1));
    let dest = rig
        .chart_mut(b)
        .chart
        .add_pine_instance(None, "Different title", private_source);
    let (mapped, missing) = decoded
        .match_panes(rig.chart_mut(b).chart.pine_instances(), false)
        .unwrap();
    assert_eq!(missing, 0);
    let drawings = mapped.placed(false, 3, &[dest], |_, a| a).unwrap();
    assert_eq!(drawings[0].pane(), Some(dest));
    assert_eq!(drawings[1].pane(), None);
}

#[test]
fn pasting_on_another_market_keeps_the_place_on_screen() {
    let mut rig = Rig::new();
    let source = rig.chart("BTCUSDT", 100.0);
    let target = rig.chart("ETHUSDT", 50.0);
    draw_plot(&mut rig, source, (0.0, 300.0));
    // Twice the prices on the same height: 100 and 110 sat a third up the first plot.
    draw_plot(&mut rig, target, (1_000.0, 1_600.0));
    *rig.chart_mut(source).drawings.shown_mut() = vec![rectangle(1, 3 * DAY)];

    copy_and_paste(&mut rig, source, target);

    let pasted = anchors_of(&mut rig, target);
    // A third of 600 above 1000. Only duplicating in place uses a lift.
    assert!((pasted[0].price - 1_200.0).abs() < 0.01, "{pasted:?}");
    assert!((pasted[1].price - 1_220.0).abs() < 0.01, "{pasted:?}");
    assert!((pasted[0].time_ms - 3 * DAY).abs() <= 100, "{pasted:?}");
}

#[test]
fn removing_indicators_asks_first_and_undo_brings_them_back() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    {
        let chart = rig.chart_mut(chart);
        BuiltIn::Ema.set_applied(&mut chart.indicators, true);
        BuiltIn::Bollinger.set_applied(&mut chart.indicators, true);
        let id = chart
            .chart
            .add_pine_instance(None, "My script", "//@version=6");
        assert_eq!(id, 1);
    }
    let context = rig.open(chart, 100.0);
    rig.run(
        context,
        Command::Legends(chart::context::LegendAction::Clear),
    );
    assert_eq!(
        rig.workspace
            .context
            .legend_action
            .as_ref()
            .unwrap()
            .selection
            .selected(),
        [chart]
    );
    assert_eq!(
        rig.chart_mut(chart).chart.pine_instances().len(),
        1,
        "nothing yet"
    );

    rig.workspace.finish_legend_action(true);
    assert!(rig.chart_mut(chart).chart.pine_instances().is_empty());
    rig.workspace.undo(&rig.ctx);
    let restored = rig.chart_mut(chart);
    assert!(BuiltIn::Ema.applied(&restored.indicators));
    assert!(BuiltIn::Bollinger.applied(&restored.indicators));
    assert_eq!(restored.chart.pine_instances().len(), 1);
    assert_eq!(restored.chart.pine_instances()[0].name, "My script");
    rig.workspace.redo(&rig.ctx);
    assert!(rig.chart_mut(chart).chart.pine_instances().is_empty());
}

#[test]
fn legend_actions_follow_the_grid_not_the_solo_view_and_undo_in_one_step() {
    use chart::context::LegendAction;
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.);
    let second = rig.another_chart("BTCUSDT", 100.);
    let third = rig.chart("ETHUSDT", 70.);
    rig.chart_mut(first).own_timeframe = Some(Timeframe::MINUTE_1);
    rig.chart_mut(second).own_timeframe = Some(Timeframe::MINUTE_15);
    rig.chart_mut(third).chart.set_legend_collapsed(true);
    for chart in &mut rig.workspace.charts {
        chart.indicators.show_volume = true;
    }
    let mut other = Rig::new();
    let other_chart = other.chart("BTCUSDT", 100.);
    rig.workspace.solo_chart = true;
    let mut request = rig.open(first, 100.);
    request.target = Target::Legends;
    let steps = rig.workspace.history.steps();
    rig.run(request, Command::Legends(LegendAction::Collapse));
    let selection = &mut rig
        .workspace
        .context
        .legend_action
        .as_mut()
        .unwrap()
        .selection;
    assert_eq!(selection.selected(), [first]);
    let rows = selection.choices();
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0].interval, rows[1].interval);
    assert_ne!(rows[0].index, rows[1].index);
    selection.select_all();
    rig.workspace.finish_legend_action(true);
    assert!(
        rig.workspace
            .charts
            .iter()
            .all(|c| c.chart.legend_collapsed() && c.indicators.show_volume)
    );
    assert!(!other.chart_mut(other_chart).chart.legend_collapsed());
    assert_eq!(rig.workspace.history.steps(), steps + 1);
    let saved = rig.chart_mut(second).persisted();
    assert!(
        Chart::from_session(saved, Timeframe::DAY_1)
            .chart
            .legend_collapsed()
    );
    rig.workspace.undo(&rig.ctx);
    assert!(!rig.chart_mut(first).chart.legend_collapsed());
    assert!(!rig.chart_mut(second).chart.legend_collapsed());
    assert!(rig.chart_mut(third).chart.legend_collapsed());
    rig.workspace.redo(&rig.ctx);
    rig.workspace
        .start_legend_action(first, LegendAction::Expand);
    let selection = &mut rig
        .workspace
        .context
        .legend_action
        .as_mut()
        .unwrap()
        .selection;
    selection.set_selected(third, true);
    rig.workspace.finish_legend_action(true);
    assert!(!rig.chart_mut(first).chart.legend_collapsed());
    assert!(rig.chart_mut(second).chart.legend_collapsed());
    assert!(!rig.chart_mut(third).chart.legend_collapsed());
}

#[test]
fn legend_clear_keeps_a_compared_symbol_moved_into_a_script_pane() {
    use chart::context::LegendAction;
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.);
    let Some(crate::model::overlay::AddOutcome::Added(id)) = rig.workspace.add_overlay(
        chart,
        InstrumentId::new(DataSource::Binance, "ETHUSDT"),
        None,
    ) else {
        panic!("expected an overlay")
    };
    assert!(rig.workspace.move_overlay_to_pane(chart, id));
    let symbol = rig.chart_mut(chart).chart.pine_instances().to_vec();
    assert_eq!(legends::comparisons(rig.chart_mut(chart)), 1);
    assert_eq!(legends::studies(rig.chart_mut(chart)), 0);
    rig.chart_mut(chart)
        .chart
        .add_pine_instance(None, "Extra", "plot(close)");
    rig.workspace
        .start_legend_action(chart, LegendAction::Clear);
    rig.workspace.finish_legend_action(true);
    assert_eq!(
        rig.chart_mut(chart).chart.pine_instances(),
        symbol.as_slice()
    );
    rig.workspace.undo(&rig.ctx);
    assert_eq!(rig.chart_mut(chart).chart.pine_instances().len(), 2);
    rig.workspace.redo(&rig.ctx);
    assert_eq!(
        rig.chart_mut(chart).chart.pine_instances(),
        symbol.as_slice()
    );
    rig.workspace.remove_all_indicators(chart);
    assert!(rig.chart_mut(chart).chart.pine_instances().is_empty());
}

#[test]
fn legend_clear_counts_a_standalone_visible_range_profile_and_restores_its_custom_style() {
    use chart::context::LegendAction;
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.);
    let config = &mut rig.chart_mut(chart).indicators;
    config.visible_volume_profile = true;
    config.profile.rows = 37;
    let before = config.clone();
    assert_eq!(legends::studies(rig.chart_mut(chart)), 1);
    rig.workspace
        .start_legend_action(chart, LegendAction::Clear);
    rig.workspace.finish_legend_action(true);
    assert_eq!(legends::studies(rig.chart_mut(chart)), 0);
    assert_eq!(rig.chart_mut(chart).indicators.profile.rows, 37);
    rig.workspace.undo(&rig.ctx);
    assert_eq!(rig.chart_mut(chart).indicators, before);
}

fn change(chart: u64) -> Destination {
    Destination::Change { chart, instance: 0 }
}

fn add(chart: u64) -> Destination {
    Destination::Add { chart }
}

#[test]
fn vrvp_open_from_menu_or_tree_and_apply_to_chosen_charts_in_one_undo() {
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.);
    let second = rig.chart("ETHUSDT", 50.);
    let third = rig.chart("SOLUSDT", 38.);
    let key = IndicatorKey::BuiltIn(BuiltIn::Vrvp);
    let item = TreeKey::Indicator(key);
    rig.workspace
        .apply_indicator_action(first, &Action::Add(BuiltIn::Vrvp));
    rig.workspace
        .apply_indicator_action(second, &Action::Add(BuiltIn::Ema));
    rig.workspace
        .apply_tree_action(&rig.ctx, first, TreeAction::ToggleShown(item));
    let config = rig.chart_mut(first).indicators.clone();
    assert!(config.hide_volume_profile && config.visible_volume_profile);
    let facts = rig.workspace.indicator_facts(&rig.ctx, first, key).unwrap();
    assert!(facts.has_settings && !facts.visible);
    let mut menu = rig.open(first, 100.);
    menu.target = Target::Indicator { key };
    rig.run(menu, Command::IndicatorSettings(key));
    let draft = rig.workspace.context.profile_editor.as_mut().unwrap();
    assert_eq!(draft.strip.targets(), [change(first)]);
    draft.draft.profile.rows = 35;
    rig.workspace.finish_profile_settings(false);
    assert_eq!(rig.chart_mut(first).indicators, config);
    rig.workspace
        .apply_tree_action(&rig.ctx, first, TreeAction::Settings(item));
    let steps = rig.workspace.history.steps();
    let draft = rig.workspace.context.profile_editor.as_mut().unwrap();
    draft.strip.tick(add(second), true);
    draft.strip.tick(add(third), false);
    draft.draft.profile.rows = 47;
    draft.draft.profile.right = true;
    rig.workspace.finish_profile_settings(true);
    assert_eq!(rig.workspace.history.steps(), steps + 1);
    assert!(rig.chart_mut(first).indicators.hide_volume_profile);
    assert_eq!(rig.chart_mut(first).indicators.profile.rows, 47);
    let other = rig.chart_mut(second).indicators.clone();
    assert!(other.show_ema && other.drawn().visible_volume_profile);
    assert!(other.profile.right && other.profile.rows == 47);
    assert!(!rig.chart_mut(third).indicators.visible_volume_profile);
    rig.workspace.undo(&rig.ctx);
    assert_eq!(rig.chart_mut(first).indicators, config);
    assert!(!rig.chart_mut(second).indicators.visible_volume_profile);
    rig.workspace.redo(&rig.ctx);
    assert_eq!(rig.chart_mut(second).indicators, other);
    rig.workspace
        .apply_tree_action(&rig.ctx, first, TreeAction::Delete(item));
    assert!(!rig.chart_mut(first).indicators.visible_volume_profile);
    rig.workspace.undo(&rig.ctx);
    assert!(rig.chart_mut(first).indicators.hide_volume_profile);
}

#[test]
fn vrvp_applies_reset_to_all_eligible_charts_and_rejects_a_changed_grid() {
    let mut rig = Rig::new();
    let a = rig.chart("BTCUSDT", 100.);
    let b = rig.chart("SOLUSDT", 30.);
    let c = rig.chart("ETHUSDT", 50.);
    rig.chart_mut(c).chart.set_market_volume(false);
    rig.chart_mut(a).indicators.profile.rows = 30;
    rig.workspace.open_profile_settings(a);
    let editor = rig.workspace.context.profile_editor.as_mut().unwrap();
    editor.strip.set_add(true);
    assert_eq!(editor.strip.targets(), [change(a), add(b)]);
    editor.draft.profile = Default::default();
    rig.workspace.finish_profile_settings(true);
    assert_eq!(rig.chart_mut(a).indicators.profile, Default::default());
    assert!(rig.chart_mut(b).indicators.visible_volume_profile);
    assert!(!rig.chart_mut(c).indicators.visible_volume_profile);
    rig.workspace.open_profile_settings(a);
    let editor = rig.workspace.context.profile_editor.as_mut().unwrap();
    editor.strip.set_reach(Reach::Some);
    editor.strip.tick(change(b), true);
    editor.draft.profile.rows = 71;
    rig.chart_mut(c).chart.set_market_volume(true);
    rig.workspace.finish_profile_settings(true);
    let editor = rig.workspace.context.profile_editor.as_ref().unwrap();
    assert_eq!(editor.draft.profile.rows, 71, "the edits are kept");
    assert_eq!(editor.strip.targets(), [change(a)]);
    assert_eq!(rig.chart_mut(a).indicators.profile, Default::default());
    assert_eq!(rig.chart_mut(b).indicators.profile, Default::default());
}

#[test]
fn native_settings_apply_only_changed_fields_to_selected_charts_and_undo_once() {
    let mut rig = Rig::new();
    let a = rig.chart("BTCUSDT", 100.);
    let b = rig.chart("ETHUSDT", 90.);
    let c = rig.chart("SOLUSDT", 60.);
    for id in [a, b, c] {
        rig.workspace
            .apply_indicator_action(id, &Action::Add(BuiltIn::Bollinger));
    }
    rig.chart_mut(b).indicators.bands.period = 50;
    rig.chart_mut(b).indicators.hide_bollinger = true;
    let steps = rig.workspace.history.steps();
    rig.workspace
        .open_native_settings(a, BuiltIn::Bollinger, None);
    let editor = rig.workspace.context.profile_editor.as_mut().unwrap();
    editor.strip.tick(change(b), true);
    editor.draft.bands.multiplier = 350;
    rig.workspace.finish_profile_settings(true);
    assert_eq!(rig.workspace.history.steps(), steps + 1);
    assert_eq!(rig.chart_mut(a).indicators.bands.factor(), 3.5);
    assert_eq!(rig.chart_mut(b).indicators.bands.factor(), 3.5);
    assert_eq!(rig.chart_mut(b).indicators.bands.period, 50);
    assert!(rig.chart_mut(b).indicators.hide_bollinger);
    assert_eq!(rig.chart_mut(c).indicators.bands.factor(), 2.);
    rig.workspace.undo(&rig.ctx);
    assert_eq!(rig.chart_mut(b).indicators.bands.factor(), 2.);
    assert_eq!(rig.chart_mut(a).indicators.bands.factor(), 2.);
    rig.workspace
        .open_native_settings(a, BuiltIn::Bollinger, None);
    let editor = rig.workspace.context.profile_editor.as_mut().unwrap();
    editor.strip.set_reach(Reach::All);
    editor.strip.only_changes = false;
    rig.workspace.finish_profile_settings(true);
    assert_eq!(rig.chart_mut(b).indicators.bands.period, 20);
}

#[test]
fn vrvp_reset_side_and_chart_selection_work_through_the_rendered_editor() {
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 85.);
    let second = rig.chart("ETHUSDT", 50.);
    rig.chart_mut(first).indicators.profile.rows = 39;
    rig.workspace.open_profile_settings(first);
    let mut clicker = crate::ui::render_tests::Clicker::new(vec2(780., 605.));
    let mut show = |ui: &mut egui::Ui| rig.workspace.show_profile_settings(ui.ctx());
    for _ in 0..4 {
        clicker.frame(Vec::new(), &mut show);
    }
    clicker.click_text("Presets", &mut show);
    clicker.click_text("Reset to defaults", &mut show);
    clicker.click_text("Style", &mut show);
    clicker.click_text("Right", &mut show);
    // Only this chart has it, so all there is to do with the others is to add it.
    clicker.click_text("Choose…", &mut show);
    clicker.click_text("All", &mut show);
    clicker.click_text("Select 2 charts", &mut show);
    clicker.click_text("Apply to 2 charts", &mut show);
    assert!(rig.workspace.context.profile_editor.is_none());
    for id in [first, second] {
        let config = rig.chart_mut(id).indicators.clone();
        assert!(config.drawn().visible_volume_profile);
        assert_eq!(config.profile.rows, IndicatorConfig::default().profile.rows);
        assert!(config.profile.right);
    }
}

#[test]
fn a_draft_shows_on_the_charts_it_would_go_to_and_is_stored_on_none() {
    let mut rig = Rig::new();
    let a = rig.chart("BTCUSDT", 100.);
    let b = rig.chart("ETHUSDT", 90.);
    let c = rig.chart("SOLUSDT", 60.);
    for id in [a, b] {
        rig.workspace
            .apply_indicator_action(id, &Action::Add(BuiltIn::Ema));
    }
    let before = [a, b, c].map(|id| rig.chart_mut(id).indicators.clone());
    let steps = rig.workspace.history.steps();
    rig.workspace.open_native_settings(a, BuiltIn::Ema, None);
    let shown = |rig: &mut Rig, id| {
        let config = rig.chart_mut(id).indicators.clone();
        rig.workspace.context.previewed(id, &config)
    };
    assert_eq!(shown(&mut rig, a), None, "nothing is edited yet");
    let editor = rig.workspace.context.profile_editor.as_mut().unwrap();
    editor.draft.ema_period = 200;
    assert_eq!(
        shown(&mut rig, a).map(|config| config.ema_period),
        Some(200)
    );
    assert_eq!(shown(&mut rig, b), None);
    let editor = rig.workspace.context.profile_editor.as_mut().unwrap();
    editor.strip.set_reach(Reach::All);
    editor.strip.set_add(true);
    assert_eq!(
        shown(&mut rig, b).map(|config| config.ema_period),
        Some(200)
    );
    assert!(shown(&mut rig, c).is_some_and(|config| config.show_ema));
    assert_eq!(
        [a, b, c].map(|id| rig.chart_mut(id).indicators.clone()),
        before
    );
    rig.workspace.finish_profile_settings(false);
    for id in [a, b, c] {
        assert_eq!(shown(&mut rig, id), None);
    }
    assert_eq!(
        [a, b, c].map(|id| rig.chart_mut(id).indicators.clone()),
        before
    );
    assert_eq!(rig.workspace.history.steps(), steps);
}

#[test]
fn settings_open_from_the_chart_select_the_indicator_and_ask_before_dropping_edits() {
    let mut rig = Rig::new();
    let a = rig.chart("BTCUSDT", 100.);
    for kind in [BuiltIn::Ema, BuiltIn::Bollinger] {
        rig.workspace.apply_indicator_action(a, &Action::Add(kind));
    }
    let open = |rig: &mut Rig, kind| {
        let action = Action::OpenSettings(IndicatorKey::BuiltIn(kind), Rect::ZERO);
        rig.workspace.apply_indicator_action(a, &action);
        let editor = rig.workspace.context.profile_editor.as_ref().unwrap();
        editor.panel.original.kind()
    };
    assert_eq!(open(&mut rig, BuiltIn::Ema), BuiltIn::Ema);
    assert_eq!(
        rig.workspace.selected_on(a),
        Some(IndicatorKey::BuiltIn(BuiltIn::Ema))
    );
    assert_eq!(open(&mut rig, BuiltIn::Bollinger), BuiltIn::Bollinger);
    let editor = rig.workspace.context.profile_editor.as_mut().unwrap();
    editor.draft.bands.period = 33;
    // Opened again, or another one asked for: the edits are still there.
    open(&mut rig, BuiltIn::Bollinger);
    assert_eq!(open(&mut rig, BuiltIn::Ema), BuiltIn::Bollinger);
    let editor = rig.workspace.context.profile_editor.as_ref().unwrap();
    assert_eq!(editor.draft.bands.period, 33);
    let mut clicker = crate::ui::render_tests::Clicker::new(vec2(780., 605.));
    let mut show = |ui: &mut egui::Ui| {
        rig.workspace.show_script_popover(ui.ctx());
        rig.workspace.show_profile_settings(ui.ctx());
    };
    for _ in 0..4 {
        clicker.frame(Vec::new(), &mut show);
    }
    clicker.click_text("Discard", &mut show);
    let editor = rig.workspace.context.profile_editor.as_ref().unwrap();
    assert_eq!(editor.panel.original.kind(), BuiltIn::Ema);
    assert_eq!(rig.chart_mut(a).indicators.bands.period, 20);

    // A pending switch to a particular page must survive the same prompt.
    let script = NewScript::new(
        None,
        "MA",
        "//@version=6\nindicator(\"MA\")\nlength = input.int(9)\nplot(ta.sma(close, length))",
    );
    let id = rig.workspace.insert_script(a, script).unwrap();
    for target in [
        IndicatorKey::Script(id),
        IndicatorKey::BuiltIn(BuiltIn::Bollinger),
    ] {
        if let Some(editor) = rig.workspace.context.profile_editor.as_mut() {
            editor.draft.ema_period = 34;
        } else {
            rig.workspace
                .script_popover
                .as_mut()
                .unwrap()
                .edit_for_test("length", InputValue::Int(21));
        }
        rig.workspace.open_visibility(a, target, None);
        let mut show = |ui: &mut egui::Ui| {
            rig.workspace.show_script_popover(ui.ctx());
            rig.workspace.show_profile_settings(ui.ctx());
        };
        for _ in 0..4 {
            clicker.frame(Vec::new(), &mut show);
        }
        clicker.click_text("Discard", &mut show);
        for _ in 0..4 {
            clicker.frame(Vec::new(), &mut show);
        }
        assert_eq!(clicker.chosen("15m"), Some(false), "{target:?}");
    }
}

#[test]
fn an_indicator_is_added_to_the_charts_without_it_in_one_step() {
    let mut rig = Rig::new();
    let a = rig.chart("BTCUSDT", 100.);
    let b = rig.chart("ETHUSDT", 90.);
    let c = rig.chart("SOLUSDT", 60.);
    let source = "//@version=6\nindicator(\"MA\", overlay = true)\nlength = input.int(9)\nplot(ta.sma(close, length))\n";
    let mut script = NewScript::new(Some("ma".into()), "MA", source);
    script.inputs = [("length".to_owned(), InputValue::Int(34))].into();
    let id = rig.workspace.insert_script(a, script).unwrap();
    rig.workspace
        .apply_indicator_action(b, &Action::Add(BuiltIn::Ema));
    rig.chart_mut(b).indicators.ema_period = 50;
    let steps = rig.workspace.history.steps();
    let mut run = |chart, key| {
        let mut menu = rig.open(chart, 100.);
        menu.target = Target::Indicator { key };
        rig.run(menu, Command::AddToCharts(key));
        rig.workspace.finish_adding_to_charts(true);
    };
    run(a, IndicatorKey::Script(id));
    run(b, IndicatorKey::BuiltIn(BuiltIn::Ema));
    assert_eq!(rig.workspace.history.steps(), steps + 2);
    for id in [a, b, c] {
        let chart = rig.chart_mut(id);
        assert_eq!(chart.indicators.ema_period, 50);
        assert!(chart.indicators.show_ema);
        let scripts = chart.chart.pine_instances();
        let lengths: Vec<_> = scripts
            .iter()
            .map(|script| script.input_values()["length"].clone())
            .collect();
        assert_eq!(lengths, [InputValue::Int(34)]);
    }
    let facts = rig
        .workspace
        .indicator_facts(&rig.ctx, a, IndicatorKey::BuiltIn(BuiltIn::Ema))
        .unwrap();
    assert_eq!(facts.others, chart::context::OtherCharts::HaveIt);
    rig.workspace.undo(&rig.ctx);
    assert!(!rig.chart_mut(c).indicators.show_ema);
}

#[test]
fn legend_clear_is_scoped_confirmed_and_reversible_with_hidden_studies_and_drawings() {
    use chart::context::LegendAction;
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.);
    let second = rig.chart("ETHUSDT", 70.);
    let third = rig.chart("SOLUSDT", 30.);
    let _ = rig.workspace.add_overlay(
        first,
        InstrumentId::new(DataSource::Binance, "ADAUSDT"),
        None,
    );
    rig.workspace.set_price_alerts(&[alert_at(
        4,
        "BTCUSDT",
        AlertCondition::CrossesAbove { target: 120. },
    )]);
    for chart in &mut rig.workspace.charts {
        BuiltIn::Ema.set_applied(&mut chart.indicators, true);
        BuiltIn::Ema.toggle_visible(&mut chart.indicators);
        *chart.drawings.shown_mut() = vec![rectangle(3, 0)];
        let id = chart
            .chart
            .add_pine_instance(Some("saved".into()), "Saved", "plot(close)");
        chart.chart.set_pine_visible(id, false);
    }
    rig.chart_mut(second).chart.set_legend_collapsed(true);
    let scripts = rig.chart_mut(second).chart.pine_instances().to_vec();
    let scale = rig.chart_mut(first).scale_mode;
    let steps = rig.workspace.history.steps();
    rig.workspace
        .start_legend_action(first, LegendAction::Clear);
    rig.workspace.finish_legend_action(false);
    assert_eq!(rig.workspace.history.steps(), steps);
    assert_eq!(legends::studies(rig.chart_mut(first)), 2);
    rig.workspace
        .start_legend_action(first, LegendAction::Clear);
    rig.workspace
        .context
        .legend_action
        .as_mut()
        .unwrap()
        .selection
        .set_selected(second, true);
    rig.workspace.finish_legend_action(true);
    assert_eq!(rig.workspace.history.steps(), steps + 1);
    for id in [first, second] {
        assert_eq!(legends::studies(rig.chart_mut(id)), 0);
        assert_eq!(rig.drawing_ids(id), [3]);
    }
    assert_eq!(legends::studies(rig.chart_mut(third)), 2);
    assert_eq!(rig.chart_mut(first).overlays.len(), 1);
    assert_eq!(rig.chart_mut(first).scale_mode, scale);
    assert_eq!(rig.workspace.context.alerts[0].id, 4);
    rig.workspace.undo(&rig.ctx);
    assert_eq!(
        rig.chart_mut(second).chart.pine_instances(),
        scripts.as_slice()
    );
    assert!(rig.chart_mut(second).chart.legend_collapsed());
    assert!(BuiltIn::Ema.hidden(&rig.chart_mut(first).indicators));
    rig.workspace.redo(&rig.ctx);
    assert_eq!(legends::studies(rig.chart_mut(first)), 0);
    assert_eq!(legends::studies(rig.chart_mut(second)), 0);
    assert_eq!(legends::studies(rig.chart_mut(third)), 2);
    rig.workspace
        .start_legend_action(third, LegendAction::Clear);
    rig.chart_mut(third).symbol = "XRPUSDT".into();
    rig.workspace.finish_legend_action(true);
    assert_eq!(
        legends::studies(rig.chart_mut(third)),
        2,
        "the selected market changed"
    );
}

#[test]
#[ignore = "Render the real legend menu and chart chooser with synthetic candles"]
fn gallery_of_legend_actions() {
    use crate::ui::render_tests::{Screen, gallery_dir};
    use crate::ui::theme;
    use chart::context::LegendAction;
    if gallery_dir().is_none() {
        return;
    }
    let _restore = theme::RestoreDefaultTheme;
    for (name, light, size, action) in [
        ("menu", false, vec2(1040., 600.), None),
        ("vrvp", false, vec2(1040., 600.), None),
        ("vrvp-style", false, vec2(950., 760.), None),
        ("vrvp-visibility", false, vec2(880., 540.), None),
        ("vrvp-dock", false, vec2(1120., 660.), None),
        ("vrvp-targets", true, vec2(800., 540.), None),
        ("vrvp-menu", false, vec2(1040., 600.), None),
        ("clear", false, vec2(1040., 600.), Some(LegendAction::Clear)),
        ("expand", true, vec2(800., 540.), Some(LegendAction::Expand)),
    ] {
        let Rig {
            mut workspace,
            mut host,
            ..
        } = Rig::new();
        let mut screen = Screen::new(size);
        if light {
            theme::apply(&screen.ctx, theme::AppTheme::Light);
        }
        screen
            .ctx
            .data_mut(|data| data.insert_temp(Id::unique("windows-edition-preview"), true));
        for (id, tf, dt) in [
            (1, Timeframe::MINUTE_1, 60_000),
            (2, Timeframe::MINUTE_15, 900_000),
            (3, Timeframe::DAY_1, 86_400_000),
        ] {
            let mut chart = Chart::blank(id, "DEMO", DataSource::Ibkr);
            chart.own_timeframe = Some(tf);
            chart.chart.set_market(chart.source, &chart.symbol, tf);
            chart.chart.set_visible_candles(74);
            chart.indicators.show_volume = true;
            chart.indicators.show_ema = true;
            let vrvp = name.starts_with("vrvp");
            chart.indicators.visible_volume_profile = vrvp;
            chart
                .chart
                .set_legend_collapsed(!vrvp && (id != 2 || light));
            let mut last = 110.;
            chart.candles = (0..160)
                .map(|i| {
                    let n = (i + id as i64 * 19) as f64;
                    let open = last;
                    last += 0.04 + (n / 2.75).sin() * 0.32 + (n * 9.1).cos() * 0.54;
                    let open_time = 1_782_777_600_000 + i * dt;
                    Kline {
                        open_time,
                        close_time: open_time + dt - 1,
                        open,
                        close: last,
                        high: open.max(last) + 0.16,
                        low: open.min(last) - 0.18,
                        volume: 3_000. + 8_500. * (n * 7.2).cos().abs(),
                    }
                })
                .collect();
            workspace.charts.push(chart);
        }
        workspace.focused = Some(1);
        workspace.columns = vec![
            ChartColumn::new(11, vec![1, 2]),
            ChartColumn::new(12, vec![3]),
        ];
        let frame = |workspace: &mut ChartWorkspace, paper: &mut PaperHost, screen: &mut Screen| {
            screen.run(vec![], |ui| {
                let window = ui.max_rect();
                let ctx = ui.ctx().clone();
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(theme::background()))
                    .show(ui, |ui| {
                        workspace.show_profile_dock(ui);
                        workspace.render_grid(ui, paper, window);
                    });
                let _ = workspace.show_context_ui(&ctx, paper);
            })
        };
        for _ in 0..3 {
            frame(&mut workspace, &mut host, &mut screen);
        }
        if matches!(
            name,
            "vrvp" | "vrvp-targets" | "vrvp-style" | "vrvp-visibility" | "vrvp-dock"
        ) {
            workspace.open_profile_settings(1);
            let editor = workspace.context.profile_editor.as_mut().unwrap();
            use crate::ui::workspace::studies::ProfilePage;
            editor.panel.page = match name {
                "vrvp-style" | "vrvp-dock" => ProfilePage::Style,
                "vrvp-visibility" => ProfilePage::Visibility,
                _ => ProfilePage::Inputs,
            };
            editor.panel.docked = name == "vrvp-dock";
            editor.strip.set_add(true);
        } else if let Some(action) = action {
            workspace.start_legend_action(1, action);
            workspace
                .context
                .legend_action
                .as_mut()
                .unwrap()
                .selection
                .set_selected(3, true);
        } else {
            let at = workspace.charts[0]
                .chart
                .legend_rects()
                .last()
                .unwrap()
                .left_bottom();
            workspace.open_context_menu(
                1,
                ContextRequest {
                    at,
                    target: if name == "vrvp-menu" {
                        Target::Indicator {
                            key: IndicatorKey::BuiltIn(BuiltIn::Vrvp),
                        }
                    } else {
                        Target::Legends
                    },
                    ..Rig::request(None, None)
                },
            );
        }
        for _ in 0..7 {
            frame(&mut workspace, &mut host, &mut screen);
        }
        let output = frame(&mut workspace, &mut host, &mut screen);
        screen.save(&format!("legend-{name}"), output);
    }
}

#[test]
fn remove_indicators_counts_and_takes_the_compared_markets_in_one_undo_step() {
    use local_charts_market_core::{DataSource, InstrumentId};
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    BuiltIn::Ema.set_applied(&mut rig.chart_mut(chart).indicators, true);
    let added = rig.workspace.add_overlay(
        chart,
        InstrumentId::new(DataSource::Binance, "ETHUSDT"),
        None,
    );
    assert!(matches!(
        added,
        Some(crate::model::overlay::AddOutcome::Added(_))
    ));
    // The menu counts both: the indicator and the compared market.
    let context = rig.open(chart, 100.0);
    let open = rig.workspace.context.menu.as_ref().expect("a menu is open");
    let facts = rig
        .workspace
        .context_facts(&rig.ctx, &open.context, &[])
        .expect("facts");
    assert_eq!(facts.indicators, 2);
    rig.run(context, Command::RemoveIndicators);
    assert_eq!(rig.workspace.context.confirm_remove_indicators, Some(chart));

    let steps = rig.workspace.history.steps();
    rig.workspace.remove_all_indicators(chart);
    assert_eq!(
        rig.workspace.history.steps(),
        steps + 1,
        "one step for both"
    );
    assert!(!BuiltIn::Ema.applied(&rig.chart_mut(chart).indicators));
    assert!(rig.chart_mut(chart).overlays.is_empty());
    rig.workspace.undo(&rig.ctx);
    assert!(BuiltIn::Ema.applied(&rig.chart_mut(chart).indicators));
    assert_eq!(rig.chart_mut(chart).overlays.len(), 1, "the market is back");
    rig.workspace.redo(&rig.ctx);
    assert!(rig.chart_mut(chart).overlays.is_empty());
}

#[test]
fn indicator_history_and_drawing_history_share_one_stack_in_order() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    rig.workspace
        .apply_drawing_commands(chart, vec![DrawingCommand::Add(rectangle(1, 0))]);
    rig.workspace
        .edit_built_ins(chart, |config| BuiltIn::Ema.set_applied(config, true));
    rig.workspace.undo(&rig.ctx);
    assert!(!BuiltIn::Ema.applied(&rig.chart_mut(chart).indicators));
    assert_eq!(rig.drawing_ids(chart), [1], "the drawing is still there");
    rig.workspace.undo(&rig.ctx);
    assert!(rig.drawing_ids(chart).is_empty());
}

#[test]
fn a_script_picked_from_the_plus_menu_is_applied_by_id_and_undo_takes_it_off() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    let script = NewScript::new(Some("saved-script".to_owned()), "Saved", "//@version=6");
    let added = rig.workspace.insert_script(chart, script);
    assert!(added.is_some());
    let instances = rig.chart_mut(chart).chart.pine_instances().to_vec();
    assert_eq!(instances[0].script_id.as_deref(), Some("saved-script"));
    rig.workspace.undo(&rig.ctx);
    assert!(rig.chart_mut(chart).chart.pine_instances().is_empty());
}

#[test]
fn removing_a_script_leaves_its_alert_subscriptions_and_source_alone() {
    // Only the chart's instance goes: the library and the subscription store are not touched by
    // removal (the host marks a subscription whose instance is gone as changed, silently).
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    rig.chart_mut(chart).chart.add_pine_instance(
        Some("saved-script".to_owned()),
        "Saved",
        "//@version=6",
    );
    let mut pane = rig.open(chart, 100.0);
    pane.target = Target::Pane { instance: 1 };
    rig.run(pane, Command::PaneRemove(1));
    assert!(rig.chart_mut(chart).chart.pine_instances().is_empty());
    rig.workspace.undo(&rig.ctx);
    let restored = rig.chart_mut(chart).chart.pine_instances().to_vec();
    assert_eq!(restored[0].script_id.as_deref(), Some("saved-script"));
}

#[test]
fn facts_count_what_the_menu_will_remove() {
    let mut rig = Rig::new().with_account();
    let chart = rig.chart("BTCUSDT", 100.0);
    {
        let chart = rig.chart_mut(chart);
        *chart.drawings.shown_mut() = vec![
            rectangle(1, 0),
            rectangle(2, 100),
            Drawing::Ruler {
                id: 3,
                a: Anchor {
                    time_ms: 0,
                    price: 1.0,
                },
                b: Anchor {
                    time_ms: 1,
                    price: 2.0,
                },
                pane: None,
            },
        ];
        BuiltIn::Ema.set_applied(&mut chart.indicators, true);
        chart.chart.add_pine_instance(None, "S", "//@version=6");
    }
    let context = rig.open(chart, 100.0);
    let facts = rig
        .workspace
        .context_facts(&rig.ctx, &context, &[])
        .expect("facts");
    assert_eq!(facts.drawings, 2, "the ruler is not a drawing");
    assert_eq!(facts.indicators, 2, "one built-in and one script");
    assert_eq!(facts.last_price, Some(100.0));
    assert_eq!(facts.paper, chart::context::PaperAccess::Available);
    assert!(!facts.replay);
}

#[test]
fn facts_follow_the_clicked_chart_in_a_multi_chart_workspace() {
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.0);
    let second = rig.chart("ETHUSDT", 50.0);
    *rig.chart_mut(first).drawings.shown_mut() = vec![rectangle(1, 0)];
    let context = rig.open(second, 50.0);
    let facts = rig
        .workspace
        .context_facts(&rig.ctx, &context, &[])
        .unwrap();
    assert_eq!(facts.drawings, 0);
    assert_eq!(facts.last_price, Some(50.0));
    let context = rig.open(first, 100.0);
    let facts = rig
        .workspace
        .context_facts(&rig.ctx, &context, &[])
        .unwrap();
    assert_eq!(facts.drawings, 1);
}

#[test]
fn alert_lines_are_this_charts_alerts_only() {
    use crate::model::alert::{AlertAsset, AlertCondition};
    let mut rig = Rig::new();
    let btc = rig.chart("BTCUSDT", 100.0);
    let eth = rig.chart("ETHUSDT", 50.0);
    let alert = |id: u64, symbol: &str| {
        let mut alert = PriceAlert::new(
            AlertAsset::new(
                InstrumentId::new(DataSource::Binance, symbol),
                symbol.to_owned(),
                symbol.to_owned(),
            ),
            AlertCondition::CrossesAbove { target: 120.0 },
            0,
        );
        alert.id = id;
        alert
    };
    rig.workspace
        .set_price_alerts(&[alert(1, "BTCUSDT"), alert(2, "ETHUSDT")]);
    rig.workspace.sync_context_panels();
    assert_eq!(rig.chart_mut(btc).chart.alert_line_ids(), [1]);
    assert_eq!(rig.chart_mut(eth).chart.alert_line_ids(), [2]);
}

#[test]
fn a_click_on_an_alerts_pill_opens_its_editor_with_the_price_selected() {
    use crate::model::alert::AlertCondition;
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    rig.workspace.set_price_alerts(&[alert_at(
        5,
        "BTCUSDT",
        AlertCondition::Crosses { target: 120.0 },
    )]);
    rig.chart_mut(chart).chart.queue_alert_edit(5);
    assert!(rig.workspace.apply_alert_moves().is_empty());
    for _ in 0..3 {
        let mut output = rig.ctx.run_ui(egui::RawInput::default(), |ui| {
            rig.workspace.show_alert_editor(ui.ctx());
        });
        output.textures_delta.clear();
    }
    let editor = rig.workspace.alerts.editor().expect("editor open");
    let field = egui::Id::unique("price-alert-target");
    assert!(rig.ctx.memory(|memory| memory.has_focus(field)));
    let state = egui::TextEdit::load_state(&rig.ctx, field).expect("the field's caret");
    let selected = state
        .cursor
        .char_range()
        .expect("a selection")
        .as_sorted_char_range();
    assert_eq!(
        selected.end - selected.start,
        egui::text::CharIndex(editor.draft.target.chars().count())
    );
    assert!(!editor.draft.is_new());
}

#[test]
fn the_alerts_colour_is_every_charts_and_is_saved() {
    use crate::model::chart::alert_look::{self, AlertLook};
    let mut rig = Rig::new();
    let red = AlertLook {
        color: Some([255, 0, 0, 255]),
    };
    let ctx = rig.ctx.clone();
    rig.workspace.change_alert_look(&ctx, red);
    assert_eq!(alert_look::active(), red);
    assert_eq!(lock(&rig.workspace.store).alert_look(), red);
    alert_look::set_active(AlertLook::DEFAULT);
}

/// Whether each chart shows its alert lines, in the layout's order.
fn alert_lines(workspace: &ChartWorkspace) -> Vec<bool> {
    workspace
        .charts
        .iter()
        .map(|chart| chart.chart.appearance().canvas.alert_lines)
        .collect()
}

/// Two charts, the first with its alert lines switched off from an alert's menu.
fn one_chart_without_alert_lines() -> (Rig, u64, ChartContext) {
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.0);
    rig.another_chart("BTCUSDT", 100.0);
    let alert = alert_at(
        5,
        "BTCUSDT",
        crate::model::alert::AlertCondition::Crosses { target: 120.0 },
    );
    rig.workspace.set_price_alerts(&[alert]);
    let mut context = rig.open(first, 120.0);
    context.target = Target::Alert { id: 5 };
    rig.run(context.clone(), Command::ToggleAxis(AxisOption::AlertLines));
    (rig, first, context)
}

#[test]
fn alert_lines_are_each_charts_through_undo_saving_reopening_a_restart_and_a_copy() {
    let (mut rig, first, _) = one_chart_without_alert_lines();
    let ctx = rig.ctx.clone();
    assert_eq!(alert_lines(&rig.workspace), [false, true]);
    rig.workspace.undo(&ctx);
    assert_eq!(alert_lines(&rig.workspace), [true, true]);
    rig.workspace.redo(&ctx);
    assert_eq!(alert_lines(&rig.workspace), [false, true]);

    assert!(rig.workspace.save_named("Mixed".to_owned(), None));
    let saved = rig.workspace.load_saved_views()[0].id;
    rig.workspace.request_new_layout(&ctx);
    assert_eq!(rig.workspace.charts.len(), 1);
    rig.workspace.mark_clean();
    rig.workspace.request_open_saved_view(saved, &ctx);
    assert_eq!(alert_lines(&rig.workspace), [false, true]);

    let row = serde_json::to_string(&rig.workspace.persisted()).expect("encode");
    let restarted = ChartWorkspace::restored(
        serde_json::from_str(&row).expect("decode"),
        rig.workspace.watchlist.clone(),
        rig.workspace.quote_book.clone(),
        rig.workspace.quote_coordinator.clone(),
        rig.workspace.store.clone(),
        &ctx,
    );
    assert_eq!(alert_lines(&restarted), [false, true]);

    rig.workspace.duplicate_chart(first, &ctx);
    assert_eq!(alert_lines(&rig.workspace), [false, true, false]);
}

#[test]
fn a_template_carries_the_alert_lines_and_leaves_the_other_charts_alone() {
    use crate::model::chart::template::ApplyScope;
    use crate::store::chart::template::ChartTemplateStore;
    let (mut rig, first, _) = one_chart_without_alert_lines();
    let third = rig.chart("ETHUSDT", 50.0);
    let look = rig.chart_mut(first).chart.appearance();
    ChartTemplateStore::new(rig.workspace.store.clone())
        .save("Quiet", "", &look)
        .expect("saved");
    let templates = lock(&rig.workspace.store)
        .chart_templates_strict()
        .expect("read");
    rig.chart_mut(third)
        .chart
        .apply_template(&templates[0].appearance, ApplyScope::ColorsAndCanvas);
    assert_eq!(alert_lines(&rig.workspace), [false, true, false]);
}

#[test]
fn applying_the_alert_lines_changes_them_on_every_chart_and_nothing_else() {
    let (mut rig, first, context) = one_chart_without_alert_lines();
    let ctx = rig.ctx.clone();
    rig.chart("ETHUSDT", 50.0);
    let canvas = &mut rig.workspace.charts[1].chart.appearance_mut().canvas;
    canvas.scale_left = true;
    canvas.last_price_line = false;
    let before: Vec<_> = rig.workspace.charts.iter().map(Chart::persisted).collect();
    let steps = rig.workspace.history.steps();

    rig.run(context, Command::ApplyAxis(AxisOption::AlertLines));
    let (origin, change, targets) = rig.workspace.context.apply_targets.take().unwrap();
    assert_eq!(origin, first);
    rig.workspace
        .finish_preference_targets(origin, change, &targets);

    assert_eq!(alert_lines(&rig.workspace), [false, false, false]);
    for (chart, mut was) in rig.workspace.charts.iter().zip(before) {
        was.appearance.canvas.alert_lines = false;
        let (now, was) = (
            serde_json::to_value(chart.persisted()),
            serde_json::to_value(was),
        );
        assert_eq!(now.expect("encode"), was.expect("encode"));
    }
    // One step back for all of them.
    assert_eq!(rig.workspace.history.steps(), steps + 1);
    rig.workspace.undo(&ctx);
    assert_eq!(alert_lines(&rig.workspace), [false, true, true]);
}

#[test]
fn an_alert_deleted_while_its_menu_was_open_is_refused() {
    use crate::model::alert::{AlertAsset, AlertCondition};
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    let mut alert = PriceAlert::new(
        AlertAsset::new(
            InstrumentId::new(DataSource::Binance, "BTCUSDT"),
            "BTCUSDT".to_owned(),
            "BTCUSDT".to_owned(),
        ),
        AlertCondition::CrossesAbove { target: 120.0 },
        0,
    );
    alert.id = 5;
    rig.workspace.set_price_alerts(&[alert]);
    rig.workspace.open_context_menu(
        chart,
        ContextRequest {
            at: pos2(0.0, 0.0),
            time_ms: None,
            price: None,
            target: Target::Alert { id: 5 },
            button: None,
        },
    );
    let context = rig.workspace.context.menu.as_ref().unwrap().context.clone();
    rig.workspace.set_price_alerts(&[]);
    let actions = rig.run(context, Command::DeleteAlert(5));
    assert!(actions.is_empty(), "no delete was sent for a gone alert");
    assert!(rig.message().is_some_and(|(_, error)| error));
}

#[test]
fn pausing_and_deleting_an_alert_go_out_as_app_actions() {
    use crate::model::alert::{AlertAsset, AlertCondition, AlertState};
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    let mut alert = PriceAlert::new(
        AlertAsset::new(
            InstrumentId::new(DataSource::Binance, "BTCUSDT"),
            "BTCUSDT".to_owned(),
            "BTCUSDT".to_owned(),
        ),
        AlertCondition::CrossesAbove { target: 120.0 },
        0,
    );
    alert.id = 5;
    rig.workspace.set_price_alerts(&[alert]);
    rig.workspace.open_context_menu(
        chart,
        ContextRequest {
            at: pos2(0.0, 0.0),
            time_ms: None,
            price: None,
            target: Target::Alert { id: 5 },
            button: None,
        },
    );
    let context = rig.workspace.context.menu.as_ref().unwrap().context.clone();
    assert_eq!(
        rig.run(context.clone(), Command::ToggleAlert(5)),
        [WorkspaceAction::SetAlertState {
            id: 5,
            state: AlertState::Paused
        }]
    );
    let original = rig.workspace.context.alerts[0].clone();
    assert_eq!(
        rig.run(context, Command::DeleteAlert(5)),
        [WorkspaceAction::DeleteAlert(Box::new(original))]
    );
}

fn alert_at(id: u64, symbol: &str, condition: crate::model::alert::AlertCondition) -> PriceAlert {
    use crate::model::alert::AlertAsset;
    let mut alert = PriceAlert::new(
        AlertAsset::new(
            InstrumentId::new(DataSource::Binance, symbol),
            symbol.to_owned(),
            symbol.to_owned(),
        ),
        condition,
        0,
    );
    alert.id = id;
    alert
}

/// Drops alert `id`'s tag on `price` and returns what the workspace queues.
fn drop_alert(rig: &mut Rig, chart: u64, id: u64, price: f64) -> Vec<WorkspaceAction> {
    rig.chart_mut(chart).chart.queue_alert_move(id, price);
    rig.workspace.apply_alert_moves()
}

fn moved(action: &WorkspaceAction) -> (&PriceAlert, Option<f64>) {
    match action {
        WorkspaceAction::MoveAlert { alert, baseline } => (alert, *baseline),
        other => panic!("not a move: {other:?}"),
    }
}

#[test]
fn dropping_an_alert_tag_saves_it_at_the_new_level_on_the_side_it_now_watches() {
    use crate::model::alert::{AlertCondition, AlertState};
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    let mut paused = alert_at(2, "BTCUSDT", AlertCondition::CrossesAbove { target: 130.0 });
    paused.state = AlertState::Paused;
    paused.note = "keep".to_owned();
    rig.workspace.set_price_alerts(&[
        alert_at(1, "BTCUSDT", AlertCondition::CrossesAbove { target: 120.0 }),
        paused,
    ]);

    // Dragged below the market, an alert that waited for a rise now waits for a fall, and is
    // armed from where the market is.
    let actions = drop_alert(&mut rig, chart, 1, 90.0);
    let [action] = actions.as_slice() else {
        panic!("{actions:?}")
    };
    let (alert, baseline) = moved(action);
    assert_eq!(
        alert.condition,
        AlertCondition::CrossesBelow { target: 90.0 }
    );
    assert_eq!(baseline, Some(100.0));

    // A paused alert stays paused, and nothing else about it changes.
    let actions = drop_alert(&mut rig, chart, 2, 140.0);
    let (alert, _) = moved(&actions[0]);
    assert_eq!(
        alert.condition,
        AlertCondition::CrossesAbove { target: 140.0 }
    );
    assert_eq!(alert.state, AlertState::Paused);
    assert_eq!(alert.note, "keep");
}

#[test]
fn dropping_a_crossing_alert_moves_its_level_and_keeps_it_crossing() {
    use crate::model::alert::AlertCondition;
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    rig.workspace.set_price_alerts(&[alert_at(
        1,
        "BTCUSDT",
        AlertCondition::Crosses { target: 120.0 },
    )]);
    let actions = drop_alert(&mut rig, chart, 1, 90.0);
    let (alert, baseline) = moved(&actions[0]);
    assert_eq!(alert.condition, AlertCondition::Crosses { target: 90.0 });
    assert_eq!(baseline, Some(100.0));
}

#[test]
fn a_drop_on_the_same_level_or_on_a_percentage_alert_saves_nothing() {
    use crate::model::alert::AlertCondition;
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    rig.workspace.set_price_alerts(&[
        alert_at(1, "BTCUSDT", AlertCondition::CrossesAbove { target: 120.0 }),
        alert_at(2, "BTCUSDT", AlertCondition::rises_by(10.0, 100.0)),
        alert_at(3, "ETHUSDT", AlertCondition::CrossesAbove { target: 5.0 }),
    ]);
    assert!(drop_alert(&mut rig, chart, 1, 120.0).is_empty());
    assert!(drop_alert(&mut rig, chart, 2, 130.0).is_empty());
    // Another market's alert is not this chart's to move.
    assert!(drop_alert(&mut rig, chart, 3, 6.0).is_empty());
    assert!(drop_alert(&mut rig, chart, 99, 6.0).is_empty());
}

#[test]
fn an_alert_in_another_currency_is_saved_in_that_currency() {
    use crate::model::alert::{AlertCondition, AlertCurrency};
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    let mut euro = alert_at(1, "BTCUSDT", AlertCondition::CrossesAbove { target: 108.0 });
    euro.unit = crate::model::alert::PriceUnit::Converted(AlertCurrency::Eur);
    rig.workspace.set_price_alerts(&[euro]);

    // Without a rate there is no level to save, and the user is told.
    assert!(drop_alert(&mut rig, chart, 1, 120.0).is_empty());
    assert_eq!(rig.message().map(|(_, error)| error), Some(true));

    rig.workspace
        .set_alert_fx_rates(&std::collections::HashMap::from([(
            AlertCurrency::Eur,
            0.9,
        )]));
    let actions = drop_alert(&mut rig, chart, 1, 130.0);
    let (alert, baseline) = moved(&actions[0]);
    // 130 USD at 0.9 is 117 EUR without the float noise 130 * 0.9 carries.
    assert_eq!(
        alert.condition,
        AlertCondition::CrossesAbove { target: 117.0 }
    );
    assert_eq!(
        alert.unit,
        crate::model::alert::PriceUnit::Converted(AlertCurrency::Eur)
    );
    assert_eq!(baseline, Some(90.0));
}

#[test]
fn an_alert_cannot_be_moved_during_replay() {
    use crate::model::alert::AlertCondition;
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    rig.workspace.set_price_alerts(&[alert_at(
        1,
        "BTCUSDT",
        AlertCondition::CrossesAbove { target: 120.0 },
    )]);
    rig.workspace.replay.start(
        3 * 86_400_000,
        "BTCUSDT",
        (0..10).map(|i| i * 86_400_000).collect(),
        None,
    );
    assert!(drop_alert(&mut rig, chart, 1, 90.0).is_empty());
    assert_eq!(rig.message().map(|(_, error)| error), Some(true));
}

#[test]
fn the_tags_of_a_replayed_chart_are_not_draggable() {
    use crate::model::alert::AlertCondition;
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    rig.workspace.set_price_alerts(&[alert_at(
        1,
        "BTCUSDT",
        AlertCondition::CrossesAbove { target: 120.0 },
    )]);
    rig.workspace.sync_context_panels();
    assert!(rig.chart_mut(chart).chart.alert_lines_editable());
    rig.workspace.replay.start(
        3 * 86_400_000,
        "BTCUSDT",
        (0..10).map(|i| i * 86_400_000).collect(),
        None,
    );
    rig.workspace.sync_context_panels();
    assert!(!rig.chart_mut(chart).chart.alert_lines_editable());
}

#[test]
fn a_menu_names_a_market_as_its_chart_does() {
    let mut rig = Rig::new();
    let formula = InstrumentId::new(DataSource::Formula, "BINANCE:ETHUSDT/BINANCE:BTCUSDT");
    let chart = rig.workspace.add_chart_for(&formula, &rig.ctx).chart_id;
    rig.chart_mut(chart).candles = (0..10).map(|index| kline(index, 0.03)).collect();
    let context = rig.open(chart, 0.03);
    assert_eq!(context.symbol, formula.symbol);
    assert_eq!(context.title, "ETHUSDT/BTCUSDT");
}

#[test]
fn the_menu_built_for_a_snapshot_matches_its_chart() {
    let mut rig = Rig::new().with_account();
    let chart = rig.chart("BTCUSDT", 100.0);
    let context = rig.open(chart, 120.0);
    let facts = rig
        .workspace
        .context_facts(&rig.ctx, &context, &[])
        .unwrap();
    let entries = chart::context::menu(&context, &facts);
    let labels: Vec<String> = entries
        .iter()
        .filter_map(|entry| match entry {
            chart::context::Entry::Item(item) => Some(item.label.clone()),
            chart::context::Entry::Separator | chart::context::Entry::Heading(_) => None,
        })
        .collect();
    assert_eq!(labels[0], "Reset chart view");
    assert_eq!(labels[1], "Auto (fits data to screen)");
    assert_eq!(labels[2], "Copy price 120.00");
    assert!(
        labels
            .iter()
            .any(|label| label.starts_with("Add alert on BTCUSDT"))
    );
    assert!(
        labels
            .iter()
            .any(|label| label.starts_with("Sell") && label.ends_with("limit"))
    );
    assert!(
        labels
            .iter()
            .any(|label| label.starts_with("Buy") && label.ends_with("stop"))
    );
}

#[test]
fn the_template_list_is_read_once_when_a_background_menu_opens() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    rig.open(chart, 100.0);
    let templates = &rig.workspace.context.menu.as_ref().unwrap().templates;
    assert!(
        templates.len() >= 5,
        "the presets are always offered: {}",
        templates.len()
    );
    // An axis menu has no template submenu to fill.
    rig.workspace.open_context_menu(
        chart,
        ContextRequest {
            at: pos2(0.0, 0.0),
            time_ms: None,
            price: Some(1.0),
            target: Target::PriceAxis,
            button: None,
        },
    );
    assert!(
        rig.workspace
            .context
            .menu
            .as_ref()
            .unwrap()
            .templates
            .is_empty()
    );
}

fn tree_rig() -> (Rig, u64) {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    *rig.chart_mut(chart).drawings.shown_mut() = vec![rectangle(1, 100), rectangle(2, 200)];
    (rig, chart)
}

#[test]
fn the_tree_hides_and_shows_a_drawing_and_undo_reverts_it() {
    use crate::ui::chart::object_tree::TreeAction;
    let (mut rig, chart) = tree_rig();
    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::SetShown(vec![1], false));
    assert!(rig.chart_mut(chart).drawings[0].hidden());
    assert!(!rig.chart_mut(chart).drawings[1].hidden());
    assert_eq!(rig.workspace.history.steps(), 1);
    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::SetShown(vec![1], true));
    assert!(!rig.chart_mut(chart).drawings[0].hidden());
    rig.workspace.undo(&rig.ctx);
    assert!(rig.chart_mut(chart).drawings[0].hidden());
}

#[test]
fn the_tree_locks_and_unlocks_a_drawing() {
    use crate::ui::chart::object_tree::TreeAction;
    let (mut rig, chart) = tree_rig();
    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::SetLocked(vec![2], true));
    assert!(rig.chart_mut(chart).drawings[1].locked());
    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::SetLocked(vec![2], false));
    assert!(!rig.chart_mut(chart).drawings[1].locked());
}

#[test]
fn the_tree_deletes_a_drawing_undoably_and_never_a_locked_one() {
    use crate::model::chart::object_tree::Key as TreeKey;
    use crate::ui::chart::object_tree::TreeAction;
    let (mut rig, chart) = tree_rig();
    rig.workspace.tools.select(chart, vec![1, 2]);
    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::Delete(TreeKey::Drawing(1)));
    assert_eq!(rig.drawing_ids(chart), [2]);
    assert_eq!(
        rig.workspace.tools.selection().cloned(),
        Some((chart, vec![2])),
        "the deleted drawing leaves the selection"
    );
    rig.workspace.undo(&rig.ctx);
    assert_eq!(rig.drawing_ids(chart), [1, 2]);

    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::SetLocked(vec![2], true));
    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::Delete(TreeKey::Drawing(2)));
    assert_eq!(rig.drawing_ids(chart), [1, 2], "a locked drawing stays");
}

/// A chart with ETHUSDT compared on it: the overlay's id.
fn compared(rig: &mut Rig, chart: u64) -> crate::model::overlay::OverlayId {
    compared_market(rig, chart, "ETHUSDT")
}

fn compared_market(rig: &mut Rig, chart: u64, symbol: &str) -> crate::model::overlay::OverlayId {
    use local_charts_market_core::{DataSource, InstrumentId};
    match rig
        .workspace
        .add_overlay(chart, InstrumentId::new(DataSource::Binance, symbol), None)
    {
        Some(crate::model::overlay::AddOutcome::Added(id)) => id,
        other => panic!("the overlay was not added: {other:?}"),
    }
}

#[test]
fn the_tree_hides_and_removes_a_compared_market_and_undo_restores_it() {
    use crate::model::chart::object_tree::Key as TreeKey;
    use crate::ui::chart::object_tree::TreeAction;
    let (mut rig, chart) = tree_rig();
    let id = compared(&mut rig, chart);
    let visible = |rig: &mut Rig| {
        rig.chart_mut(chart)
            .overlays
            .get(id)
            .map(|overlay| overlay.visible)
    };
    let before = rig.workspace.history.steps();
    rig.workspace.apply_tree_action(
        &rig.ctx,
        chart,
        TreeAction::ToggleShown(TreeKey::Overlay(id)),
    );
    assert_eq!(visible(&mut rig), Some(false));
    assert_eq!(rig.workspace.history.steps(), before + 1, "one undo step");
    rig.workspace.undo(&rig.ctx);
    assert_eq!(visible(&mut rig), Some(true));

    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::Delete(TreeKey::Overlay(id)));
    assert_eq!(visible(&mut rig), None, "removed");
    rig.workspace.undo(&rig.ctx);
    assert_eq!(visible(&mut rig), Some(true), "and back");
}

#[test]
fn the_tree_opens_the_compare_page_for_a_compared_market_and_leaves_the_drawing_selection() {
    use crate::model::chart::object_tree::Key as TreeKey;
    use crate::ui::chart::object_tree::TreeAction;
    use crate::ui::chart::settings::Tab;
    let (mut rig, chart) = tree_rig();
    let id = compared(&mut rig, chart);
    rig.workspace.tools.select(chart, vec![2]);
    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::Select(TreeKey::Overlay(id)));
    assert_eq!(
        rig.workspace.tools.selection().cloned(),
        Some((chart, vec![2]))
    );
    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::Settings(TreeKey::Overlay(id)));
    assert_eq!(rig.workspace.settings_chart, Some(chart));
    assert_eq!(rig.workspace.settings_state.tab, Tab::Overlays);
}

#[test]
fn the_tree_selects_a_drawing_as_the_charts_one_selection() {
    use crate::ui::chart::object_tree::TreeAction;
    let (mut rig, chart) = tree_rig();
    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::Pick(vec![2]));
    assert_eq!(
        rig.workspace.tools.selection().cloned(),
        Some((chart, vec![2]))
    );
}

#[test]
fn the_tree_reorders_drawings_in_the_stack() {
    use crate::ui::chart::object_tree::TreeAction;
    let (mut rig, chart) = tree_rig();
    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::Reorder(1, 1));
    assert_eq!(rig.drawing_ids(chart), [2, 1]);
    rig.workspace.undo(&rig.ctx);
    assert_eq!(rig.drawing_ids(chart), [1, 2]);
}

#[test]
fn a_drawing_dragged_in_the_tree_moves_in_the_stack_in_one_undo_step() {
    use crate::model::drawings::groups::{Item, Place};
    use crate::ui::chart::object_tree::TreeAction;
    let (mut rig, chart) = tree_rig();
    // A drawing from a newer version sits between the rows: it is listed, and an `Unreadable`
    // counts as id 0 here, but it holds its place in the stored list like any other.
    *rig.chart_mut(chart).drawings.shown_mut() = vec![
        rectangle(1, 100),
        Drawing::Unreadable(serde_json::json!({"Spiral": {"id": 9}})),
        rectangle(2, 200),
        rectangle(3, 300),
    ];
    let drag = |rig: &mut Rig, id, place| {
        rig.workspace.apply_tree_action(
            &rig.ctx,
            chart,
            TreeAction::Move {
                items: vec![Item::Drawing(id)],
                place,
            },
        );
    };
    // The tree runs topmost first, so below a row is behind it.
    drag(&mut rig, 3, Place::Below(Item::Drawing(1)));
    assert_eq!(rig.drawing_ids(chart), [3, 1, 0, 2]);
    drag(&mut rig, 3, Place::Above(Item::Drawing(2)));
    assert_eq!(rig.drawing_ids(chart), [1, 0, 2, 3]);
    assert_eq!(rig.workspace.history.steps(), 2, "one undo step each");
    rig.workspace.undo(&rig.ctx);
    assert_eq!(rig.drawing_ids(chart), [3, 1, 0, 2]);
    // Where it already is, or beside a drawing that is not there, is nothing.
    let steps = rig.workspace.history.steps();
    drag(&mut rig, 1, Place::Above(Item::Drawing(3)));
    drag(&mut rig, 1, Place::Above(Item::Drawing(77)));
    assert_eq!(rig.drawing_ids(chart), [3, 1, 0, 2]);
    assert_eq!(rig.workspace.history.steps(), steps);
}

#[test]
fn the_tree_groups_renames_moves_and_deletes_a_selection() {
    use crate::model::chart::object_tree::Key as TreeKey;
    use crate::model::drawings::groups::{self, Item, Place};
    use crate::ui::chart::object_tree::TreeAction;
    let (mut rig, chart) = tree_rig();
    *rig.chart_mut(chart).drawings.shown_mut() =
        vec![rectangle(1, 100), rectangle(2, 200), rectangle(3, 300)];
    let act = |rig: &mut Rig, action| rig.workspace.apply_tree_action(&rig.ctx, chart, action);
    let names = |rig: &mut Rig| {
        rig.chart_mut(chart)
            .drawings
            .iter()
            .map(|drawing| {
                let filing = drawing.filing().unwrap();
                let path: Vec<&str> = filing.groups.iter().map(|g| g.name.as_str()).collect();
                format!("{}:{}", drawing.id(), path.join("/"))
            })
            .collect::<Vec<_>>()
    };

    act(&mut rig, TreeAction::Pick(vec![1, 3]));
    act(
        &mut rig,
        TreeAction::Group(vec![Item::Drawing(3), Item::Drawing(1)]),
    );
    assert_eq!(names(&mut rig), ["2:", "1:Group 1", "3:Group 1"]);
    assert_eq!(
        rig.workspace.tools.selected_on(chart),
        [3, 1],
        "the new group is selected"
    );

    let id = rig.chart_mut(chart).drawings[2].filing().unwrap().groups[0].id;
    act(
        &mut rig,
        TreeAction::Rename(TreeKey::Group(id), "Levels".into()),
    );
    act(
        &mut rig,
        TreeAction::Move {
            items: vec![Item::Drawing(2)],
            place: Place::Into(id),
        },
    );
    assert_eq!(names(&mut rig), ["1:Levels", "3:Levels", "2:Levels"]);
    act(
        &mut rig,
        TreeAction::Rename(TreeKey::Drawing(2), " High ".into()),
    );
    assert_eq!(
        rig.chart_mut(chart).drawings[2].filing().unwrap().name,
        "High"
    );

    // Hiding and locking a group is hiding and locking all of it, in one step each.
    let members = groups::group(&groups::build(&rig.chart_mut(chart).drawings), id)
        .unwrap()
        .members();
    let steps = rig.workspace.history.steps();
    act(&mut rig, TreeAction::SetShown(members.clone(), false));
    assert!(rig.chart_mut(chart).drawings.iter().all(Drawing::hidden));
    assert_eq!(rig.workspace.history.steps(), steps + 1);

    act(&mut rig, TreeAction::SetLocked(vec![1], true));
    // With a locked drawing among them, nothing goes until the question is answered.
    act(&mut rig, TreeAction::DeleteDrawings(members.clone()));
    assert_eq!(rig.drawing_ids(chart), [1, 3, 2]);
    assert!(rig.workspace.tools.has_dialog());
    rig.workspace.answer_locked_removal(false);
    assert_eq!(rig.drawing_ids(chart), [1], "the locked drawing is kept");
    assert!(!rig.workspace.tools.has_dialog());
    rig.workspace.undo(&rig.ctx);
    assert_eq!(rig.drawing_ids(chart), [1, 3, 2]);

    // "Yes, remove them" with "Don't show again" is not asked a second time.
    act(&mut rig, TreeAction::DeleteDrawings(members.clone()));
    rig.workspace
        .tools
        .locked_removal
        .as_mut()
        .unwrap()
        .remember = true;
    rig.workspace.answer_locked_removal(true);
    assert!(rig.drawing_ids(chart).is_empty());
    rig.workspace.undo(&rig.ctx);
    act(&mut rig, TreeAction::DeleteDrawings(members));
    assert!(!rig.workspace.tools.has_dialog());
    assert!(rig.drawing_ids(chart).is_empty());
}

#[test]
fn a_group_just_made_is_listed_open() {
    use crate::ui::chart::object_tree::TreeAction;
    let (mut rig, chart) = tree_rig();
    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::Pick(vec![1, 2]));
    rig.workspace.apply_tree_action(
        &rig.ctx,
        chart,
        TreeAction::Group(vec![
            crate::model::drawings::groups::Item::Drawing(2),
            crate::model::drawings::groups::Item::Drawing(1),
        ]),
    );
    let id = rig.chart_mut(chart).drawings[0].filing().unwrap().groups[0].id;
    assert!(rig.workspace.context.tree.opened.contains(&id));
}

#[test]
fn the_tree_follows_the_chart_being_worked_on() {
    let mut rig = Rig::new();
    let first = rig.chart("BTCUSDT", 100.0);
    let second = rig.chart("ETHUSDT", 100.0);
    rig.workspace.focus_chart(first);
    rig.workspace.toggle_object_tree();
    assert_eq!(rig.workspace.context.tree_chart, Some(first));
    rig.workspace.focus_chart(second);
    rig.workspace.sync_context_panels();
    assert_eq!(rig.workspace.context.tree_chart, Some(second));
    rig.workspace.toggle_object_tree();
    assert_eq!(rig.workspace.context.tree_chart, None);
}

#[test]
fn a_drop_in_the_tree_reorders_compared_markets_and_undo_restores_the_order() {
    use crate::model::chart::object_tree::Key as TreeKey;
    use crate::ui::chart::object_tree::TreeAction;
    let (mut rig, chart) = tree_rig();
    let eth = compared_market(&mut rig, chart, "ETHUSDT");
    let sol = compared_market(&mut rig, chart, "SOLUSDT");
    let doge = compared_market(&mut rig, chart, "DOGEUSDT");
    let order = |rig: &mut Rig| {
        rig.chart_mut(chart)
            .overlays
            .iter()
            .map(|overlay| overlay.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(order(&mut rig), [eth, sol, doge]);
    let before = rig.workspace.history.steps();
    rig.workspace.apply_tree_action(
        &rig.ctx,
        chart,
        TreeAction::Drop {
            key: TreeKey::Overlay(doge),
            over: TreeKey::Overlay(eth),
        },
    );
    assert_eq!(order(&mut rig), [doge, eth, sol]);
    assert_eq!(rig.workspace.history.steps(), before + 1);
    rig.workspace.undo(&rig.ctx);
    assert_eq!(order(&mut rig), [eth, sol, doge]);
    // A drop onto a row of another kind changes nothing.
    rig.workspace.apply_tree_action(
        &rig.ctx,
        chart,
        TreeAction::Drop {
            key: TreeKey::Overlay(doge),
            over: TreeKey::Drawing(1),
        },
    );
    assert_eq!(order(&mut rig), [eth, sol, doge]);
}

#[test]
fn a_drop_in_the_tree_reorders_scripts_and_undo_restores_the_order() {
    use crate::model::chart::object_tree::Key as TreeKey;
    use crate::ui::chart::object_tree::TreeAction;
    let (mut rig, chart) = tree_rig();
    {
        let card = rig.chart_mut(chart);
        BuiltIn::Ema.set_applied(&mut card.indicators, true);
        for name in ["One", "Two", "Three"] {
            card.chart.add_pine_instance(None, name, "//@version=6");
        }
    }
    let order = |rig: &mut Rig| {
        rig.chart_mut(chart)
            .chart
            .pine_instances()
            .iter()
            .map(|script| script.id)
            .collect::<Vec<_>>()
    };
    let script = |id| TreeKey::Indicator(IndicatorKey::Script(id));
    assert_eq!(order(&mut rig), [1, 2, 3]);
    rig.workspace.apply_tree_action(
        &rig.ctx,
        chart,
        TreeAction::Drop {
            key: script(1),
            over: script(3),
        },
    );
    assert_eq!(order(&mut rig), [2, 3, 1]);
    rig.workspace.undo(&rig.ctx);
    assert_eq!(order(&mut rig), [1, 2, 3]);
    // Onto a built-in indicator, onto itself: no move and no undo step.
    let steps = rig.workspace.history.steps();
    for over in [
        TreeKey::Indicator(IndicatorKey::BuiltIn(BuiltIn::Ema)),
        script(1),
    ] {
        rig.workspace.apply_tree_action(
            &rig.ctx,
            chart,
            TreeAction::Drop {
                key: script(1),
                over,
            },
        );
    }
    assert_eq!(order(&mut rig), [1, 2, 3]);
    assert_eq!(rig.workspace.history.steps(), steps);
}

#[test]
fn the_tree_hides_and_removes_indicators_and_scripts() {
    use crate::model::chart::object_tree::Key as TreeKey;
    use crate::ui::chart::object_tree::TreeAction;
    let (mut rig, chart) = tree_rig();
    {
        let card = rig.chart_mut(chart);
        BuiltIn::Ema.set_applied(&mut card.indicators, true);
        card.chart
            .add_pine_instance(None, "My script", "//@version=6");
    }
    let ema = TreeKey::Indicator(IndicatorKey::BuiltIn(BuiltIn::Ema));
    let script = TreeKey::Indicator(IndicatorKey::Script(1));

    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::ToggleShown(ema));
    assert!(BuiltIn::Ema.hidden(&rig.chart_mut(chart).indicators));
    assert!(
        BuiltIn::Ema.applied(&rig.chart_mut(chart).indicators),
        "hidden is not removed"
    );
    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::ToggleShown(script));
    assert!(!rig.chart_mut(chart).chart.pine_instances()[0].visible);

    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::Delete(script));
    assert!(rig.chart_mut(chart).chart.pine_instances().is_empty());
    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::Delete(ema));
    assert!(!BuiltIn::Ema.applied(&rig.chart_mut(chart).indicators));
    // Both removals undo, newest first.
    rig.workspace.undo(&rig.ctx);
    assert!(BuiltIn::Ema.applied(&rig.chart_mut(chart).indicators));
    rig.workspace.undo(&rig.ctx);
    assert_eq!(rig.chart_mut(chart).chart.pine_instances().len(), 1);
}

#[test]
fn the_tree_can_delete_a_drawing_from_a_newer_version_and_nothing_else_touches_it() {
    use crate::model::chart::object_tree::Key as TreeKey;
    use crate::ui::chart::object_tree::TreeAction;
    let (mut rig, chart) = tree_rig();
    let future = Drawing::Unreadable(serde_json::json!({"Spiral": {"id": 40, "blob": [1, 2]}}));
    rig.chart_mut(chart)
        .drawings
        .shown_mut()
        .push(future.clone());
    let stored = |rig: &mut Rig| -> Vec<u64> {
        rig.chart_mut(chart)
            .drawings
            .iter()
            .map(Drawing::stored_id)
            .collect()
    };
    assert_eq!(stored(&mut rig), [1, 2, 40]);
    // Hiding, locking and restyling find nothing to change in it, and it stays exactly as it was.
    for action in [
        TreeAction::SetShown(vec![40], false),
        TreeAction::SetLocked(vec![40], true),
        TreeAction::Settings(TreeKey::Drawing(40)),
        TreeAction::Reorder(40, 1),
    ] {
        rig.workspace.apply_tree_action(&rig.ctx, chart, action);
    }
    assert_eq!(rig.chart_mut(chart).drawings[2], future);
    assert!(!rig.workspace.history.can_undo(), "no change, no undo step");
    // Deleting it works, and undoes.
    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::Delete(TreeKey::Drawing(40)));
    assert_eq!(stored(&mut rig), [1, 2]);
    rig.workspace.undo(&rig.ctx);
    assert_eq!(stored(&mut rig), [1, 2, 40]);
    assert_eq!(
        rig.chart_mut(chart).drawings[2],
        future,
        "restored untouched"
    );
}

#[test]
fn a_tree_action_for_a_closed_chart_does_nothing() {
    use crate::model::chart::object_tree::Key as TreeKey;
    use crate::ui::chart::object_tree::TreeAction;
    let (mut rig, chart) = tree_rig();
    rig.workspace
        .charts
        .retain(|candidate| candidate.id != chart);
    rig.workspace
        .apply_tree_action(&rig.ctx, chart, TreeAction::Delete(TreeKey::Drawing(1)));
    assert!(!rig.workspace.history.can_undo());
}

/// The labels and enabled state of a menu built for `context`, the way the screen builds it.
fn menu_items(rig: &Rig, context: &ChartContext) -> Vec<(String, bool)> {
    let facts = rig
        .workspace
        .context_facts(&rig.ctx, context, &[])
        .expect("facts");
    chart::context::menu(context, &facts)
        .into_iter()
        .filter_map(|entry| match entry {
            chart::context::Entry::Item(item) => Some((item.label.clone(), item.is_enabled())),
            chart::context::Entry::Separator | chart::context::Entry::Heading(_) => None,
        })
        .collect()
}

#[test]
fn paste_is_greyed_until_drawings_are_copied_then_enabled() {
    let mut rig = Rig::new();
    let source = rig.chart("BTCUSDT", 100.0);
    let target = rig.chart("ETHUSDT", 50.0);
    *rig.chart_mut(source).drawings.shown_mut() = vec![rectangle(1, 1_000)];

    let context = rig.open(target, 50.0);
    let paste = |rig: &Rig, context: &ChartContext| {
        menu_items(rig, context)
            .into_iter()
            .find(|(label, _)| label == "Paste")
            .expect("a Paste entry")
            .1
    };
    assert!(!paste(&rig, &context), "nothing has been copied");

    // Copy from the drawing's menu or Cmd+C: either way it is the workspace's copy.
    rig.workspace.tools.select(source, vec![1]);
    rig.workspace.copy_selection(&rig.ctx);
    assert!(paste(&rig, &context), "a copy is waiting");

    // And it works from the menu: choosing Paste adds the drawing to the clicked chart.
    rig.run(context, Command::Paste);
    assert_eq!(rig.drawing_ids(target).len(), 1);
}

#[test]
fn a_copy_stays_available_to_every_chart_and_tab_sharing_the_context() {
    // The copy lives in the egui context the app shares, not in one workspace.
    let mut first = Rig::new();
    let source = first.chart("BTCUSDT", 100.0);
    *first.chart_mut(source).drawings.shown_mut() = vec![rectangle(1, 1_000)];
    first.workspace.tools.select(source, vec![1]);
    first.workspace.copy_selection(&first.ctx);

    let mut second = Rig::new();
    second.ctx = first.ctx.clone();
    let chart = second.chart("ETHUSDT", 50.0);
    let context = second.open(chart, 50.0);
    let enabled = menu_items(&second, &context)
        .into_iter()
        .any(|(label, enabled)| label == "Paste" && enabled);
    assert!(enabled);
}

#[test]
fn the_template_the_chart_wears_is_marked_current_in_the_menu() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    let store = rig.workspace.store.clone();
    let preset = rig
        .workspace
        .context
        .templates
        .entries(&store)
        .into_iter()
        .find(|entry| entry.built_in)
        .expect("a preset");

    let marked = |rig: &mut Rig| -> Vec<(u64, bool)> {
        rig.open(chart, 100.0);
        rig.workspace
            .context
            .menu
            .as_ref()
            .unwrap()
            .templates
            .iter()
            .map(|row| (row.id, row.current))
            .collect()
    };

    // Put another look on the chart, then give it the preset: only that one is current.
    let other = rig
        .workspace
        .context
        .templates
        .entries(&store)
        .into_iter()
        .filter(|entry| entry.built_in && entry.id != preset.id)
        .find(|entry| entry.appearance != preset.appearance)
        .expect("a preset with another look");
    let context = rig.open(chart, 100.0);
    rig.run(context, Command::ApplyTemplate(other.id));
    let before = marked(&mut rig);
    assert!(before.contains(&(other.id, true)));
    assert!(before.contains(&(preset.id, false)));

    let context = rig.open(chart, 100.0);
    rig.run(context, Command::ApplyTemplate(preset.id));
    let after = marked(&mut rig);
    assert!(after.contains(&(preset.id, true)));
    assert!(after.contains(&(other.id, false)));
    assert_eq!(
        after.iter().filter(|(_, current)| *current).count(),
        1,
        "{after:?}"
    );
}

// MARK: Post cards

const POST_LINK: &str = "https://x.com/degenview/status/1750000000000000000";
const OTHER_LINK: &str = "https://x.com/other/status/1750000000000000001";
const TRADINGVIEW_LINK: &str = "https://www.tradingview.com/chart/BTCUSD/AbCdEf12-A-sample-idea/";

fn card(tool: Tool, id: u64, link: &str) -> Drawing {
    let card = crate::model::annotation::link_card::LinkCard::new(
        crate::model::annotation::link_card::Link::parse(link).expect("a link"),
    );
    Drawing::build_with(
        tool,
        id,
        &[Anchor {
            time_ms: 1_000,
            price: 100.0,
        }],
        tool.default_style(),
        &crate::model::annotation::image_content::Content::Link(card),
    )
    .expect("a card")
}

fn card_of(rig: &mut Rig, chart: u64, id: u64) -> crate::model::annotation::link_card::LinkCard {
    match rig
        .chart_mut(chart)
        .drawings
        .iter()
        .find(|drawing| drawing.id() == id)
        .and_then(|drawing| drawing.geometry())
    {
        Some(crate::model::Geometry::Card { card, .. }) => card.clone(),
        other => panic!("not a card: {other:?}"),
    }
}

fn fetched_meta(title: &str) -> crate::model::annotation::link_card::LinkMeta {
    crate::model::annotation::link_card::LinkMeta {
        title: title.into(),
        author: "@degenview".into(),
        excerpt: "words".into(),
        fetched_at_ms: 5,
        ..Default::default()
    }
}

#[test]
fn pasting_a_link_on_an_empty_chart_does_not_arm_a_later_paste() {
    let mut rig = Rig::new();
    let chart = rig.chart("NVDA", 100.0);
    rig.chart_mut(chart).candles.clear();
    rig.workspace.paste_text(&rig.ctx, POST_LINK);
    assert!(rig.workspace.content.pending.is_none());
    assert!(!rig.workspace.content.place_now);
    assert_eq!(rig.workspace.tools.active_tool(), Tool::Cursor);
}

#[test]
fn a_pasted_link_waits_to_be_placed_in_the_middle_of_the_focused_chart() {
    use crate::model::annotation::image_content::Content;
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    rig.workspace.paste_text(&rig.ctx, POST_LINK);
    assert!(matches!(
        &rig.workspace.content.pending,
        Some(Content::Link(card)) if card.link.url() == POST_LINK
    ));
    assert!(rig.workspace.content.place_now);
    assert_eq!(rig.workspace.tools.active_tool(), Tool::Post);
    rig.workspace.content.pending = None;
    rig.workspace.tools.put_down();
    assert!(
        !rig.workspace.history.can_undo(),
        "a pending post has not been placed"
    );
    rig.workspace.paste_text(&rig.ctx, TRADINGVIEW_LINK);
    assert!(
        rig.workspace.content.pending.is_none()
            && rig.workspace.tools.active_tool() == Tool::Cursor,
        "only X links become cards"
    );
    assert_eq!(
        rig.chart_mut(chart).drawings.iter().next().unwrap().text(),
        TRADINGVIEW_LINK
    );
}

#[test]
fn a_card_opens_and_copies_its_link_only_when_asked() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    *rig.chart_mut(chart).drawings.shown_mut() = vec![card(Tool::Post, 1, POST_LINK)];
    assert!(rig.copied().is_empty());
    rig.workspace
        .link_requested(&rig.ctx, chart, 1, crate::ui::LinkRequest::Copy);
    assert_eq!(rig.copied(), [POST_LINK]);
    assert_eq!(rig.message(), Some(("Copied the link.".to_owned(), false)));
    rig.workspace
        .link_requested(&rig.ctx, chart, 1, crate::ui::LinkRequest::Open);
    let opened: Vec<String> = rig.ctx.output(|output| {
        output
            .commands
            .iter()
            .filter_map(|command| match command {
                OutputCommand::OpenUrl(open) => Some(open.url.clone()),
                _ => None,
            })
            .collect()
    });
    assert_eq!(opened, [POST_LINK]);
}

#[test]
fn the_replace_sheet_survives_the_frame_that_follows_while_the_tool_is_the_cursor() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    *rig.chart_mut(chart).drawings.shown_mut() = vec![card(Tool::Post, 1, POST_LINK)];
    rig.workspace.tools.put_down();
    rig.workspace
        .link_requested(&rig.ctx, chart, 1, crate::ui::LinkRequest::Replace);
    assert!(rig.workspace.content.links.sheet.is_some());
    let mut output = rig.ctx.run_ui(egui::RawInput::default(), |ui| {
        rig.workspace.tick_content(ui.ctx());
    });
    output.textures_delta.clear();
    assert!(
        rig.workspace.content.links.sheet.is_some(),
        "the sheet is still there"
    );
    // A sheet for a new post belongs to the Post tool and goes when it is put down.
    rig.workspace.content.links.start();
    let mut output = rig.ctx.run_ui(egui::RawInput::default(), |ui| {
        rig.workspace.tick_content(ui.ctx());
    });
    output.textures_delta.clear();
    assert!(rig.workspace.content.links.sheet.is_none());
}

#[test]
fn a_replaced_link_clears_the_old_preview_and_keeps_the_card() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    let mut fetched = card(Tool::Post, 1, POST_LINK);
    if let Some(crate::model::Geometry::Card { card, .. }) = fetched.geometry_mut() {
        card.meta = Some(fetched_meta("Old"));
    }
    *rig.chart_mut(chart).drawings.shown_mut() = vec![fetched];
    let other = crate::model::annotation::link_card::Link::parse(
        "https://x.com/other/status/1750000000000000001",
    )
    .unwrap();
    rig.workspace.link_chosen(other.clone(), Some((chart, 1)));
    let after = card_of(&mut rig, chart, 1);
    assert_eq!(after.link, other);
    assert_eq!(after.meta, None);
}

#[test]
fn a_preview_is_not_fetched_until_the_service_is_allowed() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    *rig.chart_mut(chart).drawings.shown_mut() = vec![card(Tool::Post, 1, POST_LINK)];
    rig.workspace
        .link_requested(&rig.ctx, chart, 1, crate::ui::LinkRequest::Fetch);
    assert!(
        rig.workspace.content.links.consent.is_some(),
        "it asks first"
    );
    assert!(
        rig.workspace.content.links.inbox.is_none(),
        "and contacts nobody"
    );
    assert!(!rig.workspace.previews_allowed());
    rig.workspace.allow_previews();
    assert!(rig.workspace.previews_allowed());
}

#[test]
fn a_placed_post_card_asks_for_its_preview_without_being_pressed() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    *rig.chart_mut(chart).drawings.shown_mut() = vec![card(Tool::Post, 1, POST_LINK)];
    rig.workspace.tools.select(chart, vec![1]);
    rig.workspace.preview_placed_card(&rig.ctx);
    // Not allowed yet: the one-time question comes first, and nothing is contacted.
    assert!(rig.workspace.content.links.consent.is_some());
    assert!(rig.workspace.content.links.inbox.is_none());
}

#[test]
fn a_card_that_already_has_its_preview_or_is_not_a_card_is_left_alone() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    let mut fetched = card(Tool::Post, 1, POST_LINK);
    if let Some(crate::model::Geometry::Card { card, .. }) = fetched.geometry_mut() {
        card.meta = Some(fetched_meta("Already"));
    }
    *rig.chart_mut(chart).drawings.shown_mut() = vec![fetched, rectangle(2, 5_000)];
    for ids in [vec![1], vec![2], vec![1, 2], vec![]] {
        rig.workspace.tools.select(chart, ids);
        rig.workspace.preview_placed_card(&rig.ctx);
        assert!(rig.workspace.content.links.consent.is_none());
        assert!(rig.workspace.content.links.inbox.is_none());
    }
    rig.workspace.tools.clear_selection();
    rig.workspace.preview_placed_card(&rig.ctx);
    assert!(rig.workspace.content.links.consent.is_none());
}

#[test]
fn the_choice_to_allow_previews_stays_on_this_mac() {
    use crate::sync::record::policy::{SettingPolicy, setting_policy};
    assert_eq!(
        setting_policy(crate::model::annotation::link_card::ContentPrefs::KEY),
        SettingPolicy::Local
    );
}

#[test]
fn a_fetched_preview_is_written_to_its_card_as_one_undo_step() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    *rig.chart_mut(chart).drawings.shown_mut() = vec![card(Tool::Post, 1, POST_LINK)];
    let (sender, receiver) = std::sync::mpsc::channel();
    rig.workspace.content.links.inbox = Some(receiver);
    sender
        .send(crate::workspace::drawing::links::Fetched {
            chart_id: chart,
            drawing_id: 1,
            link: crate::model::annotation::link_card::Link::parse(POST_LINK).unwrap(),
            result: Ok(fetched_meta("Developers")),
        })
        .unwrap();
    rig.workspace.take_fetched();
    assert_eq!(
        card_of(&mut rig, chart, 1).meta,
        Some(fetched_meta("Developers"))
    );
    assert_eq!(rig.workspace.history.steps(), 1);
    assert!(rig.workspace.content.links.inbox.is_none());
    rig.workspace.undo(&rig.ctx);
    assert_eq!(card_of(&mut rig, chart, 1).meta, None);
}

#[test]
fn a_preview_for_a_link_the_card_no_longer_has_is_dropped() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    *rig.chart_mut(chart).drawings.shown_mut() = vec![card(Tool::Post, 1, POST_LINK)];
    let (sender, receiver) = std::sync::mpsc::channel();
    rig.workspace.content.links.inbox = Some(receiver);
    sender
        .send(crate::workspace::drawing::links::Fetched {
            chart_id: chart,
            drawing_id: 1,
            link: crate::model::annotation::link_card::Link::parse(
                "https://x.com/other/status/1750000000000000001",
            )
            .unwrap(),
            result: Ok(fetched_meta("Not this one")),
        })
        .unwrap();
    rig.workspace.take_fetched();
    assert_eq!(card_of(&mut rig, chart, 1).meta, None);
    assert!(!rig.workspace.history.can_undo());
}

#[test]
fn a_failed_fetch_says_why_and_leaves_the_card_alone() {
    use crate::service::annotation::link_fetch::FetchError;
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    *rig.chart_mut(chart).drawings.shown_mut() = vec![card(Tool::Post, 1, POST_LINK)];
    let (sender, receiver) = std::sync::mpsc::channel();
    rig.workspace.content.links.inbox = Some(receiver);
    sender
        .send(crate::workspace::drawing::links::Fetched {
            chart_id: chart,
            drawing_id: 1,
            link: crate::model::annotation::link_card::Link::parse(POST_LINK).unwrap(),
            result: Err(FetchError::Unavailable),
        })
        .unwrap();
    rig.workspace.take_fetched();
    assert_eq!(
        rig.message(),
        Some((FetchError::Unavailable.message(), true))
    );
    assert_eq!(card_of(&mut rig, chart, 1).meta, None);
    assert!(!rig.workspace.history.can_undo());
}

#[test]
fn replacing_the_link_of_a_card_drops_the_preview_of_the_old_one() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    let mut drawing = card(Tool::Post, 1, POST_LINK);
    if let Some(crate::model::Geometry::Card { card, .. }) = drawing.geometry_mut() {
        card.meta = Some(fetched_meta("Old"));
        card.size = [400.0, 200.0];
    }
    *rig.chart_mut(chart).drawings.shown_mut() = vec![drawing];
    let other = crate::model::annotation::link_card::Link::parse(
        "https://x.com/other/status/1750000000000000001",
    )
    .unwrap();
    rig.workspace.link_chosen(other.clone(), Some((chart, 1)));
    let replaced = card_of(&mut rig, chart, 1);
    assert_eq!(replaced.link, other);
    assert_eq!(replaced.meta, None);
    assert_eq!(replaced.size, [400.0, 200.0], "its size is kept");
    assert_eq!(rig.workspace.history.steps(), 1);
}

#[test]
fn a_new_link_waits_for_a_click_and_arms_its_tool() {
    use crate::model::annotation::image_content::Content;
    let mut rig = Rig::new();
    rig.chart("BTCUSDT", 100.0);
    let link = crate::model::annotation::link_card::Link::parse(OTHER_LINK).unwrap();
    rig.workspace.link_chosen(link, None);
    assert!(matches!(
        rig.workspace.content.pending,
        Some(Content::Link(_))
    ));
    assert!(!rig.workspace.content.place_now, "a click places it");
    assert_eq!(rig.workspace.tools.active_tool(), Tool::Post);
}

fn plus_request(price: f64) -> ContextRequest {
    let spot = crate::ui::PlusSpot {
        pane: None,
        value: price,
        time_ms: 5 * 86_400_000,
    };
    ContextRequest {
        at: pos2(300.0, 200.0),
        time_ms: Some(spot.time_ms),
        price: Some(price),
        target: Target::PriceAdd { pane: None },
        button: Some(crate::ui::PlusButton {
            rect: egui::Rect::from_min_size(pos2(280.0, 190.0), egui::vec2(18.0, 18.0)),
            spot,
        }),
    }
}

#[test]
fn a_second_click_on_the_plus_button_shuts_its_menu() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    rig.workspace.open_context_menu(chart, plus_request(90.0));
    assert!(rig.workspace.context_menu_open());
    rig.workspace.open_context_menu(chart, plus_request(90.0));
    assert!(!rig.workspace.context_menu_open());
}

#[test]
fn the_plus_menu_draws_a_selected_horizontal_line_as_one_undo_step() {
    let mut rig = Rig::new();
    let chart = rig.chart("BTCUSDT", 100.0);
    rig.workspace.open_context_menu(chart, plus_request(90.0));
    let context = rig.workspace.context.menu.as_ref().unwrap().context.clone();
    rig.run(context, Command::DrawHorizontalLine);
    let ids = rig.drawing_ids(chart);
    assert_eq!(ids.len(), 1);
    let drawing = &rig.chart_mut(chart).drawings[0];
    assert_eq!(drawing.tool(), Some(Tool::HorizontalLine));
    assert_eq!(drawing.anchors()[0].price, 90.0);
    assert_eq!(rig.workspace.tools.selection(), Some(&(chart, ids.clone())));
    rig.workspace.undo(&rig.ctx);
    assert!(rig.drawing_ids(chart).is_empty());
}

fn chart_key(key: egui::Key, modifiers: egui::Modifiers, repeat: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat,
        modifiers,
    }
}

#[test]
fn limit_keys_use_the_new_pointer_and_only_open_a_review_ticket() {
    use crate::workspace::chart::snapshot::select_tests::Rig as Grid;
    use degenview_brokers::Side;
    use egui::{Event, Key, Modifiers};
    for (side, key, y) in [(Side::Buy, Key::B, 0.79), (Side::Sell, Key::S, 0.14)] {
        let mut grid = Grid::new(&["BTCUSDT", "ETHUSDT"]).with_studio();
        grid.workspace.focus_chart(grid.ids[0]);
        grid.frame(vec![Event::PointerMoved(grid.at(0, (0.45, y)))]);
        let at = grid.at(1, (0.61, y));
        let key = chart_key(key, Modifiers::ALT | Modifiers::SHIFT, false);
        grid.frame(vec![Event::PointerMoved(at), key]);
        assert_eq!(
            grid.workspace.resolved_focused_id(),
            Some(grid.ids[1]),
            "{side:?}"
        );
        let ticket = grid.workspace.trade.sheet();
        assert_eq!(ticket.draft.side, side);
        assert_eq!(ticket.draft.class, crate::trading::model::OrderClass::Limit);
        assert!(!ticket.draft.price_text.is_empty());
        assert!(!ticket.is_sending());
        assert!(grid.paper.snapshot().orders.is_empty());
    }

    let mut grid = Grid::new(&["BTCUSDT", "ETHUSDT"]).with_studio();
    grid.workspace.focus_chart(grid.ids[0]);
    let at = grid.at(1, (0.6, 0.79));
    grid.frame(vec![Event::PointerMoved(at)]);
    grid.settle();
    assert!(
        grid.card(1).plus_spot().is_some(),
        "a previous price is visible"
    );
    let button = grid.card(1).header_control_rects()[0].center();
    grid.frame(vec![
        Event::PointerMoved(button),
        chart_key(Key::B, Modifiers::ALT | Modifiers::SHIFT, false),
    ]);
    assert!(
        !grid.workspace.trade.is_sheet_open(),
        "no order over a control"
    );
    assert_eq!(grid.workspace.resolved_focused_id(), Some(grid.ids[0]));
    assert!(grid.paper.snapshot().orders.is_empty());
}

#[test]
fn drawing_shortcuts_use_the_current_plot_without_clicks_or_repeats() {
    use crate::workspace::chart::snapshot::select_tests::Rig as Grid;
    use egui::{Event, Key, Modifiers};
    for (key, tool) in [
        (Key::H, Tool::HorizontalLine),
        (Key::V, Tool::VerticalLine),
        (Key::J, Tool::HorizontalRay),
        (Key::C, Tool::Crossline),
    ] {
        let mut grid = Grid::new(&["NVDA", "AMD"]).with_studio();
        grid.workspace.focus_chart(grid.ids[0]);
        grid.frame(vec![Event::PointerMoved(grid.at(0, (0.2, 0.4)))]);
        let at = grid.at(1, (0.6, 0.55));
        grid.frame(vec![
            Event::PointerMoved(at),
            chart_key(key, Modifiers::ALT, false),
        ]);
        let (id, anchor) = grid.workspace.context.hover.expect("current hover");
        assert_eq!(id, grid.ids[1]);
        assert_eq!(grid.workspace.focused, Some(id));
        assert_eq!(grid.drawings_of(0), 0);
        assert_eq!(grid.drawings_of(1), 1, "{tool:?}");
        let drawing = &grid.workspace.charts[1].drawings[0];
        assert_eq!(drawing.tool(), Some(tool));
        assert_eq!(drawing.anchors()[0], anchor);
        grid.frame(vec![chart_key(key, Modifiers::ALT, true)]);
        assert_eq!(grid.drawings_of(1), 1);
        grid.workspace.undo(&grid.ctx);
        assert_eq!(grid.drawings_of(1), 0);
    }
}

#[test]
fn drawing_shortcuts_respect_menus_and_keep_distinct_modifiers() {
    use crate::workspace::chart::snapshot::select_tests::Rig as Grid;
    use egui::{Event, Key, Modifiers};
    let mut grid = Grid::new(&["NVDA"]).with_studio();
    let at = grid.at(0, (0.4, 0.4));
    grid.frame(vec![
        Event::PointerMoved(at),
        chart_key(Key::H, Modifiers::ALT | Modifiers::CTRL, false),
    ]);
    assert!(grid.workspace.tools.hides_all());
    assert_eq!(grid.drawings_of(0), 0);
    grid.frame(vec![chart_key(
        Key::R,
        Modifiers::ALT | Modifiers::SHIFT,
        false,
    )]);
    assert_eq!(grid.workspace.tools.active_tool(), Tool::Rectangle);
    grid.frame(vec![chart_key(Key::T, Modifiers::ALT, false)]);
    assert_eq!(grid.workspace.tools.active_tool(), Tool::TrendLine);
    grid.frame(vec![chart_key(Key::F, Modifiers::ALT, false)]);
    assert_eq!(grid.workspace.tools.active_tool(), Tool::FibRetracement);
    grid.workspace.put_down_tool();
    grid.frame(vec![
        chart_key(Key::Slash, Modifiers::NONE, false),
        Event::Text("/".into()),
    ]);
    assert!(grid.workspace.indicator_picker.is_open());
    grid.frame(vec![chart_key(Key::V, Modifiers::ALT, false)]);
    assert_eq!(grid.drawings_of(0), 0);
}

#[test]
fn drawing_shortcuts_attach_to_the_indicator_scale_and_ignore_controls() {
    use crate::model::chart::sync::BarPeriod;
    let mut rig = Rig::new();
    let id = rig.chart("NVDA", 104.0);
    let mut pointer = crate::ui::ChartPointer {
        hover_time: Some(BarPeriod {
            from: 5 * DAY,
            until: 6 * DAY,
            dated: true,
            opens: 5 * DAY,
        }),
        hover_level: Some(crate::ui::HoverLevel::Pane {
            id: 12,
            value: 38.5,
        }),
        ..Default::default()
    };
    let (anchor, pane) = pointer.drawing_anchor().unwrap();
    rig.workspace.context.line_key = Some(Tool::HorizontalLine);
    rig.workspace.finish_line_shortcut(Some((id, anchor, pane)));
    let drawing = &rig.chart_mut(id).drawings[0];
    assert_eq!(drawing.pane(), Some(12));
    assert_eq!(
        drawing.anchors()[0],
        Anchor {
            time_ms: 5 * DAY,
            price: 38.5
        }
    );
    pointer.on_control = true;
    assert_eq!(pointer.drawing_anchor(), None);
}

#[test]
fn copy_chart_image_uses_the_right_clicked_chart_even_if_focus_moves() {
    use crate::workspace::chart::snapshot::select_tests::Rig as Grid;
    let mut grid = Grid::new(&["BTCUSDT"]);
    let clicked = grid.ids[0];
    grid.workspace
        .open_context_menu(clicked, Rig::request(Some(42.0), None));
    let menu = grid.workspace.context.menu.take().unwrap();
    // The newly focused card has never drawn. Only the original chart can produce an image.
    let second = grid
        .workspace
        .add_chart_for(
            &InstrumentId::new(DataSource::Binance, "ETHUSDT"),
            &grid.ctx,
        )
        .chart_id;
    grid.workspace.focus_chart(second);
    grid.workspace.run_context_command(
        &grid.ctx,
        &mut grid.paper,
        menu.context,
        Command::CopyChartImage,
    );
    let mut images = 0;
    crate::service::work_queue::wait_until("context menu copy", || {
        let mut out = grid.ctx.run_ui(egui::RawInput::default(), |_| {
            grid.workspace.poll_snapshot(&grid.ctx)
        });
        out.textures_delta.clear();
        images += out
            .platform_output
            .commands
            .iter()
            .filter(|item| matches!(item, OutputCommand::CopyImage(_)))
            .count();
        !grid.workspace.snapshot_busy()
    });
    assert_eq!(images, 1);
    assert_eq!(grid.workspace.focused, Some(second));
}

#[test]
fn linked_native_settings_preview_cancel_apply_and_quick_period_edit_reach_the_same_charts() {
    use crate::model::indicators::intervals::{Intervals, Rule};
    use local_charts_market_core::Timeframe;
    let mut rig = Rig::new();
    let a = rig.chart("BTCUSDT", 100.);
    let b = rig.chart("ETHUSDT", 90.);
    let c = rig.chart("SOLUSDT", 60.);
    let link = Some(rig.workspace.fresh_study_link());
    let kind = BuiltIn::Ema;
    for id in [a, b, c] {
        let config = &mut rig.chart_mut(id).indicators;
        kind.set_applied(config, true);
        if id != c {
            kind.set_rule(
                config,
                Rule {
                    link,
                    ..Default::default()
                },
            );
        }
    }
    let before = rig.workspace.history.steps();
    rig.workspace
        .open_visibility(a, IndicatorKey::BuiltIn(kind), None);
    let mut clicker = crate::ui::render_tests::Clicker::new(vec2(780., 720.));
    let mut show = |ui: &mut egui::Ui| rig.workspace.show_profile_settings(ui.ctx());
    for _ in 0..5 {
        clicker.frame(Vec::new(), &mut show);
    }
    clicker.click_text("15m", &mut show);
    clicker.click_text("1h", &mut show);
    clicker.save("indicator-linked-native-visibility", &mut show);
    clicker.click_text("Cancel", &mut show);
    assert!(rig.workspace.context.profile_editor.is_none());
    assert_eq!(rig.workspace.history.steps(), before);
    assert_eq!(
        kind.rule(&rig.chart_mut(a).indicators).intervals,
        Intervals::default()
    );
    rig.workspace.open_native_settings(a, kind, None);
    let mut show = |ui: &mut egui::Ui| rig.workspace.show_profile_settings(ui.ctx());
    for _ in 0..5 {
        clicker.frame(Vec::new(), &mut show);
    }
    clicker.click_text("Visibility", &mut show);
    clicker.click_text("15m", &mut show);
    clicker.click_text("1h", &mut show);
    let expected = Intervals::Only([Timeframe::MINUTE_15, Timeframe::HOUR_1].into());
    let preview = rig
        .workspace
        .context
        .previewed(b, &rig.workspace.charts[1].indicators)
        .unwrap();
    assert_eq!(kind.rule(&preview).intervals, expected);
    assert!(
        rig.workspace
            .context
            .previewed(c, &rig.workspace.charts[2].indicators)
            .is_none()
    );
    rig.workspace.finish_profile_settings(true);
    assert_eq!(rig.workspace.history.steps(), before + 1);
    for id in [a, b] {
        assert_eq!(kind.rule(&rig.chart_mut(id).indicators).intervals, expected);
    }
    assert_eq!(
        kind.rule(&rig.chart_mut(c).indicators).intervals,
        Intervals::default()
    );
    rig.workspace
        .apply_indicator_action(b, &Action::EmaPeriod(50));
    assert_eq!(
        [a, b, c].map(|id| rig.chart_mut(id).indicators.ema_period),
        [50, 50, 20]
    );
    rig.workspace.undo(&rig.ctx);
    assert_eq!(
        [a, b, c].map(|id| rig.chart_mut(id).indicators.ema_period),
        [20; 3]
    );
    rig.workspace.undo(&rig.ctx);
    assert_eq!(
        kind.rule(&rig.chart_mut(a).indicators).intervals,
        Intervals::default()
    );
    assert_eq!(
        kind.rule(&rig.chart_mut(b).indicators).intervals,
        Intervals::default()
    );
}

#[test]
fn visibility_can_link_the_existing_native_indicator_then_unlink_just_this_chart() {
    let mut rig = Rig::new();
    let a = rig.chart("BTCUSDT", 100.);
    let b = rig.chart("ETHUSDT", 90.);
    let c = rig.chart("SOLUSDT", 60.);
    let kind = BuiltIn::Ema;
    for id in [a, b] {
        let config = &mut rig.chart_mut(id).indicators;
        kind.set_applied(config, true);
        config.ema_period = if id == a { 55 } else { 89 };
    }
    let original = [a, b, c].map(|id| rig.chart_mut(id).indicators.clone());
    let steps = rig.workspace.history.steps();
    let mut screen = crate::ui::render_tests::Clicker::new(vec2(780., 730.));
    for (id, apply) in [(a, "Apply to 3 charts"), (b, "Apply")] {
        rig.workspace
            .open_visibility(id, IndicatorKey::BuiltIn(kind), None);
        let mut show = |ui: &mut egui::Ui| rig.workspace.show_profile_settings(ui.ctx());
        for _ in 0..5 {
            screen.frame(vec![], &mut show);
        }
        screen.click("Whole layout", &mut show);
        screen.click_text(apply, &mut show);
        assert!(rig.workspace.context.profile_editor.is_none());
        let group = kind.link(&rig.chart_mut(a).indicators).unwrap();
        for target in [a, b, c] {
            let config = &rig.chart_mut(target).indicators;
            assert!(kind.applied(config));
            assert_eq!(config.ema_period, 55);
            assert_eq!(kind.link(config), (id != b || target != b).then_some(group));
        }
    }
    assert_eq!(rig.workspace.history.steps(), steps + 2);
    rig.workspace.undo(&rig.ctx);
    assert_eq!(
        kind.link(&rig.chart_mut(b).indicators),
        kind.link(&rig.chart_mut(a).indicators)
    );
    rig.workspace.undo(&rig.ctx);
    assert_eq!(
        [a, b, c].map(|id| rig.chart_mut(id).indicators.clone()),
        original
    );
}
