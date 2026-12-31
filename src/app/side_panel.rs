//! Detached right-side panels living as first-class tabs inside [`TabWindow`]s.
//!
//! Clicking "Open in a window" on Alerts, Economic calendar, Object tree, or Data window opens a
//! dedicated `TabWindow` containing only that tool tab (no blank tab). Because it is a real
//! `TabWindow` driven by `show_viewport_deferred`, `degenview-eframe` reveals it after its first
//! painted frame, and users can drag it into any chart window as a tab, tear it back out, or add
//! tabs with `+`. Clicking "Dock in sidebar" closes the tool tab and returns its state to the
//! sidebar in one click.

use super::AppAction;
use super::tabs::{SharedTabs, TabContent, TabSlot, TabState};
use super::window::{WindowEnv, raise_viewport};
use crate::host::portfolio::card::PortfolioCardEnv;
use crate::host::tab::window::TabWindowHost;
use crate::i18n::tr;
use crate::model::watchlist::{EntryId, WatchlistInstrument};
use crate::service::watchlist_quotes::WatchlistQuoteCoordinator;
use crate::ui::alert::dock as alert_dock_ui;
use crate::ui::calendar::panel as calendar_ui;
use crate::ui::chart::symbol_picker::{self, SymbolPicker};
use crate::ui::icons::Icon;
use crate::ui::watchlist::frame::{self, WindowOutcome};
use crate::workspace::{
    BenchmarksDock, BenchmarksEffect, DetachedPanel, DetachedWatchlistInput, OptionChainDock,
    OptionChainEffect, OrderChainsDock, OrderChainsEffect, ReclaimPanel, WatchlistEffect,
    WatchlistPane, show_detached_alert_dock, show_detached_benchmarks_panel,
    show_detached_calendar_panel, show_detached_option_chain_panel,
    show_detached_order_chains_panel, show_detached_watchlist_panel,
};
use eframe::egui;
use local_charts_market_core::InstrumentId;
use local_charts_market_core::lock::lock;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Initial size for a newly opened detached side-panel `TabWindow`: wide enough for the tab strip
/// (`+` and platform window controls) while feeling proportional to a right-side panel.
const INITIAL_WINDOW_SIZE: egui::Vec2 = egui::vec2(460.0, 680.0);
/// Initial size for a detached Option Chain `TabWindow`: wide enough for the full mirrored
/// straddle table and Strategy Builder drawer.
const OPTIONS_WINDOW_SIZE: egui::Vec2 = egui::vec2(960.0, 660.0);
/// Initial size for a detached Benchmarks & Commodities `TabWindow`: wide enough for Split view.
const BENCHMARKS_WINDOW_SIZE: egui::Vec2 = egui::vec2(1040.0, 680.0);

/// Queue of side-panel tab transitions emitted from window callbacks and processed on the root
/// frame where no tab locks are held.
pub(super) type SidePanelQueue = Arc<Mutex<Vec<SidePanelAction>>>;

pub(super) enum SidePanelAction {
    Detach {
        source_tab: u64,
        panel: DetachedPanel,
    },
    Reclaim {
        tab: u64,
        reclaim: ReclaimPanel,
    },
    Dock {
        panel_tab: u64,
    },
    Close {
        panel_tab: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WatchlistOpenHow {
    FocusedChart,
    AddChart,
    NewTab,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Watchlist,
    Alerts,
    Calendar,
    OptionChain,
    OrderChains,
    Benchmarks,
    ObjectTree { tab: u64 },
    DataWindow { tab: u64 },
}

struct DetachedWatchlist {
    owner: u64,
    source_tab: u64,
    pane: WatchlistPane,
    picker: Option<SymbolPicker>,
    quote_coordinator: Option<WatchlistQuoteCoordinator>,
    last_focused_market: Option<InstrumentId>,
    last_alerts: Arc<[crate::model::alert::PriceAlert]>,
}

impl DetachedWatchlist {
    fn new(owner: u64, source_tab: u64, pane: WatchlistPane) -> Self {
        Self {
            owner,
            source_tab,
            pane,
            picker: None,
            quote_coordinator: None,
            last_focused_market: None,
            last_alerts: Arc::from([]),
        }
    }

    fn release_quotes(&mut self) {
        self.pane.forget_demand();
        if let Some(coordinator) = &self.quote_coordinator {
            coordinator.set_sidebar_focus(self.owner, None);
            coordinator.release(self.owner);
            coordinator.release(symbol_picker::quote_owner(self.owner));
        }
    }
}

impl Drop for DetachedWatchlist {
    fn drop(&mut self) {
        self.release_quotes();
    }
}

enum State {
    Watchlist(Box<DetachedWatchlist>),
    Alerts {
        source_tab: u64,
        state: alert_dock_ui::State,
    },
    Calendar {
        source_tab: u64,
        state: calendar_ui::PanelState,
        reminders: crate::store::frame_cache::ChangeCached<calendar_ui::Reminders>,
    },
    OptionChain {
        source_tab: u64,
        dock: Box<OptionChainDock>,
    },
    OrderChains {
        source_tab: u64,
        dock: Box<OrderChainsDock>,
    },
    Benchmarks {
        source_tab: u64,
        dock: Option<Box<BenchmarksDock>>,
    },
    ObjectTree {
        tab: u64,
        chart_id: u64,
    },
    DataWindow {
        tab: u64,
    },
}

/// A detached right-side panel shown as a tab in a `TabWindow`.
pub(super) struct SidePanelTab {
    id: u64,
    state: State,
}

impl SidePanelTab {
    fn new(id: u64, source_tab: u64, panel: DetachedPanel) -> Self {
        let state = match panel {
            DetachedPanel::Watchlist(pane) => {
                State::Watchlist(Box::new(DetachedWatchlist::new(id, source_tab, *pane)))
            }
            DetachedPanel::Alerts(state) => State::Alerts {
                source_tab,
                state: *state,
            },
            DetachedPanel::Calendar(state) => State::Calendar {
                source_tab,
                state: *state,
                reminders: Default::default(),
            },
            DetachedPanel::OptionChain(dock) => State::OptionChain { source_tab, dock },
            DetachedPanel::OrderChains(dock) => State::OrderChains { source_tab, dock },
            DetachedPanel::Benchmarks(dock) => State::Benchmarks {
                source_tab,
                dock: Some(dock),
            },
            DetachedPanel::ObjectTree { chart_id } => State::ObjectTree {
                tab: source_tab,
                chart_id,
            },
            DetachedPanel::DataWindow => State::DataWindow { tab: source_tab },
        };
        Self { id, state }
    }

    pub(super) fn id(&self) -> u64 {
        self.id
    }

    pub(super) fn title(&self) -> String {
        match &self.state {
            State::Watchlist(_) => tr!("Watchlist").to_owned(),
            State::Alerts { .. } => tr!("Alerts").to_owned(),
            State::Calendar { .. } => tr!("Economic calendar").to_owned(),
            State::OptionChain { .. } => tr!("Option chain").to_owned(),
            State::OrderChains { .. } => tr!("Order chains").to_owned(),
            State::Benchmarks { .. } => tr!("Benchmarks").to_owned(),
            State::ObjectTree { .. } => tr!("Object tree").to_owned(),
            State::DataWindow { .. } => tr!("Data window").to_owned(),
        }
    }

    pub(super) fn icon(&self) -> Icon {
        match &self.state {
            State::Watchlist(_) => Icon::Watchlist,
            State::Alerts { .. } => Icon::Bell,
            State::Calendar { .. } => Icon::Calendar,
            State::OptionChain { .. } => Icon::ChainLinked,
            State::OrderChains { .. } => Icon::Repeat,
            State::Benchmarks { .. } => Icon::BarChart,
            State::ObjectTree { .. } => Icon::Layers,
            State::DataWindow { .. } => Icon::DocText,
        }
    }

    fn kind(&self) -> Kind {
        match &self.state {
            State::Watchlist(_) => Kind::Watchlist,
            State::Alerts { .. } => Kind::Alerts,
            State::Calendar { .. } => Kind::Calendar,
            State::OptionChain { .. } => Kind::OptionChain,
            State::OrderChains { .. } => Kind::OrderChains,
            State::Benchmarks { .. } => Kind::Benchmarks,
            State::ObjectTree { tab, .. } => Kind::ObjectTree { tab: *tab },
            State::DataWindow { tab } => Kind::DataWindow { tab: *tab },
        }
    }

    /// Chart tab this panel is strictly bound to, if closing that chart tab should also close
    /// this panel tab.
    pub(super) fn bound_chart_tab(&self) -> Option<u64> {
        match &self.state {
            State::Watchlist(_)
            | State::Alerts { .. }
            | State::Calendar { .. }
            | State::OptionChain { .. }
            | State::OrderChains { .. }
            | State::Benchmarks { .. } => None,
            State::ObjectTree { tab, .. } | State::DataWindow { tab } => Some(*tab),
        }
    }

    /// Chart tab whose `data_window_detached` flag must be cleared when this tab closes.
    pub(super) fn detached_data_window_tab(&self) -> Option<u64> {
        match &self.state {
            State::DataWindow { tab } => Some(*tab),
            _ => None,
        }
    }

    /// Selected list and detail toggle of a detached Watchlist tab, so closing it can keep an idle
    /// source tab's sidebar synced and News's Watchlist scope tracks list switches while detached.
    pub(super) fn detached_watchlist_state(&self) -> Option<(u64, Option<EntryId>, bool)> {
        match &self.state {
            State::Watchlist(wl) => Some((
                wl.source_tab,
                wl.pane.selected_list_id(),
                wl.pane.shows_detail(),
            )),
            _ => None,
        }
    }

    fn matches_reclaim(&self, tab: u64, reclaim: &ReclaimPanel) -> bool {
        matches!(
            (&self.state, reclaim),
            (State::Watchlist(_), ReclaimPanel::Watchlist { .. })
                | (State::Alerts { .. }, ReclaimPanel::Alerts)
                | (State::Calendar { .. }, ReclaimPanel::Calendar { .. })
                | (State::OptionChain { .. }, ReclaimPanel::OptionChain)
                | (State::OrderChains { .. }, ReclaimPanel::OrderChains)
                | (State::Benchmarks { .. }, ReclaimPanel::Benchmarks)
        ) || matches!(
            (&self.state, reclaim),
            (State::ObjectTree { tab: bound, .. }, ReclaimPanel::ObjectTree)
                | (State::DataWindow { tab: bound }, ReclaimPanel::DataWindow)
                if *bound == tab
        )
    }

    fn replace_from(&mut self, source_tab: u64, panel: DetachedPanel) {
        if let State::Watchlist(wl) = &mut self.state {
            wl.release_quotes();
        }
        if let State::OptionChain { dock, .. } = &mut self.state {
            dock.sleep();
        }
        if let State::OrderChains { dock, .. } = &mut self.state {
            dock.sleep();
        }
        if let State::Benchmarks { dock: Some(dock), .. } = &mut self.state {
            dock.sleep();
        }
        self.state = Self::new(self.id, source_tab, panel).state;
    }

    pub(super) fn ui(&mut self, ui: &mut egui::Ui, env: &WindowEnv) {
        let panel_tab = self.id;
        match &mut self.state {
            State::Watchlist(wl) => {
                if !ui.is_visible() || ui.input(|i| i.viewport().minimized == Some(true)) {
                    return;
                }
                ui.ctx().request_repaint_after(Duration::from_secs(1));
                if wl.quote_coordinator.is_none() {
                    wl.quote_coordinator = Some(env.quote_access.coordinator.clone());
                }
                let target_tab = chart_tab_for_dock(&env.tabs, panel_tab, wl.source_tab);
                let replaying = if let Some(tab) = target_tab {
                    if let Some(content) = env.tabs.content(tab)
                        && let Ok(guard) = content.try_lock()
                        && let TabContent::Chart(ws) = &*guard
                    {
                        wl.last_focused_market = ws.focused_instrument();
                        ws.calendar_replay_ms().is_some()
                    } else {
                        false
                    }
                } else {
                    wl.last_focused_market = None;
                    false
                };
                let picker_open = wl.picker.as_ref().is_some_and(SymbolPicker::is_open);
                let modal = ui.ctx().memory(|m| m.top_modal_layer().is_some());
                wl.pane
                    .allow_browsing(!picker_open && !modal && crate::ui::kit::focus::chords_reach(ui));
                let fx_rates = env.alert_fx.with(Clone::clone).unwrap_or_default();
                if let Ok(host) = env.alert_host.try_lock() {
                    wl.last_alerts = host.chart_rules();
                }
                let alerts = Arc::clone(&wl.last_alerts);
                let focused_market = wl.last_focused_market.as_ref();
                let input = DetachedWatchlistInput {
                    watchlist: &env.settings.watchlist,
                    quotes: &env.quote_book,
                    coordinator: &env.quote_access.coordinator,
                    account: Some(&env.account),
                    alerts: &alerts,
                    rates: &fx_rates,
                    news: Some(&env.news),
                    screener: &env.screener,
                    fundamentals: env.fundamentals.as_ref(),
                    cards: Some(&env.card_env),
                    store: &env.store,
                    focused_market,
                    replaying,
                };
                let outcome = frame::window(
                    ui,
                    egui::Id::unique(("watchlist-tab", panel_tab)),
                    |ui| show_detached_watchlist_panel(ui, &mut wl.pane, panel_tab, &input),
                );
                let (effects, dock) = match outcome {
                    WindowOutcome::Shown(effects) => (effects, false),
                    WindowOutcome::Dock(effects) => (effects, true),
                };
                for effect in effects {
                    match effect {
                        WatchlistEffect::Open(item) => {
                            lock(&env.app_actions).push(AppAction::WatchlistOpen {
                                panel_tab,
                                source_tab: wl.source_tab,
                                item,
                                how: WatchlistOpenHow::FocusedChart,
                            });
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                        WatchlistEffect::AddChart(item) => {
                            lock(&env.app_actions).push(AppAction::WatchlistOpen {
                                panel_tab,
                                source_tab: wl.source_tab,
                                item,
                                how: WatchlistOpenHow::AddChart,
                            });
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                        WatchlistEffect::OpenInNewTab(item) => {
                            lock(&env.app_actions).push(AppAction::WatchlistOpen {
                                panel_tab,
                                source_tab: wl.source_tab,
                                item,
                                how: WatchlistOpenHow::NewTab,
                            });
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                        WatchlistEffect::OpenPicker { target, contract } => {
                            if let Some(name) =
                                wl.pane.begin_picker_target(&env.settings.watchlist, target)
                            {
                                let picker = wl
                                    .picker
                                    .get_or_insert_with(|| SymbolPicker::new(env.store.clone()));
                                if let Some(contract) = contract {
                                    picker.open_watchlist_contracts(ui.ctx(), &name, &contract);
                                } else {
                                    picker.open_for_watchlist(&name);
                                }
                            }
                        }
                        WatchlistEffect::CreateAlert(item) => {
                            lock(&env.app_actions).push(AppAction::CreateWatchlistAlert {
                                panel_tab,
                                source_tab: wl.source_tab,
                                item,
                            });
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                        WatchlistEffect::EditAlert(id) => {
                            let alert = lock(&env.alert_host)
                                .chart_rules()
                                .iter()
                                .find(|rule| rule.id == id)
                                .cloned();
                            if let Some(tab) = target_tab
                                && let Some(content) = env.tabs.content(tab)
                                && let Ok(mut content) = content.try_lock()
                                && let TabContent::Chart(ws) = &mut *content
                            {
                                if !ws.has_alert_draft()
                                    && let Some(alert) = &alert
                                {
                                    ws.edit_price_alert(alert);
                                }
                                drop(content);
                                repaint_tab_window(ui.ctx(), &env.tabs, tab, true, true);
                            } else {
                                lock(&env.app_actions).push(AppAction::EditPriceAlert(id));
                                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                            }
                        }
                        WatchlistEffect::SetAlertState { id, state } => {
                            lock(&env.app_actions).push(AppAction::SetAlertState { id, state });
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                        WatchlistEffect::OpenAlerts => {
                            lock(&env.app_actions).push(AppAction::OpenAlerts);
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                        WatchlistEffect::OpenPortfolio => {
                            lock(&env.app_actions).push(AppAction::OpenPortfolio);
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                        WatchlistEffect::ReadNews(target) => {
                            lock(&env.app_actions).push(AppAction::ReadNews(target));
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                        WatchlistEffect::OpenFinancials { instrument, place } => {
                            lock(&env.app_actions)
                                .push(AppAction::OpenFinancials(instrument, Some(place)));
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                        WatchlistEffect::OpenSecSettings => {
                            lock(&env.app_actions).push(AppAction::OpenSecSettings);
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                    }
                }
                show_detached_watchlist_picker(ui.ctx(), wl, env, panel_tab);
                if dock {
                    push_action(ui.ctx(), env, SidePanelAction::Dock { panel_tab });
                }
            }
            State::Alerts { source_tab, state } => {
                if ui.is_visible() && ui.input(|i| i.viewport().minimized != Some(true)) {
                    ui.ctx().request_repaint_after(Duration::from_secs(1));
                }
                let target_tab = chart_tab_for_dock(&env.tabs, panel_tab, *source_tab);
                let fx_rates = env.alert_fx.with(Clone::clone).unwrap_or_default();
                let outcome = frame::window(ui, egui::Id::unique(("alerts-tab", panel_tab)), |ui| {
                    let content = target_tab.and_then(|tab| env.tabs.content(tab));
                    let locked = content.as_ref().and_then(|c| c.try_lock().ok());
                    let workspace = locked.as_deref().and_then(|c| match c {
                        TabContent::Chart(ws) => Some(&**ws),
                        _ => None,
                    });
                    show_detached_alert_dock(
                        ui,
                        state,
                        &env.alert_host,
                        &env.alert_scripts,
                        &env.store,
                        &env.quote_book,
                        &fx_rates,
                        workspace,
                    )
                });
                let (action, dock) = match outcome {
                    WindowOutcome::Shown(action) => (action, false),
                    WindowOutcome::Dock(action) => (action, true),
                };
                match action {
                    Some(alert_dock_ui::Action::Close) => {
                        push_action(ui.ctx(), env, SidePanelAction::Close { panel_tab });
                        return;
                    }
                    Some(alert_dock_ui::Action::Open(target)) => {
                        lock(&env.app_actions).push(AppAction::ShowAlertCenter(target));
                        ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                    }
                    Some(alert_dock_ui::Action::Create) => {
                        if let Some(tab) = target_tab
                            && let Some(content) = env.tabs.content(tab)
                            && let Ok(mut content) = content.try_lock()
                            && let TabContent::Chart(ws) = &mut *content
                        {
                            if !ws.has_alert_draft() {
                                ws.open_alert_creator();
                            }
                            drop(content);
                            repaint_tab_window(ui.ctx(), &env.tabs, tab, true, true);
                        }
                    }
                    Some(alert_dock_ui::Action::Edit(id)) => {
                        let alert = env.alert_host.lock().ok().and_then(|host| {
                            host.chart_rules()
                                .iter()
                                .find(|rule| rule.id == id)
                                .cloned()
                        });
                        if let Some(tab) = target_tab
                            && let Some(content) = env.tabs.content(tab)
                            && let Ok(mut content) = content.try_lock()
                            && let TabContent::Chart(ws) = &mut *content
                        {
                            if !ws.has_alert_draft()
                                && let Some(alert) = &alert
                            {
                                ws.edit_price_alert(alert);
                            }
                            drop(content);
                            repaint_tab_window(ui.ctx(), &env.tabs, tab, true, true);
                        } else {
                            lock(&env.app_actions).push(AppAction::EditPriceAlert(id));
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                    }
                    None => {}
                }
                if dock {
                    push_action(ui.ctx(), env, SidePanelAction::Dock { panel_tab });
                }
            }
            State::Calendar {
                source_tab,
                state,
                reminders,
            } => {
                let target_tab = chart_tab_for_dock(&env.tabs, panel_tab, *source_tab);
                let replay = target_tab
                    .and_then(|tab| env.tabs.content(tab))
                    .and_then(|content| {
                        let content = content.try_lock().ok()?;
                        match &*content {
                            TabContent::Chart(ws) => ws.calendar_replay_ms(),
                            _ => None,
                        }
                    });
                let outcome = frame::window(
                    ui,
                    egui::Id::unique(("economic_calendar-tab", panel_tab)),
                    |ui| {
                        show_detached_calendar_panel(
                            ui,
                            &env.calendar,
                            &env.store,
                            state,
                            reminders,
                            replay,
                        )
                    },
                );
                let (action, dock) = match outcome {
                    WindowOutcome::Shown(action) => (action, false),
                    WindowOutcome::Dock(action) => (action, true),
                };
                match action {
                    Some(calendar_ui::Action::Close) => {
                        push_action(ui.ctx(), env, SidePanelAction::Close { panel_tab });
                        return;
                    }
                    Some(calendar_ui::Action::SetFilters(filters)) => {
                        let _ = lock(&env.store).set_calendar_filters(&filters);
                        repaint_all_tab_windows(ui.ctx(), &env.tabs);
                    }
                    Some(calendar_ui::Action::SetReminders(next)) => {
                        let _ = lock(&env.store).set_setting(calendar_ui::REMINDERS_KEY, &next);
                        repaint_all_tab_windows(ui.ctx(), &env.tabs);
                    }
                    Some(calendar_ui::Action::RefreshBls(_)) | None => {}
                }
                if dock {
                    push_action(ui.ctx(), env, SidePanelAction::Dock { panel_tab });
                }
            }
            State::OptionChain { source_tab, dock } => {
                if !ui.is_visible() || ui.input(|i| i.viewport().minimized == Some(true)) {
                    dock.sleep();
                    return;
                }
                dock.wake();
                let target_tab = chart_tab_for_dock(&env.tabs, panel_tab, *source_tab);
                let (focused_market, targets) = target_tab
                    .and_then(|tab| env.tabs.content(tab))
                    .and_then(|content| {
                        let guard = content.try_lock().ok()?;
                        match &*guard {
                            TabContent::Chart(ws) => Some((
                                ws.focused_instrument(),
                                ws.option_chain_chart_targets(),
                            )),
                            _ => None,
                        }
                    })
                    .unwrap_or_default();
                let outcome = frame::window(
                    ui,
                    egui::Id::unique(("option_chain-tab", panel_tab)),
                    |ui| {
                        show_detached_option_chain_panel(
                            ui,
                            dock,
                            &env.store,
                            &env.quote_book,
                            focused_market.as_ref(),
                            &targets,
                        )
                    },
                );
                let (effects, want_dock) = match outcome {
                    WindowOutcome::Shown(effects) => (effects, false),
                    WindowOutcome::Dock(effects) => (effects, true),
                };
                for effect in effects {
                    match effect {
                        OptionChainEffect::Close => {
                            dock.sleep();
                            push_action(ui.ctx(), env, SidePanelAction::Close { panel_tab });
                            return;
                        }
                        OptionChainEffect::Open(item) => {
                            lock(&env.app_actions).push(AppAction::WatchlistOpen {
                                panel_tab,
                                source_tab: *source_tab,
                                item,
                                how: WatchlistOpenHow::FocusedChart,
                            });
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                        OptionChainEffect::OpenInChart { chart_id, item } => {
                            if let Some(tab) = target_tab
                                && let Some(content) = env.tabs.content(tab)
                                && let Ok(mut guard) = content.try_lock()
                                && let TabContent::Chart(ws) = &mut *guard
                            {
                                ws.open_option_in_chart(chart_id, &item, ui.ctx());
                                drop(guard);
                                repaint_tab_window(ui.ctx(), &env.tabs, tab, true, false);
                            } else {
                                lock(&env.app_actions).push(AppAction::WatchlistOpen {
                                    panel_tab,
                                    source_tab: *source_tab,
                                    item,
                                    how: WatchlistOpenHow::FocusedChart,
                                });
                                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                            }
                        }
                        OptionChainEffect::OpenInNewTab(item) => {
                            lock(&env.app_actions).push(AppAction::WatchlistOpen {
                                panel_tab,
                                source_tab: *source_tab,
                                item,
                                how: WatchlistOpenHow::NewTab,
                            });
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                        OptionChainEffect::AddToWatchlist(item) => {
                            if let Some(tab) = target_tab
                                && let Some(content) = env.tabs.content(tab)
                                && let Ok(mut guard) = content.try_lock()
                                && let TabContent::Chart(ws) = &mut *guard
                            {
                                ws.add_option_to_favorites(item, ui.ctx());
                                drop(guard);
                                repaint_tab_window(ui.ctx(), &env.tabs, tab, false, false);
                            }
                        }
                    }
                }
                if want_dock {
                    push_action(ui.ctx(), env, SidePanelAction::Dock { panel_tab });
                }
            }
            State::OrderChains { source_tab, dock } => {
                if !ui.is_visible() || ui.input(|i| i.viewport().minimized == Some(true)) {
                    dock.sleep();
                    return;
                }
                let target_tab = chart_tab_for_dock(&env.tabs, panel_tab, *source_tab);
                let focused_market = target_tab
                    .and_then(|tab| env.tabs.content(tab))
                    .and_then(|content| {
                        let guard = content.try_lock().ok()?;
                        match &*guard {
                            TabContent::Chart(ws) => ws.focused_instrument(),
                            _ => None,
                        }
                    });
                let outcome = frame::window(
                    ui,
                    egui::Id::unique(("order_chains-tab", panel_tab)),
                    |ui| {
                        show_detached_order_chains_panel(
                            ui,
                            dock,
                            &env.store,
                            &env.paper_host,
                            Some(&env.account),
                            &env.quote_book,
                            focused_market.as_ref(),
                        )
                    },
                );
                let (effects, want_dock) = match outcome {
                    WindowOutcome::Shown(effects) => (effects, false),
                    WindowOutcome::Dock(effects) => (effects, true),
                };
                for effect in effects {
                    match effect {
                        OrderChainsEffect::Close => {
                            dock.sleep();
                            push_action(ui.ctx(), env, SidePanelAction::Close { panel_tab });
                            return;
                        }
                        OrderChainsEffect::OpenUnderlying(item) => {
                            lock(&env.app_actions).push(AppAction::WatchlistOpen {
                                panel_tab,
                                source_tab: *source_tab,
                                item,
                                how: WatchlistOpenHow::FocusedChart,
                            });
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                    }
                }
                if want_dock {
                    push_action(ui.ctx(), env, SidePanelAction::Dock { panel_tab });
                }
            }
            State::Benchmarks { source_tab, dock } => {
                let Some(dock) = dock.as_mut() else {
                    push_action(ui.ctx(), env, SidePanelAction::Close { panel_tab });
                    return;
                };
                if !ui.is_visible() || ui.input(|i| i.viewport().minimized == Some(true)) {
                    dock.sleep();
                    return;
                }
                dock.wake();
                let target_tab = chart_tab_for_dock(&env.tabs, panel_tab, *source_tab);
                let outcome = frame::window(
                    ui,
                    egui::Id::unique(("benchmarks-tab", panel_tab)),
                    |ui| show_detached_benchmarks_panel(ui, dock),
                );
                let (effects, want_dock) = match outcome {
                    WindowOutcome::Shown(effects) => (effects, false),
                    WindowOutcome::Dock(effects) => (effects, true),
                };
                for effect in effects {
                    match effect {
                        BenchmarksEffect::Close => {
                            dock.sleep();
                            push_action(ui.ctx(), env, SidePanelAction::Close { panel_tab });
                            return;
                        }
                        BenchmarksEffect::Open(item) => {
                            lock(&env.app_actions).push(AppAction::WatchlistOpen {
                                panel_tab,
                                source_tab: *source_tab,
                                item,
                                how: WatchlistOpenHow::FocusedChart,
                            });
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                        BenchmarksEffect::OpenInNewTab(item) => {
                            lock(&env.app_actions).push(AppAction::WatchlistOpen {
                                panel_tab,
                                source_tab: *source_tab,
                                item,
                                how: WatchlistOpenHow::NewTab,
                            });
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                        BenchmarksEffect::AddChart(item) => {
                            lock(&env.app_actions).push(AppAction::WatchlistOpen {
                                panel_tab,
                                source_tab: *source_tab,
                                item,
                                how: WatchlistOpenHow::AddChart,
                            });
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                        BenchmarksEffect::AddToWatchlist(item) => {
                            if let Some(tab) = target_tab
                                && let Some(content) = env.tabs.content(tab)
                                && let Ok(mut guard) = content.try_lock()
                                && let TabContent::Chart(ws) = &mut *guard
                            {
                                ws.add_option_to_favorites(item, ui.ctx());
                                drop(guard);
                                repaint_tab_window(ui.ctx(), &env.tabs, tab, false, false);
                            }
                        }
                    }
                }
                if want_dock {
                    push_action(ui.ctx(), env, SidePanelAction::Dock { panel_tab });
                }
            }
            State::ObjectTree { tab, chart_id } => {
                let tab = *tab;
                let Some(content) = env.tabs.content(tab) else {
                    push_action(ui.ctx(), env, SidePanelAction::Close { panel_tab });
                    return;
                };
                let outcome = frame::window(ui, egui::Id::unique(("object_tree", tab)), |ui| {
                    let Ok(mut content) = content.try_lock() else {
                        return (false, false);
                    };
                    let TabContent::Chart(ws) = &mut *content else {
                        return (true, false);
                    };
                    ws.show_detached_tree_panel(ui, chart_id)
                });
                match outcome {
                    WindowOutcome::Shown((true, _)) | WindowOutcome::Dock((true, _)) => {
                        push_action(ui.ctx(), env, SidePanelAction::Close { panel_tab });
                    }
                    WindowOutcome::Dock((false, _)) => {
                        push_action(ui.ctx(), env, SidePanelAction::Dock { panel_tab });
                    }
                    WindowOutcome::Shown((false, interacted)) => {
                        if interacted {
                            repaint_tab_window(ui.ctx(), &env.tabs, tab, false, false);
                        }
                    }
                }
            }
            State::DataWindow { tab } => {
                if ui.is_visible() && ui.input(|i| i.viewport().minimized != Some(true)) {
                    ui.ctx().request_repaint_after(Duration::from_millis(250));
                }
                let tab = *tab;
                let Some(content) = env.tabs.content(tab) else {
                    push_action(ui.ctx(), env, SidePanelAction::Close { panel_tab });
                    return;
                };
                let outcome = frame::window(ui, egui::Id::unique(("chart_data", tab)), |ui| {
                    let Ok(mut content) = content.try_lock() else {
                        return false;
                    };
                    let TabContent::Chart(ws) = &mut *content else {
                        return true;
                    };
                    ws.show_detached_data_window(ui)
                });
                match outcome {
                    WindowOutcome::Shown(true) | WindowOutcome::Dock(true) => {
                        push_action(ui.ctx(), env, SidePanelAction::Close { panel_tab });
                    }
                    WindowOutcome::Dock(false) => {
                        push_action(ui.ctx(), env, SidePanelAction::Dock { panel_tab });
                    }
                    WindowOutcome::Shown(false) => {}
                }
            }
        }
    }
}

fn show_detached_watchlist_picker(
    ctx: &egui::Context,
    wl: &mut DetachedWatchlist,
    env: &WindowEnv,
    panel_tab: u64,
) {
    let owner = symbol_picker::quote_owner(panel_tab);
    let Some(picker) = wl.picker.as_mut() else {
        wl.pane.clear_picker_target();
        return;
    };
    if !picker.is_open() {
        symbol_picker::watchlists::warm(ctx, &env.settings.watchlist);
        wl.pane.clear_picker_target();
        return;
    }
    if picker.wants_watchlists() {
        picker.update_watchlists(ctx, &env.settings.watchlist);
    }
    if picker.wants_home() {
        let account = env.account.view();
        picker.set_account(Some(&account));
    }
    if picker.wants_portfolios() {
        picker.set_portfolios(env.card_env.portfolios());
    }
    if picker.wants_own_series() {
        picker.set_own_series(symbol_picker::search::own_series());
    }
    picker.set_chart_slot(None);
    picker.attach_quotes(env.quote_access.clone(), owner);
    picker.set_overlay_styles(&[]);
    let in_list: Vec<InstrumentId> = wl
        .pane
        .picker_target()
        .map(|list_id| {
            let store = lock(&env.settings.watchlist);
            store
                .lists()
                .iter()
                .find(|list| list.id == list_id)
                .map(|list| {
                    list.instruments()
                        .map(|item| item.instrument.clone())
                        .collect()
                })
                .unwrap_or_default()
        })
        .unwrap_or_default();
    let output = picker.show(
        ctx,
        &symbol_picker::Env {
            on_tab: &[],
            quote: None,
            replacing: None,
            overlaid: &[],
            can_overlay: false,
            cards_on_tab: &[],
            in_list: &in_list,
        },
    );
    match output {
        Some(symbol_picker::Output::Watchlist(result)) => {
            let mut item = WatchlistInstrument::from_market(
                result.source,
                &result.symbol,
                &result.full_symbol,
            );
            item.image_url = result
                .event
                .as_ref()
                .and_then(|event| event.image_url.clone());
            if let Some(Err(_)) = wl
                .pane
                .add_to_picker_target(&env.settings.watchlist, item)
            {
                picker.close();
            }
        }
        Some(symbol_picker::Output::WatchlistCard(card)) => {
            let scope = PortfolioCardEnv::portfolios(&env.card_env);
            let item = WatchlistInstrument::for_card(card, &card.scope_name(&scope));
            if let Some(Err(_)) = wl
                .pane
                .add_to_picker_target(&env.settings.watchlist, item)
            {
                picker.close();
            }
        }
        Some(symbol_picker::Output::OpenAlpacaSettings) => {
            lock(&env.app_actions).push(AppAction::OpenAlpacaSettings);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Some(symbol_picker::Output::OpenStockSettings(source)) => {
            lock(&env.app_actions).push(AppAction::OpenStockSettings(source));
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Some(symbol_picker::Output::OpenOandaSettings) => {
            lock(&env.app_actions).push(AppAction::OpenOandaSettings);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Some(symbol_picker::Output::OpenTiingoSettings) => {
            lock(&env.app_actions).push(AppAction::OpenTiingoSettings);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Some(symbol_picker::Output::OpenBitpandaSettings) => {
            lock(&env.app_actions).push(AppAction::OpenBitpandaSettings);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Some(symbol_picker::Output::OpenTwelveDataSettings) => {
            lock(&env.app_actions).push(AppAction::OpenTwelveDataSettings);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        _ => {}
    }
    if !picker.is_open() {
        wl.pane.clear_picker_target();
        env.quote_access.coordinator.release(owner);
    }
}

fn push_action(ctx: &egui::Context, env: &WindowEnv, action: SidePanelAction) {
    lock(&env.side_panels).push(action);
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}

/// Picks the chart/blank tab to dock an app-wide detached panel into:
/// 1. The active chart/blank tab of another visible window (ordered by most recent charts first),
/// 2. The most recently focused chart/blank tab (e.g. when the panel was dragged as a tab into
///    the same chart window),
/// 3. The original `preferred` source tab if still open,
/// 4. Any open chart/blank tab.
pub(super) fn chart_tab_for_dock(tabs: &SharedTabs, skip_tab: u64, preferred: u64) -> Option<u64> {
    let is_tool_tab = |tab: u64| {
        tab != skip_tab
            && tabs.content(tab).is_some_and(|content| {
                content.try_lock().is_ok_and(|content| {
                    matches!(&*content, TabContent::Chart(ws) if ws.shows_chart_tools())
                })
            })
    };
    let windows = tabs.windows().snapshot();
    let recent = tabs.recent_charts();
    let active_tabs: Vec<u64> = windows.iter().map(|(w, _)| w.active).collect();
    // 1. Most recently used chart tab that is currently visible/active in a window.
    if let Some(&tab) = recent
        .iter()
        .find(|&&tab| active_tabs.contains(&tab) && is_tool_tab(tab))
    {
        return Some(tab);
    }
    // 2. Any currently active chart/blank tab in any window.
    if let Some(&tab) = active_tabs.iter().find(|&&tab| is_tool_tab(tab)) {
        return Some(tab);
    }
    // 3. Most recently used chart/blank tab (covers dragging the tool tab into a chart window).
    if let Some(&tab) = recent.iter().find(|&&tab| is_tool_tab(tab)) {
        return Some(tab);
    }
    // 4. Original source tab, else any open chart/blank tab.
    if is_tool_tab(preferred) {
        return Some(preferred);
    }
    windows
        .iter()
        .flat_map(|(w, _)| w.tabs.iter().copied())
        .find(|&tab| is_tool_tab(tab))
}

fn repaint_tab_window(
    ctx: &egui::Context,
    tabs: &SharedTabs,
    tab: u64,
    select: bool,
    focus: bool,
) {
    let windows = tabs.windows().snapshot();
    let Some((window, _)) = windows.iter().find(|(w, _)| w.tabs.contains(&tab)) else {
        return;
    };
    let vp = TabWindowHost::viewport_id(window.id);
    if select && window.active != tab {
        tabs.windows().select_tab(tab);
    }
    if focus {
        raise_viewport(ctx, vp);
    } else if select || window.active == tab {
        ctx.request_repaint_of(vp);
    }
}

fn repaint_all_tab_windows(ctx: &egui::Context, tabs: &SharedTabs) {
    for (window, _) in tabs.windows().snapshot() {
        ctx.request_repaint_of(TabWindowHost::viewport_id(window.id));
    }
}

enum DockPayload {
    Watchlist {
        source_tab: u64,
        pane: Box<WatchlistPane>,
    },
    Alerts {
        source_tab: u64,
        state: alert_dock_ui::State,
    },
    Calendar {
        source_tab: u64,
        state: calendar_ui::PanelState,
    },
    OptionChain {
        source_tab: u64,
        dock: Box<OptionChainDock>,
    },
    OrderChains {
        source_tab: u64,
        dock: Box<OrderChainsDock>,
    },
    Benchmarks {
        source_tab: u64,
        dock: Box<BenchmarksDock>,
    },
    ObjectTree {
        tab: u64,
        chart_id: u64,
    },
    DataWindow {
        tab: u64,
    },
}

impl TabState {
    pub(super) fn handle_side_panel_action(
        &mut self,
        ctx: &egui::Context,
        action: SidePanelAction,
    ) {
        match action {
            SidePanelAction::Detach { source_tab, panel } => {
                self.detach_side_panel(ctx, source_tab, panel);
            }
            SidePanelAction::Reclaim { tab, reclaim } => {
                self.reclaim_side_panel(ctx, tab, reclaim);
            }
            SidePanelAction::Dock { panel_tab } => {
                self.dock_side_panel(ctx, panel_tab);
            }
            SidePanelAction::Close { panel_tab } => {
                self.windows().close_tab(panel_tab);
                self.drop_closed(ctx);
                self.repaint_windows(ctx);
            }
        }
    }

    fn detach_side_panel(&mut self, ctx: &egui::Context, source_tab: u64, panel: DetachedPanel) {
        let want = match &panel {
            DetachedPanel::Watchlist(_) => Kind::Watchlist,
            DetachedPanel::Alerts(_) => Kind::Alerts,
            DetachedPanel::Calendar(_) => Kind::Calendar,
            DetachedPanel::OptionChain(_) => Kind::OptionChain,
            DetachedPanel::OrderChains(_) => Kind::OrderChains,
            DetachedPanel::Benchmarks(_) => Kind::Benchmarks,
            DetachedPanel::ObjectTree { .. } => Kind::ObjectTree { tab: source_tab },
            DetachedPanel::DataWindow => Kind::DataWindow { tab: source_tab },
        };
        let window_size = match want {
            Kind::OptionChain | Kind::OrderChains => OPTIONS_WINDOW_SIZE,
            Kind::Benchmarks => BENCHMARKS_WINDOW_SIZE,
            _ => INITIAL_WINDOW_SIZE,
        };
        if want == Kind::Watchlist {
            self.shared().set_watchlist_detached(true);
        }
        if let Some(existing) = self.find(
            |content| matches!(content, TabContent::SidePanel(tab) if tab.kind() == want),
        ) {
            if let Some(content) = self.content(existing)
                && let Ok(mut content) = content.lock()
                && let TabContent::SidePanel(tab) = &mut *content
            {
                tab.replace_from(source_tab, panel);
            }
            if let Some(own) = self.window_of(existing)
                && self.windows().tabs_of(own).len() > 1
            {
                self.windows().detach_tab_sized(existing, window_size);
            }
            self.show(ctx, existing);
            self.repaint_windows(ctx);
            return;
        }
        let id = self.allocate_id();
        let tab = SidePanelTab::new(id, source_tab, panel);
        self.track(TabSlot::new(TabContent::SidePanel(Box::new(tab))));
        self.windows().new_window_sized(id, window_size);
        self.show(ctx, id);
        self.repaint_windows(ctx);
    }

    fn reclaim_side_panel(&mut self, ctx: &egui::Context, tab: u64, reclaim: ReclaimPanel) {
        let Some(panel_tab) = self.find(|content| {
            matches!(content, TabContent::SidePanel(panel) if panel.matches_reclaim(tab, &reclaim))
        }) else {
            // If a deferred watchlist shortcut arrived after the detached Watchlist already
            // closed in the same frame, still apply it to `tab` so the keypress is never lost.
            if let ReclaimPanel::Watchlist {
                shortcut: Some(shortcut),
            } = reclaim
                && let Some(content) = self.content(tab)
                && let Ok(mut content) = content.lock()
                && let TabContent::Chart(ws) = &mut *content
            {
                ws.set_watchlist_detached(false);
                ws.apply_watchlist_shortcut(shortcut, ctx);
                self.repaint_windows(ctx);
            }
            return;
        };
        let mut deferred_shortcut = None;
        let payload = self.content(panel_tab).and_then(|content| {
            let mut content = content.lock().ok()?;
            let TabContent::SidePanel(panel) = &mut *content else {
                return None;
            };
            match (&mut panel.state, &reclaim) {
                (State::Watchlist(wl), ReclaimPanel::Watchlist { shortcut }) => {
                    wl.release_quotes();
                    deferred_shortcut = shortcut.clone();
                    Some(DockPayload::Watchlist {
                        source_tab: tab,
                        pane: Box::new(std::mem::take(&mut wl.pane)),
                    })
                }
                (State::Alerts { state, .. }, ReclaimPanel::Alerts) => {
                    Some(DockPayload::Alerts {
                        source_tab: tab,
                        state: std::mem::take(state),
                    })
                }
                (
                    State::Calendar { state, .. },
                    ReclaimPanel::Calendar {
                        preserve_state: true,
                    },
                ) => Some(DockPayload::Calendar {
                    source_tab: tab,
                    state: std::mem::replace(state, calendar_ui::PanelState::at(0)),
                }),
                (State::OptionChain { dock, .. }, ReclaimPanel::OptionChain) => {
                    let placeholder = Box::new(OptionChainDock::empty());
                    Some(DockPayload::OptionChain {
                        source_tab: tab,
                        dock: std::mem::replace(dock, placeholder),
                    })
                }
                (State::OrderChains { dock, .. }, ReclaimPanel::OrderChains) => {
                    let placeholder = Box::new(OrderChainsDock::new());
                    Some(DockPayload::OrderChains {
                        source_tab: tab,
                        dock: std::mem::replace(dock, placeholder),
                    })
                }
                (State::Benchmarks { dock, .. }, ReclaimPanel::Benchmarks) => {
                    dock.take().map(|dock| DockPayload::Benchmarks {
                        source_tab: tab,
                        dock,
                    })
                }
                _ => None,
            }
        });
        if matches!(reclaim, ReclaimPanel::Watchlist { .. }) {
            self.shared().set_watchlist_detached(false);
        }
        if let Some(content) = self.content(tab)
            && let Ok(mut content) = content.lock()
            && let TabContent::Chart(ws) = &mut *content
        {
            match payload {
                Some(DockPayload::Watchlist { pane, .. }) => {
                    ws.dock_watchlist(*pane);
                    if let Some(shortcut) = deferred_shortcut {
                        ws.apply_watchlist_shortcut(shortcut, ctx);
                    }
                }
                Some(DockPayload::Alerts { state, .. }) => ws.dock_alerts(state),
                Some(DockPayload::Calendar { state, .. }) => ws.dock_calendar(state),
                Some(DockPayload::OptionChain { dock, .. }) => ws.dock_option_chain(*dock),
                Some(DockPayload::OrderChains { dock, .. }) => ws.dock_order_chains(*dock),
                Some(DockPayload::Benchmarks { dock, .. }) => ws.dock_benchmarks(*dock),
                _ => {}
            }
            if reclaim == ReclaimPanel::DataWindow {
                ws.set_data_window_detached(false);
            }
        }
        self.windows().close_tab(panel_tab);
        self.drop_closed(ctx);
        self.repaint_windows(ctx);
    }

    fn dock_side_panel(&mut self, ctx: &egui::Context, panel_tab: u64) {
        let Some(content) = self.content(panel_tab) else {
            return;
        };
        let payload = {
            let mut guard = lock(&content);
            let TabContent::SidePanel(panel) = &mut *guard else {
                return;
            };
            match &mut panel.state {
                State::Watchlist(wl) => {
                    wl.release_quotes();
                    DockPayload::Watchlist {
                        source_tab: wl.source_tab,
                        pane: Box::new(std::mem::take(&mut wl.pane)),
                    }
                }
                State::Alerts { source_tab, state } => DockPayload::Alerts {
                    source_tab: *source_tab,
                    state: std::mem::take(state),
                },
                State::Calendar { source_tab, state, .. } => DockPayload::Calendar {
                    source_tab: *source_tab,
                    state: std::mem::replace(state, calendar_ui::PanelState::at(0)),
                },
                State::OptionChain { source_tab, dock } => {
                    let placeholder = Box::new(OptionChainDock::empty());
                    DockPayload::OptionChain {
                        source_tab: *source_tab,
                        dock: std::mem::replace(dock, placeholder),
                    }
                }
                State::OrderChains { source_tab, dock } => {
                    let placeholder = Box::new(OrderChainsDock::new());
                    DockPayload::OrderChains {
                        source_tab: *source_tab,
                        dock: std::mem::replace(dock, placeholder),
                    }
                }
                State::Benchmarks { source_tab, dock } => {
                    let Some(dock) = dock.take() else {
                        return;
                    };
                    DockPayload::Benchmarks {
                        source_tab: *source_tab,
                        dock,
                    }
                }
                State::ObjectTree { tab, chart_id } => DockPayload::ObjectTree {
                    tab: *tab,
                    chart_id: *chart_id,
                },
                State::DataWindow { tab } => DockPayload::DataWindow { tab: *tab },
            }
        };
        let target = match &payload {
            DockPayload::Watchlist { source_tab, .. }
            | DockPayload::Alerts { source_tab, .. }
            | DockPayload::Calendar { source_tab, .. }
            | DockPayload::OptionChain { source_tab, .. }
            | DockPayload::OrderChains { source_tab, .. }
            | DockPayload::Benchmarks { source_tab, .. } => {
                chart_tab_for_dock(self.shared(), panel_tab, *source_tab)
            }
            DockPayload::ObjectTree { tab, .. } | DockPayload::DataWindow { tab } => {
                self.content(*tab).is_some().then_some(*tab)
            }
        };
        let Some(target_tab) = target else {
            // No chart tab exists to dock into; keep the detached tab and restore its state.
            let mut guard = lock(&content);
            if let TabContent::SidePanel(panel) = &mut *guard {
                match (&mut panel.state, payload) {
                    (State::Watchlist(wl), DockPayload::Watchlist { pane, .. }) => {
                        wl.pane = *pane;
                    }
                    (State::Alerts { state: slot, .. }, DockPayload::Alerts { state, .. }) => {
                        *slot = state;
                    }
                    (State::Calendar { state: slot, .. }, DockPayload::Calendar { state, .. }) => {
                        *slot = state;
                    }
                    (
                        State::OptionChain { dock: slot, .. },
                        DockPayload::OptionChain { dock, .. },
                    ) => {
                        *slot = dock;
                    }
                    (
                        State::OrderChains { dock: slot, .. },
                        DockPayload::OrderChains { dock, .. },
                    ) => {
                        *slot = dock;
                    }
                    (
                        State::Benchmarks { dock: slot, .. },
                        DockPayload::Benchmarks { dock, .. },
                    ) => {
                        *slot = Some(dock);
                    }
                    _ => {}
                }
            }
            return;
        };
        if matches!(payload, DockPayload::Watchlist { .. }) {
            self.shared().set_watchlist_detached(false);
        }
        if let Some(target_content) = self.content(target_tab)
            && let Ok(mut target_content) = target_content.lock()
            && let TabContent::Chart(ws) = &mut *target_content
        {
            match payload {
                DockPayload::Watchlist { pane, .. } => ws.dock_watchlist(*pane),
                DockPayload::Alerts { state, .. } => ws.dock_alerts(state),
                DockPayload::Calendar { state, .. } => ws.dock_calendar(state),
                DockPayload::OptionChain { dock, .. } => ws.dock_option_chain(*dock),
                DockPayload::OrderChains { dock, .. } => ws.dock_order_chains(*dock),
                DockPayload::Benchmarks { dock, .. } => ws.dock_benchmarks(*dock),
                DockPayload::ObjectTree { chart_id, .. } => ws.dock_object_tree(chart_id),
                DockPayload::DataWindow { .. } => ws.dock_data_window(),
            }
        }
        self.windows().close_tab(panel_tab);
        self.drop_closed(ctx);
        self.show(ctx, target_tab);
        self.repaint_windows(ctx);
    }
}

#[cfg(test)]
#[path = "side_panel_tests.rs"]
mod tests;
