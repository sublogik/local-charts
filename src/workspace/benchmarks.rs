//! Right-rail sidebar & detached-window Benchmarks dock, sharing [`BenchmarksHost`] and
//! [`BenchmarksView`] with the grid panel (`PanelKind::Benchmarks`).

use super::panel::view::benchmarks::benchmark_instrument;
use super::{ChartWorkspace, WorkspaceAction};
use crate::clock::now_ms;
use crate::host::benchmarks::BenchmarksHost;
use crate::i18n::tr;
use crate::model::panel::{PanelKind, RightSlotSpan};
use crate::model::watchlist::WatchlistInstrument;
use crate::store::SharedStore;
use crate::ui::icons::{self, Icon};
use crate::ui::kit;
use crate::ui::panel::benchmarks::{BenchmarksEvent, BenchmarksView};
use crate::ui::theme;
use crate::ui::watchlist::frame;
use eframe::egui;

/// Effects returned by a detached Benchmarks window back to `app::side_panel`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum BenchmarksEffect {
    Close,
    Open(WatchlistInstrument),
    OpenInNewTab(WatchlistInstrument),
    AddChart(WatchlistInstrument),
    AddToWatchlist(WatchlistInstrument),
}

/// Live Benchmarks sidebar / detached-window state.
pub(crate) struct BenchmarksDock {
    host: BenchmarksHost,
    view: BenchmarksView,
}

impl BenchmarksDock {
    pub(crate) fn new(store: &SharedStore) -> Self {
        Self {
            host: BenchmarksHost::new(store.clone()),
            view: BenchmarksView::default(),
        }
    }

    pub(crate) fn sleep(&mut self) {
        self.host.sleep();
    }

    pub(crate) fn wake(&mut self) {
        self.host.wake();
    }
}

impl Drop for BenchmarksDock {
    fn drop(&mut self) {
        self.host.sleep();
    }
}

fn drive_dock(
    ui: &mut egui::Ui,
    dock: &mut BenchmarksDock,
    effects: &mut Vec<BenchmarksEffect>,
) {
    dock.host.sync_prefs();
    let visible_ids = dock.view.active_fetch_ids(dock.host.snapshot(), false);
    dock.host.poll(ui.ctx(), &visible_ids, now_ms());

    let events = dock.view.show(ui, dock.host.snapshot(), false);
    for event in events {
        match event {
            BenchmarksEvent::HideSeries(id) => dock.host.hide_series(id),
            BenchmarksEvent::ShowSeries(id) => dock.host.show_series(id),
            BenchmarksEvent::HideCategory(ind, cat) => dock.host.hide_category(ind, cat),
            BenchmarksEvent::ShowCategory(ind, cat) => dock.host.show_category(ind, cat),
            BenchmarksEvent::HideIndustry(ind) => dock.host.hide_industry(ind),
            BenchmarksEvent::ShowIndustry(ind) => dock.host.show_industry(ind),
            BenchmarksEvent::RestoreAllHidden => dock.host.restore_all_hidden(),
            BenchmarksEvent::SaveOptionalKey(provider, key) => {
                match dock.host.set_optional_key(provider, &key) {
                    Ok(true) => dock
                        .view
                        .set_key_feedback(provider, tr!("Saved locally.").to_owned(), false),
                    Ok(false) => dock.view.set_key_feedback(
                        provider,
                        tr!("Removed local key.").to_owned(),
                        false,
                    ),
                    Err(err) => dock.view.set_key_feedback(provider, err, true),
                }
                ui.ctx().request_repaint();
            }
            BenchmarksEvent::Refresh(ids) => {
                dock.host.force_refresh(&ids);
                ui.ctx().request_repaint();
            }
            BenchmarksEvent::OpenChart { symbol, name } => {
                effects.push(BenchmarksEffect::Open(benchmark_instrument(symbol, name)));
            }
            BenchmarksEvent::OpenInNewTab { symbol, name } => {
                effects.push(BenchmarksEffect::OpenInNewTab(benchmark_instrument(
                    symbol, name,
                )));
            }
            BenchmarksEvent::AddChart { symbol, name } => {
                effects.push(BenchmarksEffect::AddChart(benchmark_instrument(
                    symbol, name,
                )));
            }
            BenchmarksEvent::AddToWatchlist { symbol, name } => {
                effects.push(BenchmarksEffect::AddToWatchlist(benchmark_instrument(
                    symbol, name,
                )));
            }
        }
    }
}

/// Draws a detached Benchmarks panel inside its own `TabWindow`.
pub(crate) fn show_detached_benchmarks_panel(
    ui: &mut egui::Ui,
    dock: &mut BenchmarksDock,
) -> Vec<BenchmarksEffect> {
    let mut effects = Vec::new();
    ui.spacing_mut().item_spacing.y = 0.0;
    let close = frame::head(
        ui,
        Icon::BarChart,
        tr!("Benchmarks"),
        tr!("Close"),
        "",
        25.0,
        |_| {},
    );
    if close {
        effects.push(BenchmarksEffect::Close);
        return effects;
    }
    kit::panel_divider(ui);
    drive_dock(ui, dock, &mut effects);
    effects
}

impl ChartWorkspace {
    pub(crate) fn dock_benchmarks(&mut self, mut dock: BenchmarksDock) {
        dock.wake();
        self.benchmarks_panel = Some(dock);
    }

    pub(super) fn toggle_benchmarks(&mut self) {
        if let Some(mut existing) = self.benchmarks_panel.take() {
            existing.sleep();
        } else {
            self.benchmarks_panel = Some(BenchmarksDock::new(&self.store));
            self.reclaim_panels.push(super::ReclaimPanel::Benchmarks);
        }
    }

    pub(super) fn show_benchmarks_panel(
        &mut self,
        ui: &mut egui::Ui,
        actions: &mut Vec<WorkspaceAction>,
    ) {
        if self.benchmarks_panel.is_none() {
            return;
        }
        let grid_menu = self.right_slot_menu().map(|active| {
            active.and_then(|(kind, span)| (kind == PanelKind::Benchmarks).then_some(span))
        });

        let mut dock = self.benchmarks_panel.take().unwrap();
        let mut grid_pick: Option<Option<RightSlotSpan>> = None;

        let outcome = frame::panel(
            ui,
            egui::Id::unique(("benchmarks_sidebar", self.id)),
            [620., 340., 1080.],
            |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let close = frame::head(
                    ui,
                    Icon::BarChart,
                    tr!("Benchmarks"),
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
                                tr!("Open Benchmarks in grid"),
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
                                            icon: Some(Icon::BarChart),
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
                                            icon: Some(Icon::BarChart),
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
                    return vec![BenchmarksEffect::Close];
                }
                kit::panel_divider(ui);

                let mut effects = Vec::new();
                drive_dock(ui, &mut dock, &mut effects);
                effects
            },
        );

        let ctx = ui.ctx().clone();
        let (effects, detach) = match outcome {
            frame::Outcome::Shown(effects) => (effects, false),
            frame::Outcome::Detach(effects) => (effects, true),
            frame::Outcome::Closed => (vec![BenchmarksEffect::Close], false),
        };

        let mut closed = false;
        for effect in effects {
            match effect {
                BenchmarksEffect::Close => closed = true,
                BenchmarksEffect::Open(item) => self.open_watchlist_instrument(&item, &ctx),
                BenchmarksEffect::OpenInNewTab(item) => {
                    actions.push(WorkspaceAction::OpenWatchlistInNewTab(item));
                }
                BenchmarksEffect::AddChart(item) => {
                    self.add_chart_for(&item.instrument, &ctx);
                }
                BenchmarksEffect::AddToWatchlist(item) => {
                    self.add_option_to_favorites(item, &ctx);
                }
            }
        }

        if let Some(target) = grid_pick {
            dock.sleep();
            self.set_right_slot(
                target.map(|span| (PanelKind::Benchmarks, span)),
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
                .push(super::DetachedPanel::Benchmarks(Box::new(dock)));
            ctx.request_repaint();
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        } else {
            self.benchmarks_panel = Some(dock);
        }
    }
}
