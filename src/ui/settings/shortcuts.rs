//! Click an action, then press a chord. A conflict never changes the existing action silently.
use super::window::{SettingsAction, SettingsSection, page_shell};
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
                self.propose(entry, entry.record(key, m), out);
            }
            _ => {}
        }
    }
}
pub fn page(ui: &mut Ui, state: &mut State, out: &mut Vec<SettingsAction>) {
    state.handle_keys(ui, out);
    page_shell(
        ui,
        SettingsSection::Shortcuts,
        tr!("Select an action and press its new shortcut. Press Esc to cancel."),
        |ui| {
            let search = ui.scope_id().with("find shortcut");
            ui.horizontal(|ui| {
                let label = tr!("Restore defaults");
                let width = (ui.available_width() - kit::sheet_button_width(ui, label, false) - 8.)
                    .max(95.);
                if kit::search_field(ui, search, &mut state.query, tr!("Search shortcuts"), width)
                    .clicked()
                {
                    state.cancel();
                }
                if kit::sheet_button(ui, label, false, !custom::current().is_empty()).clicked() {
                    state.cancel();
                    state.reset_all = true;
                }
            });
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
            let query = state.query.trim().to_lowercase();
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
                                || e.title.to_lowercase().contains(&query)
                                || group.to_lowercase().contains(&query)
                                || e.shortcut.label().to_lowercase().contains(&query))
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
                        for entry in rows {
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
        },
    );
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
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 34.), egui::Sense::click());
    let response = crate::ui::accessibility::label(response, entry.title)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if active || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 5., theme::quaternary(0.6));
    }
    let center = rect.center().y;
    let hovering = ui.rect_contains_pointer(rect);
    let key = kit::galley(
        ui,
        value,
        12.5,
        kit::MEDIUM,
        if active || !label.is_empty() {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
        f32::INFINITY,
    );
    let left = rect.left() + 6.;
    let right = rect.right() - 56.;
    let key_left = right - key.size().x;
    let title = kit::galley(
        ui,
        entry.title,
        13.,
        kit::REGULAR,
        theme::text_primary(),
        f32::INFINITY,
    );
    let clip = egui::Rect::from_min_max(
        rect.min,
        egui::pos2((key_left - 8.).max(left), rect.bottom()),
    );
    if title.size().x > clip.right() - left {
        response.clone().on_hover_text(entry.title);
    }
    ui.painter().with_clip_rect(clip).galley(
        egui::pos2(left, center - title.size().y / 2.),
        title,
        theme::text_primary(),
    );
    ui.painter().galley(
        egui::pos2(key_left, center - key.size().y / 2.),
        key,
        theme::text_secondary(),
    );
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
            Icon::Undo,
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
        confirm(ui, &message, tr!("Move shortcut"), state, out);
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
