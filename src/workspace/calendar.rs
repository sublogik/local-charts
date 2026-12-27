//! This tab's economic calendar panel: opened at a release from its marker's popover, listing the
//! week from the shared calendar with the filters the store keeps.

use super::ChartWorkspace;
use crate::clock::now_ms;
use crate::model::timezone::effective_offset_secs;
use crate::ui;
use crate::ui::calendar::panel::{self, Action, PanelState, Reminders};
use eframe::egui;
use local_charts_calendar::week;
use local_charts_calendar::{EconomicEvent, Importance};
use local_charts_market_core::lock::lock;
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

const REMINDERS_KEY: &str = "calendar.reminders.v1";
static FIRED_REMINDERS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// Checks already-loaded economic events against `reminders` and returns newly due notifications.
/// Never triggers any network request.
pub(super) fn due_reminders(
    events: &[EconomicEvent],
    reminders: &Reminders,
    now_ms: i64,
    fired: &mut HashSet<String>,
) -> Vec<(String, i64)> {
    if !reminders.enabled {
        return Vec::new();
    }
    let lead_ms = reminders.lead_minutes.clamp(1, 120) * 60_000;
    let mut due = Vec::new();
    for event in events {
        if reminders.high_only && event.importance != Importance::High {
            continue;
        }
        let delta = event.at_ms - now_ms;
        if (0..=lead_ms).contains(&delta) {
            let key = format!("{}:{}:{}", event.country, event.name, event.at_ms);
            if fired.len() >= 512 {
                fired.clear();
            }
            if fired.insert(key) {
                due.push((event.name.clone(), (delta + 59_999) / 60_000));
            }
        }
    }
    due
}

static LAST_REMINDER_CHECK_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
const REMINDER_CHECK_EVERY_MS: i64 = 15_000;

impl ChartWorkspace {
    pub(super) fn tick_calendar_reminders(&mut self) {
        let now = now_ms();
        let last = LAST_REMINDER_CHECK_MS.load(std::sync::atomic::Ordering::Relaxed);
        if now - last < REMINDER_CHECK_EVERY_MS {
            return;
        }
        LAST_REMINDER_CHECK_MS.store(now, std::sync::atomic::Ordering::Relaxed);
        let Some(host) = &self.calendar else { return };
        let reminders: Reminders = lock(&self.store).setting(REMINDERS_KEY).unwrap_or_default();
        if !reminders.enabled {
            return;
        }
        let known = host.known();
        if known.events.is_empty() {
            return;
        }
        let due = due_reminders(&known.events, &reminders, now, &mut lock(&FIRED_REMINDERS));
        for (title, mins) in due {
            let body = format!("{title} · {mins}m");
            crate::service::alert::macos_notifications::send_desktop_toast(
                format!("calendar-reminder:{title}:{mins}"),
                "Local Charts — Economic calendar".to_owned(),
                body.clone(),
            );
            self.announce(body, false);
        }
    }

    pub(super) fn toggle_calendar(&mut self) {
        if self.calendar_panel.take().is_none() {
            let now = self.replay.end_ms().unwrap_or_else(now_ms);
            self.calendar_panel = Some(PanelState::at(week::local_day(now, effective_offset_secs)));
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
        }
    }

    pub(super) fn show_calendar_panel(&mut self, ui: &mut egui::Ui) {
        let (Some(host), Some(state)) = (&self.calendar, &mut self.calendar_panel) else {
            return;
        };
        let now_ms = self.replay.end_ms().unwrap_or_else(now_ms);
        let (filters, reminders) = self
            .store
            .lock()
            .map(|store| {
                (
                    store.calendar_filters(),
                    store
                        .setting::<Reminders>(REMINDERS_KEY)
                        .unwrap_or_default(),
                )
            })
            .unwrap_or_default();
        let action = egui::Panel::right(egui::Id::unique(("economic_calendar", self.id)))
            .resizable(true)
            .default_size(402.0)
            .min_size(300.0)
            .max_size(620.0)
            .frame(
                egui::Frame::new()
                    .fill(ui::theme::chrome())
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ui, |ui| {
                let monday = state.monday;
                let week = host.week(ui.ctx(), monday);
                let countries = host.countries(ui.ctx());
                let input = panel::Input {
                    releases: &week.events,
                    answered: week.answered,
                    failed: week.error.is_some(),
                    countries: &countries,
                    filters: &filters,
                    reminders: &reminders,
                    now_ms,
                    monday,
                    tab: self.id,
                };
                panel::show(ui, state, &input)
            })
            .inner;
        match action {
            Some(Action::Close) => self.calendar_panel = None,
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
            None => {}
        }
    }
}

#[cfg(test)]
mod reminder_tests {
    use super::*;
    use local_charts_calendar::Sector;

    fn event(name: &str, at_ms: i64, importance: Importance) -> EconomicEvent {
        EconomicEvent {
            name: name.to_owned(),
            country: "us".to_owned(),
            at_ms,
            importance,
            sector: Some(Sector::Prices),
            actual: None,
            forecast: None,
            prior: None,
            unit: local_charts_calendar::Unit {
                percent: true,
                scale: None,
            },
            digits: 1,
            exact_time: true,
        }
    }

    #[test]
    fn reminders_fire_once_inside_lead_window_and_respect_importance() {
        let now = 1_800_000_000_000;
        let events = vec![
            event("US CPI", now + 10 * 60_000, Importance::High),
            event("Minor release", now + 10 * 60_000, Importance::Low),
            event("Later release", now + 40 * 60_000, Importance::High),
            event("Past release", now - 60_000, Importance::High),
        ];
        let mut fired = HashSet::new();
        let off = Reminders::default();
        assert!(due_reminders(&events, &off, now, &mut fired).is_empty());

        let on = Reminders {
            enabled: true,
            lead_minutes: 15,
            high_only: true,
        };
        let first = due_reminders(&events, &on, now, &mut fired);
        assert_eq!(first, vec![("US CPI".to_owned(), 10)]);
        // Deduplicated on subsequent ticks.
        assert!(due_reminders(&events, &on, now + 5_000, &mut fired).is_empty());
    }
}
