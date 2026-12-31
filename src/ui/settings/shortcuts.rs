//! Click an action, then press a chord. A conflict never changes the existing action silently.
use super::window::{SettingsAction, SettingsSection, page_contents};
use crate::i18n::tr;
use crate::ui::{
    icons::Icon,
    kit,
    shortcut::custom::{self, Change, Entry},
    theme,
};
use eframe::egui::{self, Event, Key, Ui, vec2};

#[derive(Default)]
pub struct State {
    query: String,
    listening: Option<Entry>,
    conflict: Option<Change>,
    reset_all: bool,
    reserved: bool,
    pub failed: bool,
}
impl State {
    pub(super) fn capturing(&self) -> bool {
        self.listening.is_some() || self.reset_all
    }

    #[cfg(test)]
    pub(super) fn start_reset_prompt(&mut self) {
        self.reset_all = true;
    }

    pub(super) fn find(&mut self, title: &str) {
        self.cancel();
        self.query = title.to_owned();
    }

    pub fn cancel(&mut self) {
        self.listening = None;
        self.conflict = None;
        self.reset_all = false;
        self.reserved = false;
    }
    fn propose(
        &mut self,
        entry: Entry,
        record: Result<Change, custom::Reserved>,
        out: &mut Vec<SettingsAction>,
    ) {
        self.cancel();
        match record {
            Ok(change) if change.conflict.is_none() => {
                out.push(SettingsAction::SetShortcuts(change.bindings))
            }
            Ok(change) => {
                self.listening = Some(entry);
                self.conflict = Some(change);
            }
            Err(_) => {
                self.listening = Some(entry);
                self.reserved = true;
            }
        }
    }
    fn handle_keys(&mut self, ui: &Ui, out: &mut Vec<SettingsAction>) {
        if !ui.input(|i| i.focused) {
            self.cancel();
            return;
        }
        if self.listening.is_none() && !self.reset_all {
            return;
        }
        let mut chord = None;
        ui.input_mut(|i| {
            i.events.retain(|ev| match ev {
                Event::Key {
                    key,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } => {
                    if !*repeat && chord.is_none() {
                        chord = Some((*key, *modifiers));
                    }
                    false
                }
                Event::Text(_) | Event::Cut | Event::Paste(_) | Event::Copy => false,
                _ => true,
            })
        });
        match chord {
            Some((Key::Escape, _)) => self.cancel(),
            Some((key, m))
                if self.conflict.is_none()
                    && let Some(entry) = self.listening =>
            {
                // Delete is an editing action only while listening. A modified key is
                // still a proposed chord, and a pending conflict always needs a decision.
                if key == Key::Delete && m.is_none() {
                    self.cancel();
                    out.push(SettingsAction::SetShortcuts(entry.clear()));
                } else {
                    self.propose(entry, entry.record(key, m), out);
                }
            }
            _ => {}
        }
    }
}
pub fn page(ui: &mut Ui, state: &mut State, out: &mut Vec<SettingsAction>) {
    state.handle_keys(ui, out);
    let section = SettingsSection::Shortcuts;
    page_contents(ui, section.key(), |ui| {
        super::window::reveal(ui, section.title());
        let label = tr!("Restore defaults");
        ui.horizontal_wrapped(|ui| {
            ui.label(kit::text(
                section.title(),
                kit::size::TITLE2 + 3.,
                kit::SEMIBOLD,
                theme::text_primary(),
            ));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::sheet_button(ui, label, false, !custom::current().is_empty()).clicked() {
                    state.cancel();
                    state.reset_all = true;
                }
            });
        });
        ui.add_space(14.);
        let search = ui.scope_id().with("find shortcut");
        if kit::search_field(
            ui,
            search,
            &mut state.query,
            tr!("Search shortcuts"),
            ui.available_width(),
        )
        .clicked()
        {
            state.cancel();
        }
        ui.add_space(10.);
        ui.add(
            egui::Label::new(kit::text(
                tr!(
                    "Select a command and press new keys. Esc cancels. Delete clears the shortcut."
                ),
                kit::size::CALLOUT,
                kit::REGULAR,
                theme::text_secondary(),
            ))
            .wrap(),
        );
        if state.failed {
            super::window::status_message(ui, tr!("Could not save your shortcuts."), true);
        }
        if state.reset_all {
            ui.add_space(10.);
            confirm(
                ui,
                tr!("Restore all keyboard shortcuts?"),
                tr!("Restore defaults"),
                state,
                out,
            );
        }
        let query = super::search::words(&state.query);
        let entries = custom::entries();
        let mut shown = 0;
        let mut seen = std::collections::BTreeSet::new();
        for group in entries
            .iter()
            .map(|item| item.group)
            .filter(|group| seen.insert(*group))
        {
            let mut rows = entries
                .iter()
                .copied()
                .filter(|e| {
                    e.group == group
                        && (query.is_empty()
                            || super::search::words(e.title).contains(&query)
                            || super::search::words(group).contains(&query)
                            || super::search::words(&e.shortcut.label()).contains(&query))
                })
                .peekable();
            if rows.peek().is_none() {
                continue;
            }
            ui.add_space(18.);
            ui.label(kit::text(
                group,
                13.,
                kit::SEMIBOLD,
                theme::text_secondary(),
            ));
            ui.add_space(7.);
            kit::card_frame(false)
                .inner_margin(egui::Margin::symmetric(10, 4))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (index, entry) in rows.enumerate() {
                        if index != 0 {
                            kit::divider(ui);
                        }
                        shown += 1;
                        ui.push_id(entry.id(), |ui| row(ui, entry, state, out));
                    }
                });
            if group == tr!("Snapshots") {
                ui.add_space(6.);
                ui.add(
                    egui::Label::new(kit::text(
                        tr!("Copy window uses the Include sidebar setting in the camera menu."),
                        12.,
                        kit::REGULAR,
                        theme::text_secondary(),
                    ))
                    .wrap(),
                );
            }
        }
        if shown == 0 {
            ui.add_space(18.);
            ui.label(kit::text(
                tr!("No results"),
                13.,
                kit::REGULAR,
                theme::text_secondary(),
            ));
        }
    });
}

fn row(ui: &mut Ui, entry: Entry, state: &mut State, out: &mut Vec<SettingsAction>) {
    let active = state.listening.is_some_and(|e| e.id() == entry.id());
    let label = entry.shortcut.label();
    let value = if active {
        state
            .conflict
            .as_ref()
            .map_or(tr!("Press shortcut…"), |c| c.label.as_str())
    } else if label.is_empty() {
        tr!("Assign")
    } else {
        label.as_str()
    };
    let width = ui.available_width();
    let bound = !active && !label.is_empty();
    // A macOS chord is already set as a compact run of symbols. Elsewhere split
    // modifiers into keycaps, keeping the plus key itself intact.
    let keys = if crate::ui::shortcut::is_mac() || value.ends_with('+') {
        vec![value]
    } else {
        value.split('+').collect()
    };
    let key_width = if bound {
        keys.iter()
            .map(|k| kit::keycap::keycap_width(ui, k) + 3.)
            .sum::<f32>()
            - 3.
    } else {
        kit::galley(
            ui,
            value,
            kit::size::CALLOUT,
            kit::MEDIUM,
            theme::text_secondary(),
            f32::INFINITY,
        )
        .size()
        .x
    };
    let stacked = width - key_width - 70. < 100.;
    let title = kit::paragraph(
        ui,
        entry.title,
        kit::size::BODY,
        kit::REGULAR,
        theme::text_primary(),
        if stacked {
            width - 12.
        } else {
            width - key_width - 70.
        },
    );
    let height = if stacked {
        title.size().y + 38.
    } else {
        (title.size().y + 12.).max(36.)
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), egui::Sense::click());
    let response = crate::ui::accessibility::label(response, entry.title)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if active || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 5., theme::quaternary(0.6));
    }
    let center = if stacked {
        rect.bottom() - 16.
    } else {
        rect.center().y
    };
    let hovering = ui.rect_contains_pointer(rect);
    let top = if stacked {
        rect.top() + 6.
    } else {
        center - title.size().y / 2.
    };
    ui.painter().galley(
        egui::pos2(rect.left() + 6., top),
        title,
        theme::text_primary(),
    );
    let right = rect.right() - 56.;
    if bound {
        let mut caps = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_min_size(
                    egui::pos2(right - key_width, center - 10.),
                    vec2(key_width, 20.),
                ))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        caps.spacing_mut().item_spacing.x = 3.;
        for key in keys {
            kit::keycap::keycap(&mut caps, key);
        }
    } else {
        let color = if active {
            theme::text_primary()
        } else {
            theme::text_secondary()
        };
        let hint = kit::galley(
            ui,
            value,
            kit::size::CALLOUT,
            kit::MEDIUM,
            color,
            width - 62.,
        );
        ui.painter().galley(
            egui::pos2(right - hint.size().x, center - hint.size().y / 2.),
            hint,
            color,
        );
    }
    let slot = |offset: f32| {
        egui::Rect::from_center_size(egui::pos2(rect.right() - offset, center), vec2(22., 22.))
    };
    let changed = entry.changed();
    let clear = active || !label.is_empty();
    if changed
        && kit::hover_button(
            ui,
            slot(37.),
            ui.scope_id().with("reset"),
            Icon::ResetView,
            &format!("{}  {}", tr!("Restore default"), entry.default_label()),
            true,
            true,
        )
        .clicked()
    {
        state.propose(entry, entry.restore(), out);
    } else if clear
        && kit::hover_button(
            ui,
            slot(12.),
            ui.scope_id().with("clear"),
            Icon::Xmark,
            if active {
                tr!("Cancel")
            } else {
                tr!("Clear shortcut")
            },
            hovering || active,
            true,
        )
        .clicked()
    {
        state.cancel();
        if !active {
            out.push(SettingsAction::SetShortcuts(entry.clear()));
        }
    } else if response.clicked() {
        state.cancel();
        if !active {
            ui.memory_mut(|m| m.surrender_focus(response.id));
            state.listening = Some(entry);
        }
    }
    if active
        && let Some(c) = &state.conflict
        && let Some(other) = c.conflict
    {
        let message = tr!(
            "{key} is assigned to {action}. Move it here?",
            key = c.label,
            action = other.title
        );
        kit::card_frame(true).show(ui, |ui| {
            ui.set_width(ui.available_width());
            confirm(ui, &message, tr!("Move shortcut"), state, out);
        });
    } else if active && state.reserved {
        ui.add(
            egui::Label::new(kit::text(
                tr!("Choose a different combination with Ctrl, Alt or a function key."),
                12.,
                kit::REGULAR,
                kit::ORANGE,
            ))
            .wrap(),
        );
        ui.add_space(5.);
    }
}
fn confirm(
    ui: &mut Ui,
    text: &str,
    accept: &str,
    state: &mut State,
    out: &mut Vec<SettingsAction>,
) {
    ui.add_space(4.);
    ui.add(egui::Label::new(kit::text(text, 12.5, kit::REGULAR, theme::text_primary())).wrap());
    ui.add_space(7.);
    ui.horizontal_wrapped(|ui| {
        if kit::sheet_button(ui, accept, true, true).clicked() {
            let map = state
                .conflict
                .take()
                .map(|c| c.bindings)
                .unwrap_or_default();
            out.push(SettingsAction::SetShortcuts(map));
            state.cancel();
        }
        if kit::sheet_button(ui, tr!("Cancel"), false, true).clicked() {
            state.cancel();
        }
    });
    ui.add_space(8.);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{
        render_tests::Clicker,
        shortcut,
        theme::{self, AppTheme},
    };
    fn key(key: Key, modifiers: egui::Modifiers) -> Event {
        Event::Key {
            key,
            modifiers,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
        }
    }
    #[test]
    fn delete_clears_only_the_command_being_recorded() {
        let mut screen = Clicker::new(vec2(470., 400.));
        let mut state = State::default();
        let mut out = Vec::new();
        let mut draw = |ui: &mut Ui| page(ui, &mut state, &mut out);
        screen.frame(vec![], &mut draw);
        screen.press_key(Key::Delete, &mut draw);
        screen.click_text("Copy selected chart", &mut draw);
        screen.press_key(Key::Delete, &mut draw);
        let entry = custom::entries()
            .into_iter()
            .find(|e| e.title == "Copy selected chart")
            .unwrap();
        assert_eq!(out, [SettingsAction::SetShortcuts(entry.clear())]);
        assert!(state.listening.is_none());
    }

    #[test]
    fn recording_a_conflict_requires_confirmation_and_can_be_cancelled() {
        let _theme = theme::RestoreDefaultTheme;
        for (look, mode) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
            custom::install(Default::default());
            let mut screen = Clicker::new(vec2(596., 698.));
            theme::apply(&screen.context(), mode);
            let mut state = State::default();
            let mut draw = |ui: &mut Ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut out = Vec::new();
                    page(ui, &mut state, &mut out);
                    for command in out {
                        if let SettingsAction::SetShortcuts(bindings) = command {
                            assert!(custom::install(bindings));
                        }
                    }
                });
            };
            for _ in 0..3 {
                screen.frame(vec![], &mut draw);
            }
            screen.save(&format!("keyboard-{look}"), &mut draw);
            let press = || {
                key(
                    Key::S,
                    egui::Modifiers {
                        ctrl: !shortcut::is_mac(),
                        command: true,
                        mac_cmd: shortcut::is_mac(),
                        shift: true,
                        ..Default::default()
                    },
                )
            };
            screen.click_text("Copy window", &mut draw);
            let mut release = press();
            if let Event::Key { pressed, .. } = &mut release {
                *pressed = false;
            }
            screen.frame(vec![press(), release], &mut draw);
            screen.save(&format!("keyboard-conflict-{look}"), &mut draw);
            assert!(screen.words().iter().any(|s| s == "Move shortcut"));
            screen.press_key(Key::Delete, &mut draw);
            assert!(screen.words().iter().any(|s| s == "Move shortcut"));
            assert!(custom::current().is_empty());
            screen.frame(vec![key(Key::Escape, egui::Modifiers::NONE)], &mut draw);
            assert!(custom::current().is_empty());
            screen.click_text("Copy window", &mut draw);
            let mut release = press();
            if let Event::Key { pressed, .. } = &mut release {
                *pressed = false;
            }
            screen.frame(vec![press(), release], &mut draw);
            screen.click_text("Move shortcut", &mut draw);
            assert!(!shortcut::COPY_WINDOW.label().is_empty());
            assert_eq!(shortcut::SNAPSHOT_COPY_IMAGE.label(), "");
            screen.frame(vec![], &mut draw);
            screen.save(&format!("keyboard-moved-{look}"), &mut draw);
            screen.click_text("Restore defaults", &mut draw);
            screen.frame(vec![], &mut draw);
            let confirm = screen.rects_of("Restore defaults").last().unwrap().center();
            screen.click_at(confirm, &mut draw);
            assert!(custom::current().is_empty());
        }
    }
}
