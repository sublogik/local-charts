//! The compact New tab launcher behind an empty chart tab, and the cached reads that feed it.

#[cfg(test)]
mod tests;

use super::{ChartWorkspace, WorkspaceAction};
use crate::host::tradingview::Start;
use crate::ui::chart::picker_kit::recents;
use crate::ui::workspace::empty_state::{
    self, EmptyStateAction, EmptyStateState, LauncherTool, OpenTools,
};
use crate::ui::workspace::quick_access::Tool;
use eframe::egui;
use local_charts_market_core::DataSource;
use std::time::Duration;

/// Cached reads for the New tab launcher (recent markets and saved layouts). Reloaded when the
/// page first shows, when the window regains focus, or when a hidden tab is brought to the front,
/// so a layout saved in another tab appears without querying SQLite every frame.
#[derive(Default)]
pub(super) struct EmptyPageCache {
    pub(super) data: Option<EmptyPageData>,
    was_focused: bool,
    last_drawn: Option<std::time::Instant>,
    state: EmptyStateState,
}

impl EmptyPageCache {
    /// Forgets cached reads and transient search text so the next visit starts fresh.
    pub(super) fn reset(&mut self) {
        self.data = None;
        self.state = EmptyStateState::default();
    }
}

/// Longer than the workspace heartbeat, shorter than a deliberate tab switch.
const EMPTY_PAGE_REVEAL_GAP: Duration = Duration::from_millis(1_500);

pub(super) struct EmptyPageData {
    recents: Vec<recents::RecentMarket>,
    layouts: Vec<empty_state::LayoutSummary>,
}

/// The timeframes a saved layout's market charts are on, each once, in chart order (`1h/4h`).
fn intervals_of(view: &crate::model::SavedView) -> String {
    let mut intervals = Vec::new();
    for chart in view.charts.iter().filter(|chart| chart.card.is_none()) {
        let timeframe = chart.timeframe.unwrap_or(view.timeframe);
        if !intervals.contains(&timeframe) {
            intervals.push(timeframe);
        }
    }
    if intervals.is_empty() {
        intervals.push(view.timeframe);
    }
    let labels: Vec<String> = intervals.iter().map(|each| each.label()).collect();
    labels.join("/")
}

impl ChartWorkspace {
    /// Draws the compact New tab launcher: symbol search, recent shortcuts (when present), saved
    /// layouts, available tools, and calm secondary setup/settings actions.
    pub(super) fn show_empty_state(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let focused = ui.input(|input| input.viewport().focused.unwrap_or(false));
        let revealed = self
            .empty_page
            .last_drawn
            .is_none_or(|drawn| drawn.elapsed() > EMPTY_PAGE_REVEAL_GAP);
        self.empty_page.last_drawn = Some(std::time::Instant::now());
        let regained_focus = (focused && !self.empty_page.was_focused) || revealed;
        self.empty_page.was_focused = focused;
        let mut page = match self.empty_page.data.take() {
            Some(page) if !regained_focus => page,
            _ => self.load_empty_page(),
        };

        let input = empty_state::EmptyStateInput {
            recents: &page.recents,
            layouts: &page.layouts,
            open_tools: OpenTools {
                watchlist: self.watchlist_pane.is_visible(),
                screener: self.screener.docked_in(self.id),
                news: self.news_dock_open,
                option_chain: self.option_chain_panel.is_some(),
                order_chains: self.order_chains_panel.is_some(),
                benchmarks: self.benchmarks_panel.is_some(),
                alerts: self.alert_dock.is_open(),
                calendar: self.calendar_panel.is_some(),
            },
            single_pane: self.studies.single,
        };
        let output = empty_state::show(ui, &input, &mut self.empty_page.state);
        for action in output.actions {
            match action {
                EmptyStateAction::AddChart => self.open_add_picker(),
                EmptyStateAction::SubmitSearch(query) => {
                    // The launcher field already processed any paste or final character.
                    // Do not feed the same events into the symbol picker's new TextEdit.
                    ui.input_mut(|input| {
                        input.events.retain(|event| {
                            !matches!(
                                event,
                                egui::Event::Text(_)
                                    | egui::Event::Paste(_)
                                    | egui::Event::Ime(egui::ImeEvent::Commit(_))
                            )
                        });
                    });
                    self.open_typed_picker(&query, true);
                }
                EmptyStateAction::SetSinglePane(single) => {
                    self.studies.single = single;
                }
                EmptyStateAction::OpenRecent(index) => {
                    if let Some(recent) = page.recents.get(index) {
                        self.add_from_search(&recent.result(), &ctx);
                    }
                }
                EmptyStateAction::RemoveRecent(index) => {
                    if index < page.recents.len() {
                        page.recents.remove(index);
                        self.store_recents(&page.recents);
                    }
                }
                EmptyStateAction::ClearRecents => {
                    page.recents.clear();
                    self.store_recents(&page.recents);
                }
                EmptyStateAction::OpenLayout(id) => self.request_open_saved_view(id, &ctx),
                EmptyStateAction::ApplyDesk(preset) => self.apply_desk_preset(preset, &ctx),
                EmptyStateAction::OpenTool(tool) => {
                    let mut out = Vec::new();
                    let mapped = match tool {
                        LauncherTool::Watchlist => Tool::Watchlist,
                        LauncherTool::Screener => Tool::Screener,
                        LauncherTool::News => Tool::News,
                        LauncherTool::OptionChain => Tool::OptionChain,
                        LauncherTool::OrderChains => Tool::OrderChains,
                        LauncherTool::Benchmarks => Tool::Benchmarks,
                        LauncherTool::Alerts => Tool::Alerts,
                        LauncherTool::Calendar => Tool::Calendar,
                        LauncherTool::Portfolio => Tool::Portfolio,
                        LauncherTool::PineStudio => Tool::Scripts,
                        LauncherTool::Templates => Tool::Templates,
                    };
                    self.launch_tool(mapped, &mut out);
                    self.error_outbox.extend(out);
                    ctx.request_repaint();
                }
                EmptyStateAction::OpenSettings => {
                    self.error_outbox.push(WorkspaceAction::OpenSettings);
                }
                EmptyStateAction::OpenMarketData => {
                    self.error_outbox
                        .push(WorkspaceAction::OpenStockSettings(DataSource::Yahoo));
                }
                EmptyStateAction::OpenSetupAssistant => {
                    self.error_outbox.push(WorkspaceAction::OpenSetupAssistant);
                }
                EmptyStateAction::ImportTradingView => {
                    self.open_tradingview_import(Start::Welcome, &ctx);
                }
                EmptyStateAction::OpenHelp => self.help.open(),
            }
        }
        self.empty_page.data = Some(page);
    }

    fn load_empty_page(&self) -> EmptyPageData {
        let recents = self
            .store
            .lock()
            .map(|store| recents::load_recents(&store))
            .unwrap_or_default();
        let mut views = self.load_saved_views();
        views.sort_by_key(|view| std::cmp::Reverse(view.created_at_ms));
        let layouts = views
            .iter()
            .map(|view| empty_state::LayoutSummary {
                id: view.id,
                name: view.name.clone(),
                chart_count: view.charts.len(),
                timeframe: intervals_of(view),
                previews: view
                    .charts
                    .iter()
                    .filter(|chart| {
                        chart.card.is_none() && chart.source != DataSource::CoinMarketCap
                    })
                    .map(|chart| (chart.source, chart.symbol.clone()))
                    .collect(),
            })
            .collect();
        EmptyPageData { recents, layouts }
    }

    fn store_recents(&self, recents: &[recents::RecentMarket]) {
        if let Ok(store) = self.store.lock() {
            recents::store_recents(&store, recents);
        }
    }
}
