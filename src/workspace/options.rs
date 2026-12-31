//! Right-rail sidebar & detached-window Option Chain dock, sharing [`OptionChainHost`] and
//! [`OptionChain`] with the grid panel (`PanelKind::OptionChain`).

use super::panel::view::options::{chart_targets, load_saved_columns, save_columns};
use super::{ChartWorkspace, WorkspaceAction};
use crate::clock::now_ms;
use crate::host::options::OptionChainHost;
use crate::host::options::adapter::contract_instrument;
use crate::i18n::tr;
use crate::model::panel::{PanelKind, RightSlotSpan};
use crate::model::watchlist::WatchlistInstrument;
use crate::service::watchlist_quotes::WatchlistQuoteBook;
use crate::store::SharedStore;
use crate::ui::icons::{self, Icon};
use crate::ui::kit;
use crate::ui::panel::options::{ChainEvent, ChartTarget, OptionChain, WorkspaceContext};
use crate::ui::theme;
use crate::ui::watchlist::frame;
use eframe::egui;
use local_charts_market_core::InstrumentId;

/// Effects returned by a detached Option Chain window back to `app::side_panel`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum OptionChainEffect {
    Close,
    Open(WatchlistInstrument),
    OpenInChart {
        chart_id: u64,
        item: WatchlistInstrument,
    },
    OpenInNewTab(WatchlistInstrument),
    AddToWatchlist(WatchlistInstrument),
}

/// Live Option Chain sidebar / detached-window state.
pub(crate) struct OptionChainDock {
    host: OptionChainHost,
    view: OptionChain,
}

impl OptionChainDock {
    pub(crate) fn empty() -> Self {
        Self {
            host: OptionChainHost::new(),
            view: OptionChain::default(),
        }
    }

    pub(crate) fn new(store: &SharedStore) -> Self {
        let mut view = OptionChain::default();
        view.set_columns(load_saved_columns(store));
        Self {
            host: OptionChainHost::new(),
            view,
        }
    }

    pub(crate) fn sleep(&mut self) {
        self.host.sleep();
    }

    pub(crate) fn wake(&mut self) {
        self.host.wake();
    }
}

impl Drop for OptionChainDock {
    fn drop(&mut self) {
        self.host.sleep();
    }
}

/// Draws a detached Option Chain inside its own `TabWindow`.
pub(crate) fn show_detached_option_chain_panel(
    ui: &mut egui::Ui,
    dock: &mut OptionChainDock,
    store: &SharedStore,
    quotes: &WatchlistQuoteBook,
    focused_market: Option<&InstrumentId>,
    targets: &[ChartTarget],
) -> Vec<OptionChainEffect> {
    let mut effects = Vec::new();
    ui.spacing_mut().item_spacing.y = 0.0;
    let close = frame::head(
        ui,
        Icon::ChainLinked,
        tr!("Option chain"),
        tr!("Close"),
        "",
        25.0,
        |_| {},
    );
    if close {
        effects.push(OptionChainEffect::Close);
        return effects;
    }
    kit::panel_divider(ui);

    dock.host.sync_linked(focused_market);
    let cal_day = dock.view.calendar_expiry_day();
    dock.host.poll(ui.ctx(), Some(quotes), cal_day, now_ms());

    let linked_symbol = focused_market.map(|m| m.source.display_symbol(&m.symbol));
    let wctx = WorkspaceContext {
        charts: targets,
        linked: focused_market.is_some(),
        linked_symbol: linked_symbol.as_deref(),
        manual_override: dock.host.is_manual_override(),
    };
    let events = dock
        .view
        .show_workspace(ui, dock.host.snapshot(), &wctx);
    let source = dock.host.source();
    for event in events {
        match event {
            ChainEvent::Open(c) => {
                effects.push(OptionChainEffect::Open(contract_instrument(source, &c)));
            }
            ChainEvent::OpenInChart { chart_id, contract } => {
                effects.push(OptionChainEffect::OpenInChart {
                    chart_id,
                    item: contract_instrument(source, &contract),
                });
            }
            ChainEvent::OpenInNewTab(c) => {
                effects.push(OptionChainEffect::OpenInNewTab(contract_instrument(
                    source, &c,
                )));
            }
            ChainEvent::AddToWatchlist(c) => {
                effects.push(OptionChainEffect::AddToWatchlist(contract_instrument(
                    source, &c,
                )));
            }
            ChainEvent::SetUnderlying(raw) => {
                if let Some(occ) = dock.host.set_underlying_input(&raw) {
                    dock.view
                        .set_filter(local_charts_market_core::market::option::strike_text(
                            occ.strike(),
                        ));
                }
                ui.ctx().request_repaint();
            }
            ChainEvent::FollowLinked => {
                dock.host.follow_linked(focused_market);
                ui.ctx().request_repaint();
            }
            ChainEvent::SetSource(next) => {
                dock.host.set_source(next);
                ui.ctx().request_repaint();
            }
            ChainEvent::SelectExpiry(day) => {
                dock.host.request_expiry(day);
                ui.ctx().request_repaint();
            }
            ChainEvent::SetPaused(paused) => {
                dock.host.set_paused(paused);
                ui.ctx().request_repaint();
            }
            ChainEvent::Reconnect => {
                dock.host.refresh();
                ui.ctx().request_repaint();
            }
            ChainEvent::ColumnsChanged(cols) => save_columns(store, &cols),
        }
    }
    effects
}

impl ChartWorkspace {
    pub(crate) fn dock_option_chain(&mut self, mut dock: OptionChainDock) {
        dock.wake();
        self.option_chain_panel = Some(dock);
    }

    pub(crate) fn option_chain_chart_targets(&self) -> Vec<ChartTarget> {
        chart_targets(&self.charts, self.shared_timeframe)
    }

    pub(crate) fn open_option_in_chart(
        &mut self,
        chart_id: u64,
        item: &WatchlistInstrument,
        ctx: &egui::Context,
    ) {
        if self.replace_chart_market(chart_id, item, None, ctx) {
            self.focus_chart(chart_id);
        }
    }

    pub(crate) fn add_option_to_favorites(
        &mut self,
        item: WatchlistInstrument,
        ctx: &egui::Context,
    ) {
        let favorites = local_charts_market_core::lock::lock(&self.watchlist).favorites();
        let requests = self.apply_watchlist_actions(
            vec![crate::ui::watchlist::sidebar::WatchlistAction::AddToList {
                list: favorites,
                item,
            }],
            ctx,
        );
        self.error_outbox.extend(requests);
    }

    pub(super) fn toggle_option_chain(&mut self) {
        if let Some(mut existing) = self.option_chain_panel.take() {
            existing.sleep();
        } else {
            self.option_chain_panel = Some(OptionChainDock::new(&self.store));
            self.reclaim_panels.push(super::ReclaimPanel::OptionChain);
        }
    }

    pub(super) fn show_option_chain_panel(
        &mut self,
        ui: &mut egui::Ui,
        actions: &mut Vec<WorkspaceAction>,
    ) {
        if self.option_chain_panel.is_none() {
            return;
        }
        let focused = self.focused_instrument();
        let targets = chart_targets(&self.charts, self.shared_timeframe);
        let grid_menu = self.right_slot_menu().map(|active| {
            active.and_then(|(kind, span)| (kind == PanelKind::OptionChain).then_some(span))
        });

        let mut dock = self.option_chain_panel.take().unwrap();
        let quotes = &self.quote_book;
        let store = &self.store;
        let mut grid_pick: Option<Option<RightSlotSpan>> = None;

        let outcome = frame::panel(
            ui,
            egui::Id::unique(("option_chain_sidebar", self.id)),
            [560., 340., 960.],
            |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let close = frame::head(
                    ui,
                    Icon::ChainLinked,
                    tr!("Option chain"),
                    tr!("Close"),
                    "",
                    25.0,
                    |ui| {
                        if let Some(active) = grid_menu {
                            let trigger = icons::button(
                                ui,
                                Icon::ChartGrid,
                                25.0,
                                if active.is_some() {
                                    theme::text_primary()
                                } else {
                                    theme::text_secondary()
                                },
                                tr!("Open Option chain in grid"),
                            );
                            let top = tr!("Top-right slot");
                            let both = tr!("Both right-hand slots");
                            let restore = tr!("Restore original charts");
                            let labels: &[&str] = if active.is_some() {
                                &[top, both, restore]
                            } else {
                                &[top, both]
                            };
                            if let Some(picked) = kit::fitted_menu(
                                ui,
                                &trigger,
                                egui::RectAlign::BOTTOM_END,
                                labels,
                                |ui| {
                                    let mut pick = None;
                                    if kit::menu_row(
                                        ui,
                                        kit::MenuRow {
                                            icon: Some(Icon::ChainLinked),
                                            checked: active == Some(RightSlotSpan::TopRight),
                                            ..kit::MenuRow::new(top)
                                        },
                                    )
                                    .clicked()
                                    {
                                        pick = Some(Some(RightSlotSpan::TopRight));
                                        ui.close();
                                    }
                                    if kit::menu_row(
                                        ui,
                                        kit::MenuRow {
                                            icon: Some(Icon::ChainLinked),
                                            checked: active == Some(RightSlotSpan::BothRight),
                                            ..kit::MenuRow::new(both)
                                        },
                                    )
                                    .clicked()
                                    {
                                        pick = Some(Some(RightSlotSpan::BothRight));
                                        ui.close();
                                    }
                                    if active.is_some() {
                                        kit::menu_separator(ui);
                                        if kit::menu_item(ui, Icon::ResetView, restore, true, false)
                                        {
                                            pick = Some(None);
                                            ui.close();
                                        }
                                    }
                                    pick
                                },
                            )
                            .flatten()
                            {
                                grid_pick = Some(picked);
                            }
                        }
                    },
                );
                if close {
                    return vec![OptionChainEffect::Close];
                }
                kit::panel_divider(ui);

                dock.host.sync_linked(focused.as_ref());
                let cal_day = dock.view.calendar_expiry_day();
                dock.host.poll(ui.ctx(), Some(quotes), cal_day, now_ms());

                let linked_symbol = focused
                    .as_ref()
                    .map(|m| m.source.display_symbol(&m.symbol));
                let wctx = WorkspaceContext {
                    charts: &targets,
                    linked: focused.is_some(),
                    linked_symbol: linked_symbol.as_deref(),
                    manual_override: dock.host.is_manual_override(),
                };
                let events = dock
                    .view
                    .show_workspace(ui, dock.host.snapshot(), &wctx);
                let source = dock.host.source();
                let mut effects = Vec::new();
                for event in events {
                    match event {
                        ChainEvent::Open(c) => {
                            effects.push(OptionChainEffect::Open(contract_instrument(source, &c)));
                        }
                        ChainEvent::OpenInChart { chart_id, contract } => {
                            effects.push(OptionChainEffect::OpenInChart {
                                chart_id,
                                item: contract_instrument(source, &contract),
                            });
                        }
                        ChainEvent::OpenInNewTab(c) => {
                            effects.push(OptionChainEffect::OpenInNewTab(contract_instrument(
                                source, &c,
                            )));
                        }
                        ChainEvent::AddToWatchlist(c) => {
                            effects.push(OptionChainEffect::AddToWatchlist(contract_instrument(
                                source, &c,
                            )));
                        }
                        ChainEvent::SetUnderlying(raw) => {
                            if let Some(occ) = dock.host.set_underlying_input(&raw) {
                                dock.view.set_filter(
                                    local_charts_market_core::market::option::strike_text(
                                        occ.strike(),
                                    ),
                                );
                            }
                            ui.ctx().request_repaint();
                        }
                        ChainEvent::FollowLinked => {
                            dock.host.follow_linked(focused.as_ref());
                            ui.ctx().request_repaint();
                        }
                        ChainEvent::SetSource(next) => {
                            dock.host.set_source(next);
                            ui.ctx().request_repaint();
                        }
                        ChainEvent::SelectExpiry(day) => {
                            dock.host.request_expiry(day);
                            ui.ctx().request_repaint();
                        }
                        ChainEvent::SetPaused(paused) => {
                            dock.host.set_paused(paused);
                            ui.ctx().request_repaint();
                        }
                        ChainEvent::Reconnect => {
                            dock.host.refresh();
                            ui.ctx().request_repaint();
                        }
                        ChainEvent::ColumnsChanged(cols) => save_columns(store, &cols),
                    }
                }
                effects
            },
        );

        let ctx = ui.ctx().clone();
        let (effects, detach) = match outcome {
            frame::Outcome::Shown(effects) => (effects, false),
            frame::Outcome::Detach(effects) => (effects, true),
            frame::Outcome::Closed => (vec![OptionChainEffect::Close], false),
        };

        let mut closed = false;
        for effect in effects {
            match effect {
                OptionChainEffect::Close => closed = true,
                OptionChainEffect::Open(item) => self.open_watchlist_instrument(&item, &ctx),
                OptionChainEffect::OpenInChart { chart_id, item } => {
                    self.open_option_in_chart(chart_id, &item, &ctx);
                }
                OptionChainEffect::OpenInNewTab(item) => {
                    actions.push(WorkspaceAction::OpenWatchlistInNewTab(item));
                }
                OptionChainEffect::AddToWatchlist(item) => {
                    self.add_option_to_favorites(item, &ctx);
                }
            }
        }

        if let Some(target) = grid_pick {
            dock.sleep();
            self.set_right_slot(
                target.map(|span| (PanelKind::OptionChain, span)),
                None,
                &ctx,
            );
            ctx.request_repaint();
            return;
        }

        if closed {
            dock.sleep();
            return;
        }

        if detach {
            self.detached_panels
                .push(super::DetachedPanel::OptionChain(Box::new(dock)));
            ctx.request_repaint();
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        } else {
            self.option_chain_panel = Some(dock);
        }
    }
}
