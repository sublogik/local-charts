//! Institutional Option Chain as a first-class grid panel (`PanelKind::OptionChain`).
//!
//! Shares the exact same `OptionChainHost` + `ui::panel::options::OptionChain` stack as the
//! right-rail sidebar and detached window, participates in Link Groups, persists user preferences
//! (columns, sides, strike window, Strategy Builder state) in the panel's layout settings and
//! SQLite, and releases all background demand immediately when paused, hidden, or sleeping.

use super::{PanelAction, PanelView, Snapshots, Wants};
use crate::clock::now_ms;
use crate::host::options::OptionChainHost;
use crate::host::options::adapter::{contract_instrument, supports_option_chains};
use crate::model::panel::Panel;
use crate::model::panel::options::{Column, Sides};
use crate::model::panel::sleep::Kept;
use crate::service::watchlist_quotes::WatchlistQuoteCoordinator;
use crate::store::SharedStore;
use crate::ui::panel::options::{ChainEvent, ChartTarget, OptionChain, WorkspaceContext};
use eframe::egui;
use local_charts_market_core::DataSource;
use serde::{Deserialize, Serialize};

/// Persisted panel settings key inside `Panel.settings`.
pub(in crate::workspace) const OPTIONS_SETTINGS: &str = "options";
/// SQLite setting key storing the user's preferred customizable Option Chain column order.
pub(crate) const OPTIONS_COLUMNS_KEY: &str = "options.columns";

fn default_strikes() -> Option<usize> {
    Some(10)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct SavedOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<DataSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub underlying: Option<String>,
    pub sides: Sides,
    #[serde(default = "default_strikes")]
    pub strikes: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<Column>,
    pub builder: bool,
    pub paused: bool,
}

impl Default for SavedOptions {
    fn default() -> Self {
        Self {
            source: None,
            underlying: None,
            sides: Sides::default(),
            strikes: default_strikes(),
            columns: Vec::new(),
            builder: false,
            paused: false,
        }
    }
}

/// Loads globally saved Option Chain custom column order from SQLite, if any.
pub(crate) fn load_saved_columns(store: &SharedStore) -> Vec<Column> {
    store
        .lock()
        .ok()
        .and_then(|db| db.setting::<Vec<Column>>(OPTIONS_COLUMNS_KEY))
        .unwrap_or_default()
}

/// Persists the user's custom Option Chain column order to SQLite settings.
pub(crate) fn save_columns(store: &SharedStore, columns: &[Column]) {
    if let Ok(db) = store.lock() {
        if columns.is_empty() {
            let _ = db.remove_setting(OPTIONS_COLUMNS_KEY);
        } else {
            let owned: Vec<Column> = columns.to_vec();
            let _ = db.set_setting(OPTIONS_COLUMNS_KEY, &owned);
        }
    }
}

/// Builds human-readable chart target labels (`1 · NVDA (15m)`) for the row context menu's
/// `Open in chart` submenu.
pub(crate) fn chart_targets(
    charts: &[crate::workspace::chart::Chart],
    shared_timeframe: local_charts_market_core::Timeframe,
) -> Vec<ChartTarget> {
    charts
        .iter()
        .filter(|c| c.is_market())
        .enumerate()
        .map(|(i, c)| {
            let tf = c.timeframe_in(shared_timeframe).label();
            ChartTarget {
                chart_id: c.id,
                label: format!("{} · {} ({tf})", i + 1, c.display_title()),
            }
        })
        .collect()
}

pub(super) struct OptionChainPanel {
    host: OptionChainHost,
    view: OptionChain,
    saved: SavedOptions,
    store: SharedStore,
}

impl OptionChainPanel {
    pub(super) fn new(panel: &Panel, store: SharedStore) -> Self {
        let mut saved: SavedOptions = panel.setting(OPTIONS_SETTINGS).unwrap_or_default();
        if saved.columns.is_empty() {
            saved.columns = load_saved_columns(&store);
        }
        let mut host = OptionChainHost::new();
        if let Some(src) = saved.source
            && supports_option_chains(src)
        {
            host.set_source(src);
        }
        if let Some(sym) = &saved.underlying {
            host.set_underlying_input(sym);
        }
        host.set_paused(saved.paused);

        let mut view = OptionChain::default();
        view.set_sides(saved.sides);
        view.set_strikes(saved.strikes);
        view.set_columns(saved.columns.clone());
        view.set_builder(saved.builder);
        view.set_paused(saved.paused);

        Self {
            host,
            view,
            saved,
            store,
        }
    }

    fn saved_matches(&self) -> bool {
        let expected_underlying = self
            .host
            .is_manual_override()
            .then_some(self.host.underlying());
        self.saved.source == Some(self.host.source())
            && self.saved.underlying.as_deref() == expected_underlying
            && self.saved.sides == self.view.selection.sides
            && self.saved.strikes == self.view.selection.strikes
            && self.saved.columns.as_slice() == self.view.columns()
            && self.saved.builder == self.view.selection.builder
            && self.saved.paused == self.view.is_paused()
    }

    fn current_saved(&self) -> SavedOptions {
        SavedOptions {
            source: Some(self.host.source()),
            underlying: self
                .host
                .is_manual_override()
                .then(|| self.host.underlying().to_owned()),
            sides: self.view.selection.sides,
            strikes: self.view.selection.strikes,
            columns: self.view.columns().to_vec(),
            builder: self.view.selection.builder,
            paused: self.view.is_paused(),
        }
    }
}

impl Drop for OptionChainPanel {
    fn drop(&mut self) {
        self.host.sleep();
    }
}

impl PanelView for OptionChainPanel {
    fn wants(&self) -> Wants {
        Wants::default()
    }

    fn show(&mut self, ui: &mut egui::Ui, shots: &Snapshots<'_>) -> Vec<PanelAction> {
        if shots.linked {
            self.host.sync_linked(shots.market);
        }
        let cal_day = self.view.calendar_expiry_day();
        self.host
            .poll(ui.ctx(), Some(shots.quotes), cal_day, now_ms());

        let targets = chart_targets(shots.charts, shots.shared_timeframe);
        let linked_symbol = shots
            .market
            .map(|m| m.source.display_symbol(&m.symbol));
        let wctx = WorkspaceContext {
            charts: &targets,
            linked: shots.linked,
            linked_symbol: linked_symbol.as_deref(),
            manual_override: self.host.is_manual_override(),
        };

        let events = self
            .view
            .show_workspace(ui, self.host.snapshot(), &wctx);

        let mut actions = Vec::new();
        let source = self.host.source();
        for event in events {
            match event {
                ChainEvent::Open(contract) => {
                    actions.push(PanelAction::Open(contract_instrument(source, &contract)));
                }
                ChainEvent::OpenInChart { chart_id, contract } => {
                    actions.push(PanelAction::OpenInChart {
                        chart_id,
                        item: contract_instrument(source, &contract),
                    });
                }
                ChainEvent::OpenInNewTab(contract) => {
                    actions.push(PanelAction::OpenInNewTab(contract_instrument(
                        source, &contract,
                    )));
                }
                ChainEvent::AddToWatchlist(contract) => {
                    actions.push(PanelAction::AddToWatchlist(contract_instrument(
                        source, &contract,
                    )));
                }
                ChainEvent::SetUnderlying(raw) => {
                    if let Some(occ) = self.host.set_underlying_input(&raw) {
                        self.view
                            .set_filter(local_charts_market_core::market::option::strike_text(
                                occ.strike(),
                            ));
                    }
                    ui.ctx().request_repaint();
                }
                ChainEvent::FollowLinked => {
                    self.host.follow_linked(shots.market);
                    ui.ctx().request_repaint();
                }
                ChainEvent::SetSource(next) => {
                    self.host.set_source(next);
                    ui.ctx().request_repaint();
                }
                ChainEvent::SelectExpiry(day) => {
                    self.host.request_expiry(day);
                    ui.ctx().request_repaint();
                }
                ChainEvent::SetPaused(paused) => {
                    self.host.set_paused(paused);
                    ui.ctx().request_repaint();
                }
                ChainEvent::Reconnect => {
                    self.host.refresh();
                    ui.ctx().request_repaint();
                }
                ChainEvent::ColumnsChanged(cols) => {
                    save_columns(&self.store, &cols);
                }
            }
        }

        if !self.saved_matches() {
            let next_saved = self.current_saved();
            self.saved = next_saved.clone();
            if let Ok(value) = serde_json::to_value(&next_saved) {
                actions.push(PanelAction::Keep {
                    key: OPTIONS_SETTINGS,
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
        let snap = self.host.snapshot();
        let rows = self
            .view
            .selected_expiry_day()
            .and_then(|day| snap.chains.iter().find(|c| c.expiry.day == day))
            .map(|chain| {
                chain
                    .rows
                    .iter()
                    .take(20)
                    .map(|row| vec![snap.underlying.symbol.to_string(), format!("{:.2}", row.strike)])
                    .collect()
            })
            .unwrap_or_default();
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
        // `OptionChain` renders its own loading / cached / paused states directly on wake.
        true
    }
}
