//! Industry Benchmarks & Dedicated Commodities as a first-class grid panel (`PanelKind::Benchmarks`).
//!
//! Shares `BenchmarksHost` + `BenchmarksView` with the right-rail sidebar and detached window,
//! persists view mode (`Table | Split | Graph`), section tab (`Benchmarks | Commodities`),
//! industry/group filter, selected series, and graph horizon in `Panel.settings`, persists
//! hide/show rules in SQLite, and sleeps immediately when hidden.

use super::{PanelAction, PanelView, Snapshots, Wants};
use crate::clock::now_ms;
use crate::host::benchmarks::BenchmarksHost;
use crate::i18n::tr;
use crate::model::panel::Panel;
use crate::model::panel::benchmarks::{
    CommodityGroup, Horizon, Industry, SectionTab, ViewMode, series_by_id,
};
use crate::model::panel::sleep::Kept;
use crate::model::watchlist::WatchlistInstrument;
use crate::service::watchlist_quotes::WatchlistQuoteCoordinator;
use crate::store::SharedStore;
use crate::ui::panel::benchmarks::{BenchmarksEvent, BenchmarksView};
use eframe::egui;
use local_charts_market_core::DataSource;
use serde::{Deserialize, Serialize};

pub(in crate::workspace) const BENCHMARKS_SETTINGS: &str = "benchmarks";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct SavedBenchmarks {
    pub section: SectionTab,
    pub mode: ViewMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub industry: Option<Industry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commodity_group: Option<CommodityGroup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_id: Option<String>,
    pub horizon: Horizon,
}

impl Default for SavedBenchmarks {
    fn default() -> Self {
        Self {
            section: SectionTab::Benchmarks,
            mode: ViewMode::Split,
            industry: None,
            commodity_group: None,
            selected_id: None,
            horizon: Horizon::Y5,
        }
    }
}

/// Converts a chartable benchmark or commodity symbol (or formula expression) into a
/// `WatchlistInstrument` so it opens directly in any chart slot, new tab, or watchlist.
pub(crate) fn benchmark_instrument(symbol: &str, name: &str) -> WatchlistInstrument {
    let is_formula = symbol.contains('/') || symbol.contains('(') || symbol.contains("=F-");
    let source = if is_formula {
        DataSource::Formula
    } else {
        DataSource::Yahoo
    };
    let mut item = WatchlistInstrument::from_market(source, symbol, symbol);
    if !name.is_empty() {
        item.label = name.to_owned();
    }
    item
}

pub(super) struct BenchmarksPanel {
    host: BenchmarksHost,
    view: BenchmarksView,
    saved: SavedBenchmarks,
}

impl BenchmarksPanel {
    pub(super) fn new(panel: &Panel, store: SharedStore) -> Self {
        let saved: SavedBenchmarks = panel.setting(BENCHMARKS_SETTINGS).unwrap_or_default();
        let host = BenchmarksHost::new(store);
        let mut view = BenchmarksView::default();
        view.section = saved.section;
        view.mode = saved.mode;
        view.industry = saved.industry;
        view.commodity_group = saved.commodity_group;
        view.graph_horizon = saved.horizon;
        if let Some(id) = saved.selected_id.as_deref()
            && let Some(series) = series_by_id(id)
        {
            view.selected_id = series.id;
        }
        Self { host, view, saved }
    }

    fn current_saved(&self) -> SavedBenchmarks {
        SavedBenchmarks {
            section: self.view.section,
            mode: self.view.mode,
            industry: self.view.industry,
            commodity_group: self.view.commodity_group,
            selected_id: Some(self.view.selected_id.to_owned()),
            horizon: self.view.graph_horizon,
        }
    }
}

impl Drop for BenchmarksPanel {
    fn drop(&mut self) {
        self.host.sleep();
    }
}

impl PanelView for BenchmarksPanel {
    fn wants(&self) -> Wants {
        Wants::default()
    }

    fn show(&mut self, ui: &mut egui::Ui, _shots: &Snapshots<'_>) -> Vec<PanelAction> {
        self.host.sync_prefs();
        let visible_ids = self.view.active_fetch_ids(self.host.snapshot(), false);
        self.host.poll(ui.ctx(), &visible_ids, now_ms());

        let events = self.view.show(ui, self.host.snapshot(), false);
        let mut actions = Vec::new();
        for event in events {
            match event {
                BenchmarksEvent::HideSeries(id) => self.host.hide_series(id),
                BenchmarksEvent::ShowSeries(id) => self.host.show_series(id),
                BenchmarksEvent::HideCategory(ind, cat) => self.host.hide_category(ind, cat),
                BenchmarksEvent::ShowCategory(ind, cat) => self.host.show_category(ind, cat),
                BenchmarksEvent::HideIndustry(ind) => self.host.hide_industry(ind),
                BenchmarksEvent::ShowIndustry(ind) => self.host.show_industry(ind),
                BenchmarksEvent::RestoreAllHidden => self.host.restore_all_hidden(),
                BenchmarksEvent::SaveOptionalKey(provider, key) => {
                    match self.host.set_optional_key(provider, &key) {
                        Ok(true) => self.view.set_key_feedback(
                            provider,
                            tr!("Saved locally.").to_owned(),
                            false,
                        ),
                        Ok(false) => self.view.set_key_feedback(
                            provider,
                            tr!("Removed local key.").to_owned(),
                            false,
                        ),
                        Err(err) => self.view.set_key_feedback(provider, err, true),
                    }
                    ui.ctx().request_repaint();
                }
                BenchmarksEvent::Refresh(ids) => {
                    self.host.force_refresh(&ids);
                    ui.ctx().request_repaint();
                }
                BenchmarksEvent::OpenChart { symbol, name } => {
                    actions.push(PanelAction::Open(benchmark_instrument(symbol, name)));
                }
                BenchmarksEvent::OpenInNewTab { symbol, name } => {
                    actions.push(PanelAction::OpenInNewTab(benchmark_instrument(
                        symbol, name,
                    )));
                }
                BenchmarksEvent::AddChart { symbol, name } => {
                    actions.push(PanelAction::AddChart(benchmark_instrument(symbol, name)));
                }
                BenchmarksEvent::AddToWatchlist { symbol, name } => {
                    actions.push(PanelAction::AddToWatchlist(benchmark_instrument(
                        symbol, name,
                    )));
                }
            }
        }

        let next = self.current_saved();
        if next != self.saved {
            self.saved = next.clone();
            if let Ok(value) = serde_json::to_value(&next) {
                actions.push(PanelAction::Keep {
                    key: BENCHMARKS_SETTINGS,
                    value,
                });
            }
        }
        actions
    }

    fn release(&mut self, _quotes: &WatchlistQuoteCoordinator) {
        self.host.sleep();
    }

    fn sleep(&mut self, _shots: &Snapshots<'_>) -> Kept {
        let rows: Vec<Vec<String>> = self
            .view
            .filtered_rows(self.host.snapshot(), false)
            .into_iter()
            .take(20)
            .map(|r| {
                vec![
                    r.series.name.to_owned(),
                    r.latest
                        .map(|v| r.series.format_value(v))
                        .unwrap_or_else(|| "—".to_owned()),
                ]
            })
            .collect();
        self.host.sleep();
        Kept {
            at_ms: now_ms(),
            rows,
            ..Kept::default()
        }
    }

    fn wake(&mut self, _kept: Option<&Kept>) {
        self.host.wake();
    }

    fn is_ready(&mut self, _shots: &Snapshots<'_>, _ctx: &egui::Context) -> bool {
        true
    }
}
