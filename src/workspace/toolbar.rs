//! The workspace toolbar and what its buttons ask for.

use super::alerts::AlertRequest;
use super::chart::Chart;
use super::{ChartWorkspace, WorkspaceAction};
use crate::host::tradingview::Start;
use crate::i18n::tr;
use crate::model::ChartType;
use crate::store::SharedStore;
use crate::store::chart::saved_view::LayoutIndex;
use crate::store::timeframe_picker::TimeframeEdit;
use crate::ui::chart::settings::ChartSettingsState;
use crate::ui::workspace::grid::menu::{GridMenu, Linking};
use crate::ui::workspace::layout_prompts::NamePrompt;
use crate::ui::workspace::quick_access::Tool;
use crate::ui::workspace::toolbar::{self, ToolbarAction};
use eframe::egui;
use local_charts_market_core::{DataSource, InstrumentId, Listing};
use std::cell::OnceCell;
use std::sync::Arc;

/// The saved layouts' names, read when the layout menu first asks for them.
struct SavedLayouts {
    store: SharedStore,
    index: OnceCell<Arc<LayoutIndex>>,
}

impl SavedLayouts {
    fn new(store: SharedStore) -> Self {
        Self {
            store,
            index: OnceCell::new(),
        }
    }
}

impl AsRef<[(u64, String)]> for SavedLayouts {
    fn as_ref(&self) -> &[(u64, String)] {
        let read = || match self.store.lock() {
            Ok(store) => store.layout_index(),
            Err(_) => Default::default(),
        };
        &self.index.get_or_init(read).layouts
    }
}

impl ChartWorkspace {
    pub(super) fn show_toolbar(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
    ) -> Vec<WorkspaceAction> {
        let mut actions = Vec::new();
        let active_view_id = self.layout.active_view_id();
        let mut save_clicked = false;
        let mut new_clicked = false;
        let mut copy_clicked = false;
        let mut rename_clicked = false;
        let mut autosave_toggled = false;
        let mut open_id: Option<u64> = None;
        let mut delete_id: Option<u64> = None;
        let layouts = SavedLayouts::new(self.store.clone());
        let dirty = self.is_dirty();
        self.follow_stored_layout();
        let autosave_on = active_view_id.is_some() && self.layout.autosave_on;
        self.follow_shared_drawings();
        self.tick_autosave(ctx, dirty, autosave_on);
        let symbol = self
            .focused_market_chart()
            .map(super::chart::Chart::display_title);
        let hosting_note = match self.snapshot_hosting() {
            crate::host::snapshot::Hosting::Ready(_) => None,
            crate::host::snapshot::Hosting::Unavailable(reason) => Some(reason),
        };
        let snapshot_shortcut =
            |action| crate::ui::shortcut::snapshot(action).map(|shortcut| shortcut.label());
        let (pinned, hidden, favorites) = self
            .store
            .lock()
            .map(|store| {
                (
                    store.pinned_timeframes_cached(),
                    store.hidden_timeframes_cached(),
                    store.favorite_timeframes_cached(),
                )
            })
            .unwrap_or_default();
        let sources: Vec<Listing> = self
            .charts_a_pick_reaches()
            .map(|chart| InstrumentId::new(chart.source, chart.symbol.as_str()).listing())
            .collect();
        let input = toolbar::ToolbarInput {
            timeframe: self.timeframe(),
            can_pick_timeframe: self.can_pick_timeframe(),
            pinned: &pinned,
            hidden: &hidden,
            favorites: &favorites,
            sources: &sources,
            layout_name: self.layout.active_view_name().unwrap_or(tr!("Unnamed")),
            // Autosave keeps a layout clean in the user's eyes: "(unsaved)" only shows while
            // nothing is going to save it.
            unsaved: dirty && !(autosave_on && !self.layout.autosave_failed()),
            autosave: toolbar::AutosaveState {
                available: active_view_id.is_some(),
                on: autosave_on,
                failed: self.layout.autosave_failed(),
            },
            layouts: &layouts,
            active_layout: active_view_id,
            watchlist_visible: self.watchlist_pane.is_visible(),
            market_flow_visible: self.market_flow.is_visible(),
            calendar_visible: self.calendar_panel.is_some(),
            screener_visible: self.screener.docked_in(self.id),
            open_layout_menu: std::mem::take(&mut self.layout_key),
            doji_visible: self
                .doji
                .as_ref()
                .and_then(|doji| doji.lock().ok())
                .is_some_and(|doji| doji.is_open()),
            object_tree_visible: self.object_tree_open(),
            can_list_objects: self.object_tree_open() || self.object_tree_target().is_some(),
            symbol: symbol.as_deref(),
            chart: self
                .focused_market_chart()
                .map(|chart| toolbar::ToolbarChart {
                    id: chart.id,
                    chart_type: chart.chart.effective_chart_type(chart.source),
                    source: chart.source,
                    stock_feed: crate::paths::PERSONAL
                        && crate::model::screener::SOURCES.contains(&chart.source)
                        && chart.source.is_us_stock(&chart.symbol),
                    has_volume: chart.chart.has_volume(chart.source),
                    chart_types: !chart.source.is_line_chart(),
                    settings: chart.source != DataSource::CoinMarketCap,
                    compare: self.can_compare(chart.id),
                    indicators: chart.takes_indicators(),
                }),
            can_undo: self.history.can_undo(),
            can_redo: self.history.can_redo(),
            replay_open: self.replay.is_bar_visible(),
            can_replay: self
                .charts
                .iter()
                .any(|chart| chart.is_market() && chart.source != DataSource::CoinMarketCap),
            grid: (!self.charts.is_empty()).then(|| GridMenu {
                current: self.current_preset(),
                most: self.most_preset_charts(),
                link: (self.market_charts() > 1).then(|| Linking {
                    sync: self.sync,
                    excluded: self
                        .charts
                        .iter()
                        .filter(|chart| {
                            chart.is_market() && !chart.chart.takes_part_in_sync(chart.source)
                        })
                        .map(Chart::display_title)
                        .collect(),
                }),
            }),
            snapshot: crate::ui::workspace::snapshot_menu::SnapshotMenu {
                multiple: self.market_charts() > 1,
                sidebar_visible: self.snapshot.sidebar.is_some(),
                include_sidebar: self.include_snapshot_sidebar(),
                busy: self.snapshot_busy(),
                working: self.snapshot_working(),
                hosting_unavailable: hosting_note.as_deref(),
                shortcut: &snapshot_shortcut,
            },
        };
        for action in toolbar::show(ui, &input) {
            match action {
                ToolbarAction::SetTimeframe(timeframe) => self.pick_timeframe(timeframe, ctx),
                ToolbarAction::KeepAndSetTimeframe(timeframe) => {
                    self.edit_timeframes(TimeframeEdit::Keep(timeframe));
                    self.pick_timeframe(timeframe, ctx);
                }
                ToolbarAction::EditTimeframes(edit) => self.edit_timeframes(edit),
                ToolbarAction::OpenSymbolSearch => self.open_symbol_picker(),
                ToolbarAction::SetStockFeed(source) => {
                    if let Some(action) = self.select_stock_feed(source, ctx) {
                        actions.push(action);
                    }
                }
                ToolbarAction::OpenStockSettings(source) => {
                    actions.push(WorkspaceAction::OpenStockSettings(source));
                }
                ToolbarAction::SaveLayout => save_clicked = true,
                ToolbarAction::NewLayout => new_clicked = true,
                ToolbarAction::CopyLayout => copy_clicked = true,
                ToolbarAction::RenameLayout => rename_clicked = true,
                ToolbarAction::ToggleAutosave => autosave_toggled = true,
                ToolbarAction::OpenLayout(id) => open_id = Some(id),
                ToolbarAction::ImportTradingView => {
                    self.open_tradingview_import(Start::Welcome, ctx)
                }
                ToolbarAction::DeleteLayout(id) => delete_id = Some(id),
                ToolbarAction::ToggleWatchlist => self.launch_tool(Tool::Watchlist, &mut actions),
                ToolbarAction::ToggleMarketFlow => self.launch_tool(Tool::Flow, &mut actions),
                ToolbarAction::ToggleDoji => self.launch_tool(Tool::Assistant, &mut actions),
                ToolbarAction::ToggleObjectTree => self.launch_tool(Tool::Tree, &mut actions),
                ToolbarAction::OpenPortfolio => self.launch_tool(Tool::Portfolio, &mut actions),
                ToolbarAction::OpenPineStudio => self.launch_tool(Tool::Scripts, &mut actions),
                ToolbarAction::SetChartType(chart_type) => {
                    self.set_focused_chart_type(chart_type);
                }
                ToolbarAction::ApplyPreset(preset) => self.pick_preset(preset, ctx),
                ToolbarAction::SetSync(sync) => self.set_sync(sync, ctx),
                ToolbarAction::OpenChartSettings => self.launch_tool(Tool::Settings, &mut actions),
                ToolbarAction::ToggleReplay => self.launch_tool(Tool::Replay, &mut actions),
                ToolbarAction::CreateAlert => self.create_alert_for_focused_chart(),
                ToolbarAction::Snapshot(action) => {
                    if let Some(chart_id) = self.focused_market_chart().map(|chart| chart.id) {
                        self.begin_snapshot(ctx, chart_id, action);
                    }
                }
                ToolbarAction::CopyGridImage => self.copy_chart_layout(ctx),
                ToolbarAction::CopyWindow => self.copy_window(ctx, false),
                ToolbarAction::CopySidebar => self.copy_window(ctx, true),
                ToolbarAction::IncludeSidebar(on) => self.set_snapshot_sidebar(on),
                ToolbarAction::SelectPortion => self.begin_portion_selection(),
                ToolbarAction::SnapshotSettings => self.snapshot.settings_requested = true,
                ToolbarAction::Undo => self.undo(ctx),
                ToolbarAction::Redo => self.redo(ctx),
                ToolbarAction::OpenIndicators => self.launch_tool(Tool::Indicators, &mut actions),
                ToolbarAction::OpenStudyTemplates => {
                    self.launch_tool(Tool::Templates, &mut actions)
                }
                ToolbarAction::ToggleScreener => self.toggle_screener(false),
                ToolbarAction::ToggleCalendar => self.launch_tool(Tool::Calendar, &mut actions),
                ToolbarAction::OpenHelp => self.launch_tool(Tool::Help, &mut actions),
                ToolbarAction::StockHelp(source) => self.help.for_provider(source),
                ToolbarAction::CompareSymbol => self.launch_tool(Tool::Compare, &mut actions),
            }
        }

        if save_clicked {
            self.request_save(ctx);
        }
        if autosave_toggled {
            self.set_autosave(!autosave_on);
        }
        if new_clicked {
            self.request_new_layout(ctx);
        }
        if copy_clicked {
            self.open_name_prompt(NamePrompt::Copy, ctx);
        }
        if rename_clicked {
            self.open_name_prompt(NamePrompt::Rename, ctx);
        }
        if let Some(id) = open_id {
            self.request_open_saved_view(id, ctx);
        }
        if let Some(id) = delete_id {
            self.delete_saved_view(id);
        }
        self.show_layout_sheets(ctx);
        actions
    }

    /// Keeps a custom timeframe among the picker's chips (a preset or a pinned one changes
    /// nothing). A preference: a write that fails leaves the chip out.
    /// A preference: a write that fails leaves the picker's lists as they were.
    pub(super) fn edit_timeframes(&self, edit: TimeframeEdit) {
        if let Ok(store) = self.store.lock() {
            let _ = store.edit_timeframes(edit);
        }
    }

    /// Gives the focused market chart `chart_type`, and no other chart. A type its market cannot
    /// draw is refused (the menu greys those rows), as is a tab with no focused market chart.
    pub(super) fn set_focused_chart_type(&mut self, chart_type: ChartType) -> bool {
        let Some(chart_id) = self.focused_market_chart().map(|chart| chart.id) else {
            return false;
        };
        matches!(self.set_chart_type_for_mcp(chart_id, chart_type), Ok(true))
    }

    /// Starts a price alert on the focused market chart's market, as the card's bell used to. A
    /// market with no price feed (a CoinMarketCap gauge) is refused.
    pub(super) fn create_alert_for_focused_chart(&mut self) {
        if let Some(chart) = self.focused_market_chart()
            && crate::ui::supports_alerts(chart.source)
        {
            self.alerts
                .request(AlertRequest::market(Self::alert_asset(chart)));
        }
    }

    /// Opens the settings sheet of the focused market chart, as the header's title does.
    pub(super) fn open_focused_chart_settings(&mut self) {
        if let Some(chart_id) = self.focused_market_chart().map(|chart| chart.id) {
            self.settings_state = ChartSettingsState::default();
            self.settings_chart = Some(chart_id);
        }
    }
}

#[cfg(test)]
impl ChartWorkspace {
    /// The toolbar as a window draws it, for a benchmark outside this module.
    pub(crate) fn draw_toolbar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let _ = self.show_toolbar(ui, ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{chart_with_drawings, empty_workspace};
    use crate::model::ChartType;

    /// Reading every layout took most of the first frame after a launch, for a menu not open.
    #[test]
    fn the_toolbar_reads_the_layout_library_only_for_its_open_menu() {
        let mut workspace = empty_workspace(1);
        chart_with_drawings(&mut workspace, "BTCUSDT", &[1]);
        assert!(workspace.save_named("Open".to_owned(), Some(true)));
        let mut size = 0;
        {
            let store = workspace.store.lock().unwrap();
            let mut views = store.saved_views();
            for id in 1..=30 {
                let mut view = views[0].clone();
                (view.id, view.name) = (id, format!("Layout {id}"));
                size = serde_json::to_string(&view).unwrap().len() as u64;
                views.push(view);
            }
            store.replace_saved_views(&views).unwrap();
        }
        let ctx = egui::Context::default();
        let read = |workspace: &mut super::ChartWorkspace| {
            let sql = workspace.store.lock().unwrap().count_sql();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                workspace.draw_toolbar(ui, &ctx);
            });
            output.textures_delta.clear();
            workspace.store.lock().unwrap().stop_counting(sql).read
        };

        let closed = read(&mut workspace);
        assert!(closed < size * 3, "{closed} bytes for layouts of {size}");
        assert!(workspace.layout.autosave_on, "the open layout's own switch");

        workspace.layout_key = true;
        let open = read(&mut workspace);
        assert!(open > size * 30, "{open} bytes for layouts of {size}");
    }

    #[test]
    fn the_toolbar_chart_type_changes_the_focused_chart_alone() {
        let mut workspace = empty_workspace(1);
        let first = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        let second = chart_with_drawings(&mut workspace, "ETHUSDT", &[]);
        let type_of = |workspace: &super::ChartWorkspace, id: u64| {
            let chart = workspace
                .charts
                .iter()
                .find(|chart| chart.id == id)
                .unwrap();
            chart.chart.effective_chart_type(chart.source)
        };
        workspace.focused = Some(second);
        assert!(workspace.set_focused_chart_type(ChartType::HeikinAshi));
        assert_eq!(type_of(&workspace, second), ChartType::HeikinAshi);
        assert_eq!(type_of(&workspace, first), ChartType::Candles);
        // The same type again changes nothing.
        assert!(!workspace.set_focused_chart_type(ChartType::HeikinAshi));
    }

    #[test]
    fn the_picker_edits_the_shared_lists() {
        use crate::store::timeframe_picker::TimeframeEdit;
        use local_charts_market_core::{TimeUnit, Timeframe};
        let workspace = empty_workspace(1);
        let custom = Timeframe::new(22, TimeUnit::Minute).unwrap();
        workspace.edit_timeframes(TimeframeEdit::ToggleFavorite(custom));
        workspace.edit_timeframes(TimeframeEdit::Remove(Timeframe::HOUR_4));
        let store = workspace.store.lock().unwrap();
        assert_eq!(*store.pinned_timeframes_cached(), [custom]);
        assert_eq!(*store.favorite_timeframes_cached(), [custom]);
        assert_eq!(*store.hidden_timeframes_cached(), [Timeframe::HOUR_4]);
    }

    #[test]
    fn the_toolbar_acts_on_nothing_without_a_focused_market_chart() {
        let mut workspace = empty_workspace(1);
        assert!(!workspace.set_focused_chart_type(ChartType::Line));
        workspace.open_focused_chart_settings();
        assert_eq!(workspace.settings_chart, None);
    }

    #[test]
    fn the_toolbar_settings_button_opens_the_focused_charts_sheet() {
        let mut workspace = empty_workspace(1);
        let first = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        let second = chart_with_drawings(&mut workspace, "ETHUSDT", &[]);
        workspace.focused = Some(first);
        workspace.open_focused_chart_settings();
        assert_eq!(workspace.settings_chart, Some(first));
        workspace.focused = Some(second);
        workspace.open_focused_chart_settings();
        assert_eq!(workspace.settings_chart, Some(second));
    }

    #[test]
    fn the_toolbar_alert_starts_an_alert_on_the_focused_market() {
        let mut workspace = empty_workspace(1);
        workspace.create_alert_for_focused_chart();
        assert!(
            workspace.alerts.take_request().is_none(),
            "no chart, no alert"
        );
        let first = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        let second = chart_with_drawings(&mut workspace, "ETHUSDT", &[]);
        workspace.focused = Some(first);
        workspace.create_alert_for_focused_chart();
        let request = workspace.alerts.take_request().expect("a request");
        assert_eq!(request.asset.instrument.symbol, "BTCUSDT");
        workspace.focused = Some(second);
        workspace.create_alert_for_focused_chart();
        let request = workspace.alerts.take_request().expect("a request");
        assert_eq!(request.asset.instrument.symbol, "ETHUSDT");
    }
}
