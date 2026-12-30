//! The two alert editors share local delivery hours and a small, explicitly saved
//! preset library. Opening the form never reads a preset or changes a destination.

use crate::i18n::{datetime, tr};
use crate::model::alert::draft::PriceAlertDraft;
use crate::model::alert::pine::PineAlertSnapshot;
use crate::model::alert::preset::{AlertPreset, Fields, NamedPreset};
use crate::model::alert::schedule::NotificationSchedule;
#[cfg(test)]
use crate::model::timezone::ChartTimezone;
use crate::store::SharedStore;
use crate::ui::icons::Icon;
use crate::ui::kit::{self, size};
use crate::ui::theme;
use eframe::egui::{self, Id, Ui};
use local_charts_market_core::lock::lock;

#[derive(Clone, Debug, Default)]
pub(super) struct Editor {
    hours_open: bool,
    hours: NotificationSchedule,
    presets_open: bool,
    presets: Vec<NamedPreset>,
    name: String,
    deleting: Option<NamedPreset>,
    notice: Option<&'static str>,
    pub(super) typing: bool,
}

impl Editor {
    pub(super) fn price(&mut self, ui: &mut Ui, store: &SharedStore, draft: &mut PriceAlertDraft) {
        let mut settings = AlertPreset::price(draft);
        if let Some(picked) = self.show(
            ui,
            store,
            &mut settings,
            draft.watch.scheduled || draft.is_new() || draft.schedule.is_none(),
        ) {
            picked.apply_price(draft);
        } else {
            draft.schedule = settings.schedule;
        }
    }

    pub(super) fn script(
        &mut self,
        ui: &mut Ui,
        store: &SharedStore,
        draft: &mut PineAlertSnapshot,
    ) {
        let mut settings = AlertPreset::script(draft);
        if let Some(picked) = self.show(ui, store, &mut settings, false) {
            picked.apply_script(draft);
        } else {
            draft.schedule = settings.schedule;
        }
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        store: &SharedStore,
        settings: &mut AlertPreset,
        gated: bool,
    ) -> Option<AlertPreset> {
        self.typing = false;
        let id = ui.make_persistent_id("alert-delivery");
        let mut enabled = settings.schedule.is_some();
        if let Some(existing) = settings.schedule {
            self.hours = existing;
        }
        let detail = settings
            .schedule
            .as_ref()
            .map_or_else(|| tr!("Any time").to_owned(), summary);
        kit::folding_toggle_card(
            ui,
            id.with("hours"),
            Icon::Clock,
            tr!("Notification schedule"),
            &detail,
            &mut enabled,
            &mut self.hours_open,
            |ui| {
                self.typing = hours(ui, &mut self.hours, gated);
            },
        );
        settings.schedule = enabled.then_some(self.hours);

        ui.add_space(8.0);
        let mut chosen = None;
        kit::card_frame(false).inner_margin(0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if kit::disclosure::row(
                ui,
                id.with("presets"),
                self.presets_open,
                tr!("Alert presets"),
                "",
                &[],
                false,
            )
            .clicked()
            {
                self.presets_open = !self.presets_open;
                self.deleting = None;
                self.notice = None;
                if self.presets_open {
                    self.reload(store);
                }
            }
            if self.presets_open {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing = egui::vec2(8., 8.);
                        chosen = self.library(ui, id, store, *settings);
                    });
            }
        });
        chosen
    }

    fn reload(&mut self, store: &SharedStore) {
        match lock(store).alert_presets() {
            Ok(rows) => self.presets = rows,
            Err(_) => {
                self.presets.clear();
                self.notice = Some(tr!("Could not read saved alert presets."));
            }
        }
    }

    fn library(
        &mut self,
        ui: &mut Ui,
        id: Id,
        store: &SharedStore,
        settings: AlertPreset,
    ) -> Option<AlertPreset> {
        let help = match settings.fields {
            Fields::Price { .. } => tr!(
                "Save the condition, percentage, frequency, sound and schedule locally. Enter a fresh price for each symbol. Notes and webhooks stay with the alert."
            ),
            Fields::Script { .. } => tr!(
                "Save desktop notifications, sound and schedule locally. The script, inputs, message and webhooks stay with the alert."
            ),
        };
        note(ui, help);
        let mut remove = None;
        let mut picked = None;
        for preset in self
            .presets
            .iter()
            .filter(|p| p.settings.same_kind(&settings))
        {
            ui.push_id(&preset.name, |ui| {
                kit::divider(ui);
                ui.add(
                    egui::Label::new(kit::text(
                        &preset.name,
                        size::CALLOUT,
                        kit::SEMIBOLD,
                        theme::text_primary(),
                    ))
                    .wrap(),
                );
                if self.deleting.as_ref() == Some(preset) {
                    ui.horizontal_wrapped(|ui| {
                        note(ui, tr!("Delete this preset?"));
                        if kit::sheet_button(ui, tr!("Cancel"), false, true).clicked() {
                            self.deleting = None;
                        }
                        if kit::sheet_button(ui, tr!("Delete"), false, true).clicked() {
                            remove = Some(preset.clone());
                        }
                    });
                } else {
                    ui.horizontal_wrapped(|ui| {
                        if kit::sheet_button(ui, tr!("Apply"), false, true).clicked() {
                            picked = Some(preset.settings);
                            self.deleting = None;
                        }
                        if kit::sheet_button(ui, tr!("Remove"), false, true).clicked() {
                            self.deleting = Some(preset.clone());
                        }
                        let when = preset
                            .settings
                            .schedule
                            .as_ref()
                            .map_or_else(|| tr!("Any time").to_owned(), summary);
                        note(ui, &when);
                    });
                }
            });
        }
        if let Some(item) = remove {
            self.deleting = None;
            self.notice = match lock(store).remove_alert_preset(&item) {
                Ok(true) => None,
                Ok(false) => Some(tr!("That preset changed. Review the latest version.")),
                Err(_) => Some(tr!("Could not update saved alert presets.")),
            };
            self.reload(store);
        }
        kit::divider(ui);
        let text_id = id.with("name");
        ui.horizontal(|ui| {
            let width = (ui.available_width()
                - kit::sheet_button_width(ui, tr!("Save preset"), false)
                - 8.)
                .max(50.);
            let focused = ui.memory(|m| m.has_focus(text_id));
            kit::field_frame(focused).show(ui, |ui| {
                let response = kit::plain_field(
                    ui,
                    text_id,
                    &mut self.name,
                    tr!("Preset name"),
                    size::CALLOUT,
                    kit::REGULAR,
                    (width - 24.).max(28.),
                );
                self.typing |= response.has_focus();
                if response.changed() {
                    self.notice = None;
                }
            });
            let can_save = !self.name.trim().is_empty() && self.name.chars().count() <= 64;
            if kit::sheet_button(ui, tr!("Save preset"), false, can_save).clicked() {
                let item = NamedPreset {
                    settings,
                    name: self.name.trim().to_owned(),
                };
                self.notice = match lock(store).add_alert_preset(&item) {
                    Ok(true) => {
                        self.name.clear();
                        Some(tr!("Preset saved."))
                    }
                    Ok(false) => Some(tr!("Choose a different preset name.")),
                    Err(_) => Some(tr!("Could not update saved alert presets.")),
                };
                self.reload(store);
            }
        });
        if self.name.chars().count() > 64 {
            note(ui, tr!("Use up to 64 characters."));
        } else if let Some(text) = self.notice {
            note(ui, text);
        }
        if let Some(preset) = picked {
            self.presets_open = false;
            self.hours_open = preset.schedule.is_some();
            self.hours = preset.schedule.unwrap_or_default();
            self.notice = None;
            ui.ctx().request_repaint();
        }
        picked
    }
}

fn note(ui: &mut Ui, text: &str) {
    ui.add(
        egui::Label::new(kit::text(
            text,
            size::CAPTION,
            kit::REGULAR,
            theme::text_secondary(),
        ))
        .wrap(),
    );
}

fn summary(schedule: &NotificationSchedule) -> String {
    let Some(first) = schedule.days.iter().find(|d| d.enabled) else {
        return tr!("All days muted").to_owned();
    };
    let zone = schedule
        .zone
        .iana_name()
        .unwrap_or_default()
        .replace('_', " ");
    if schedule
        .days
        .iter()
        .filter(|d| d.enabled)
        .any(|d| d != first)
    {
        return tr!("Custom hours · {zone}", zone = zone);
    }
    let begin = schedule
        .days
        .iter()
        .position(|d| d.enabled)
        .unwrap_or_default();
    let last = schedule
        .days
        .iter()
        .rposition(|d| d.enabled)
        .unwrap_or(begin);
    if schedule.days[begin..=last].iter().any(|d| !d.enabled) {
        return tr!("Custom hours · {zone}", zone = zone);
    }
    let days = if begin == last {
        datetime::weekday_short(begin).to_owned()
    } else {
        format!(
            "{}–{}",
            datetime::weekday_short(begin),
            datetime::weekday_short(last)
        )
    };
    let start = format_minute(first.start);
    let end = format_minute(first.end);
    tr!(
        "{days} · {start}–{end} · {zone}",
        days = days,
        start = start,
        end = end,
        zone = zone
    )
}

fn hours(ui: &mut Ui, schedule: &mut NotificationSchedule, gated: bool) -> bool {
    ui.spacing_mut().item_spacing = egui::vec2(8., 5.);
    let mut typing = false;
    note(
        ui,
        if gated {
            tr!("Only prices during these hours can trigger this alert.")
        } else {
            tr!(
                "Outside these hours, sounds, banners and desktop notifications are muted. Alerts still trigger, including one-time alerts. History and webhooks continue."
            )
        },
    );
    ui.add_space(4.);
    note(ui, tr!("Time zone"));
    if let Some(zone) = crate::ui::settings::fixed_zone(ui, schedule.zone) {
        schedule.zone = zone;
    }
    ui.add_space(4.);
    for (index, day) in schedule.days.iter_mut().enumerate() {
        let weekday = datetime::weekday_short(index);
        ui.push_id(index, |ui| {
            ui.horizontal(|ui| {
                kit::switch(ui, &mut day.enabled, &datetime::weekday_name(index));
                ui.label(kit::text(
                    weekday,
                    size::CALLOUT,
                    kit::MEDIUM,
                    theme::text_primary(),
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_enabled_ui(day.enabled, |ui| {
                        typing |= time_field(ui, &mut day.end, tr!("End"));
                        note(ui, "–");
                        typing |= time_field(ui, &mut day.start, tr!("Start"));
                    });
                });
            });
        });
    }
    ui.add_space(4.);
    note(
        ui,
        tr!(
            "Use 24-hour time. An earlier end continues overnight. Equal times allow the whole day."
        ),
    );
    typing
}

fn time_field(ui: &mut Ui, minute: &mut u16, label: &str) -> bool {
    let reply = ui
        .add_sized(
            egui::vec2(62., 24.),
            egui::DragValue::new(minute)
                .range(0..=1439)
                .speed(1.0)
                .custom_formatter(|value, _| format_minute(value as u16))
                .custom_parser(|text| parse_minute(text).map(f64::from)),
        )
        .on_hover_text(label);
    reply.has_focus()
}

fn format_minute(value: u16) -> String {
    format!("{:02}:{:02}", value / 60, value % 60)
}

fn parse_minute(text: &str) -> Option<u16> {
    let text = text.trim();
    let (hours, minutes) = text.split_once(':').or_else(|| {
        let split = text.len().checked_sub(2)?;
        text.split_at_checked(split)
    })?;
    if !(1..=2).contains(&hours.len())
        || minutes.len() != 2
        || !hours
            .bytes()
            .chain(minutes.bytes())
            .all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let h: u16 = hours.parse().ok()?;
    let m: u16 = minutes.parse().ok()?;
    (h < 24 && m < 60).then_some(h * 60 + m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::alert::{AlertAsset, draft::Direction};
    use crate::store::Store;
    use crate::ui::render_tests::Clicker;
    use local_charts_market_core::{DataSource, InstrumentId};

    #[test]
    fn minute_inputs_round_trip_and_reject_partial_or_out_of_day_values() {
        for minute in 0..1440 {
            assert_eq!(parse_minute(&format_minute(minute)), Some(minute));
        }
        assert_eq!(parse_minute(" 930 "), Some(570));
        assert_eq!(parse_minute("9:30"), Some(570));
        for bad in [
            "24:00", "9:7", "12:60", "-203", "é9", "foo", "", "00000", "23:60",
        ] {
            assert_eq!(parse_minute(bad), None, "{bad}");
        }
    }

    #[test]
    fn notification_hours_and_presets_work_in_the_editor() {
        let store = std::sync::Arc::new(std::sync::Mutex::new(Store::open_in_memory().unwrap()));
        let mut state = Editor {
            name: "Morning".into(),
            ..Default::default()
        };
        let asset = AlertAsset::new(InstrumentId::new(DataSource::Ibkr, "AAPL"), "AAPL", "Apple");
        let mut draft = PriceAlertDraft::new(asset, None);
        draft.direction = Direction::Below;
        draft.target = "123".into();
        let mut screen = Clicker::new(egui::vec2(462., 850.));
        let mut body = |ui: &mut Ui| {
            egui::Frame::new().inner_margin(14).show(ui, |ui| {
                ui.set_width(ui.available_width());
                state.price(ui, &store, &mut draft);
            });
        };
        for _ in 0..4 {
            screen.frame(Vec::new(), &mut body);
        }
        screen.click_text("Notification schedule", &mut body);
        assert!(!screen.rects_of("Time zone").is_empty());
        screen.save("alert-hours", &mut body);
        screen.click_text("New York", &mut body);
        assert!(screen.popup_open());
        screen.save("alert-hours-zone-menu", &mut body);
        screen.click_text("UTC", &mut body);
        screen.click_text("Alert presets", &mut body);
        screen.click_text("Save preset", &mut body);
        screen.save("alert-presets", &mut body);
        let entries = lock(&store).alert_presets().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].settings.schedule.unwrap().zone,
            ChartTimezone::Utc
        );
        screen.click_text("Apply", &mut body);
        assert!(screen.rects_of("Remove").is_empty());
        screen.click_text("Alert presets", &mut body);
        screen.click_text("Remove", &mut body);
        assert!(!screen.rects_of("Delete this preset?").is_empty());
        screen.click_text("Delete", &mut body);
        assert!(lock(&store).alert_presets().unwrap().is_empty());
        assert!(draft.target.is_empty(), "price must be chosen afresh");
        assert_eq!(draft.schedule.unwrap().zone, ChartTimezone::Utc);
    }
}
