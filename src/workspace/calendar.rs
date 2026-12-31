//! This tab's economic calendar panel: opened at a release from its marker's popover, listing the
//! week from the shared calendar with the filters the store keeps.

use super::ChartWorkspace;
use crate::clock::now_ms;
use crate::model::timezone::effective_offset_secs;
use crate::ui;
use crate::ui::calendar::panel::{self, Action, PanelState, REMINDERS_KEY, Reminders};
use eframe::egui;
use local_charts_calendar::week;
use local_charts_market_core::lock::lock;

pub(crate) fn show_detached_calendar_panel(
    ui: &mut egui::Ui,
    host: &crate::host::calendar::CalendarHost,
    store: &crate::store::SharedStore,
    state: &mut PanelState,
    reminders_cache: &mut crate::store::frame_cache::ChangeCached<Reminders>,
    replay: Option<i64>,
) -> Option<Action> {
    let now_ms = replay.unwrap_or_else(now_ms);
    let (filters, reminders) = store
        .lock()
        .map(|store| {
            (
                store.calendar_filters(),
                reminders_cache.get(store.change_stamp(), || {
                    store
                        .setting::<Reminders>(REMINDERS_KEY)
                        .unwrap_or_default()
                }),
            )
        })
        .unwrap_or_default();
    let monday = state.monday;
    let week = host.week(ui.ctx(), monday);
    let countries = host.countries(ui.ctx());
    let bls = state.breakdown.map(|report| {
        let post_release = replay.is_none()
            && crate::service::calendar::bls::in_post_release_window(&week.events, report, now_ms);
        host.bls(ui.ctx(), report, post_release)
    });
    let input = panel::Input {
        releases: &week.events,
        answered: week.answered,
        failed: week.error.is_some(),
        countries: &countries,
        filters: &filters,
        reminders: &reminders,
        now_ms,
        replay: replay.is_some(),
        monday,
        tab: 0,
        bls: bls.as_ref(),
    };
    let action = panel::show(ui, state, &input);
    if let Some(Action::RefreshBls(report)) = action {
        host.refresh_bls(ui.ctx(), report);
        return None;
    }
    action
}

impl ChartWorkspace {
    /// A restored replay without its source grid still has a cut. Do not fall back to
    /// today's calendar or show figures from the future while reconstructing that grid.
    pub(crate) fn calendar_replay_ms(&self) -> Option<i64> {
        self.replay.end_ms().or_else(|| self.replay.cut_ms())
    }

    pub(crate) fn dock_calendar(&mut self, state: PanelState) {
        self.calendar_panel = Some(state);
    }

    pub(super) fn toggle_calendar(&mut self) {
        if self.calendar_panel.take().is_none() {
            let now = self.calendar_replay_ms().unwrap_or_else(now_ms);
            self.calendar_panel = Some(PanelState::at(week::local_day(now, effective_offset_secs)));
            self.reclaim_panels
                .push(super::ReclaimPanel::Calendar { preserve_state: true });
        }
    }

    /// Opens the panel where a marker's popover asked for it.
    pub(super) fn take_calendar_requests(&mut self) {
        let asked = self
            .charts
            .iter_mut()
            .filter_map(|chart| chart.chart.take_calendar_request())
            .last();
        if let Some(day) = asked {
            self.calendar_panel = Some(PanelState::at(day));
            self.reclaim_panels.push(super::ReclaimPanel::Calendar {
                preserve_state: false,
            });
        }
    }

    pub(super) fn show_calendar_panel(&mut self, ui: &mut egui::Ui) {
        let replay = self.calendar_replay_ms();
        let (Some(host), Some(state)) = (&self.calendar, &mut self.calendar_panel) else {
            return;
        };
        let now_ms = replay.unwrap_or_else(now_ms);
        let (filters, reminders) = self
            .store
            .lock()
            .map(|store| {
                (
                    store.calendar_filters(),
                    self.calendar_reminders.get(store.change_stamp(), || {
                        store
                            .setting::<Reminders>(REMINDERS_KEY)
                            .unwrap_or_default()
                    }),
                )
            })
            .unwrap_or_default();
        let outcome = ui::watchlist::frame::panel(
            ui,
            egui::Id::unique(("economic_calendar", self.id)),
            [402., 300., 620.],
            |ui| {
                let monday = state.monday;
                let week = host.week(ui.ctx(), monday);
                let countries = host.countries(ui.ctx());
                let bls = state.breakdown.map(|report| {
                    let post_release = replay.is_none()
                        && crate::service::calendar::bls::in_post_release_window(
                            &week.events,
                            report,
                            now_ms,
                        );
                    host.bls(ui.ctx(), report, post_release)
                });
                let input = panel::Input {
                    releases: &week.events,
                    answered: week.answered,
                    failed: week.error.is_some(),
                    countries: &countries,
                    filters: &filters,
                    reminders: &reminders,
                    now_ms,
                    replay: replay.is_some(),
                    monday,
                    tab: self.id,
                    bls: bls.as_ref(),
                };
                panel::show(ui, state, &input)
            },
        );
        let (action, detach) = match outcome {
            ui::watchlist::frame::Outcome::Shown(action) => (action, false),
            ui::watchlist::frame::Outcome::Detach(action) => (action, true),
            ui::watchlist::frame::Outcome::Closed => (Some(Action::Close), false),
        };
        match action {
            Some(Action::Close) => {
                self.calendar_panel = None;
                return;
            }
            Some(Action::SetFilters(filters)) => {
                let result = lock(&self.store).set_calendar_filters(&filters);
                if let Err(error) = result {
                    self.announce(
                        crate::i18n::tr!("Could not save that choice: {error}", error = error),
                        true,
                    );
                }
            }
            Some(Action::SetReminders(next)) => {
                let result = lock(&self.store).set_setting(REMINDERS_KEY, &next);
                if let Err(error) = result {
                    self.announce(
                        crate::i18n::tr!("Could not save that choice: {error}", error = error),
                        true,
                    );
                }
            }
            Some(Action::RefreshBls(report)) => {
                host.refresh_bls(ui.ctx(), report);
            }
            None => {}
        }
        if detach && let Some(state) = self.calendar_panel.take() {
            self.detached_panels
                .push(super::DetachedPanel::Calendar(Box::new(state)));
            ui.ctx().request_repaint();
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::workspace::test_support::empty_workspace;

    #[test]
    fn calendar_without_a_source_grid_keeps_the_replay_cut() {
        let mut workspace = empty_workspace(98);
        assert_eq!(workspace.calendar_replay_ms(), None);
        let cut = 1_800_000_000_000;
        workspace
            .replay
            .start(cut, "AAPL", vec![cut, cut + 60_000], None);
        assert_eq!(workspace.calendar_replay_ms(), Some(cut));
    }
}
