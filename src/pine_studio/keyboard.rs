//! Studio-scoped commands and two-stroke Ctrl+K combinations. Handle before
//! Save, completion or the field's Copy/Cut so a chord only has one effect.
use super::editor::folding::Operation;
use super::{
    Cmd, PineStudio, PineStudioAction, Sheet, editor::keymap::Command, library::prefs::DrawerTab,
};
use crate::model::pine::script::ScriptType;
use crate::ui::shortcut;
use eframe::egui::{self, Event, Key};

#[derive(Default)]
pub(super) struct Keys {
    prefix_until: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Editor(Command),
    New(ScriptType),
    Apply,
    Console,
    NewTab(bool),
}

impl Keys {
    fn chord(&mut self, input: &mut egui::InputState) -> Option<Action> {
        if !input.focused || self.prefix_until.is_some_and(|until| until < input.time) {
            self.prefix_until = None;
        }
        let mut action = None;
        let mut clipboard = false;
        input.events.retain(|event| {
            if clipboard && matches!(event, Event::Copy | Event::Cut) {
                return false;
            }
            let key = match event {
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    repeat,
                    ..
                } if modifiers.command && !modifiers.alt && !modifiers.shift => {
                    if *key == Key::K {
                        if !repeat {
                            self.prefix_until = Some(input.time + 3.0);
                        }
                        return false;
                    }
                    *key
                }
                Event::Copy => Key::C,
                Event::Cut => Key::X,
                Event::PointerButton { pressed: true, .. }
                | Event::Key { pressed: true, .. }
                | Event::Text(_) => {
                    self.prefix_until = None;
                    return true;
                }
                _ => return true,
            };
            if self.prefix_until.take().is_none() {
                return true;
            }
            let command = match key {
                Key::Num0 => Action::Editor(Command::Folding(Operation::FoldAll)),
                Key::J => Action::Editor(Command::Folding(Operation::UnfoldAll)),
                Key::OpenBracket => Action::Editor(Command::Folding(Operation::FoldRecursive)),
                Key::CloseBracket => Action::Editor(Command::Folding(Operation::UnfoldRecursive)),
                Key::I => Action::New(ScriptType::Indicator),
                Key::S => Action::New(ScriptType::Strategy),
                Key::C => Action::Editor(Command::AddComment),
                Key::U => Action::Editor(Command::RemoveComment),
                Key::D => Action::Editor(Command::NextInstead),
                Key::X => Action::Editor(Command::Trim),
                _ => return true,
            };
            clipboard = matches!(key, Key::C | Key::X);
            action = Some(command);
            false
        });
        action
    }
}

impl PineStudio {
    pub(super) fn run_key(&mut self, action: Action) {
        match action {
            Action::New(kind) => {
                self.sheet = Some(Sheet::New {
                    kind,
                    name: String::new(),
                    error: None,
                    needs_focus: true,
                });
            }
            Action::Apply => {
                if let Some(open) = &self.open
                    && open.script_type != ScriptType::Library
                {
                    self.actions.push(PineStudioAction::AddToChart {
                        update: true,
                        script_id: open.id.clone(),
                        name: open.name.clone(),
                        source: open.editor.source.clone(),
                    });
                }
            }
            Action::Console => {
                let logs = DrawerTab::Logs;
                let close = self.prefs.drawer_open && self.prefs.drawer_tab == logs;
                self.cmds.push(if close {
                    Cmd::ToggleDrawer
                } else {
                    Cmd::SetDrawerTab(logs)
                });
            }
            Action::NewTab(window) => self.actions.push(PineStudioAction::NewEditor { window }),
            Action::Editor(command) => {
                if let Some(open) = &mut self.open {
                    open.editor.key_command(command);
                }
            }
        }
    }

    pub(super) fn editor_shortcuts(&mut self, ctx: &egui::Context) -> bool {
        if self.under_picker()
            || self.sheet.is_some()
            || self.error.is_some()
            || self.exit_prompt.is_some()
            || self.ai.review.is_some()
        {
            self.keys.prefix_until = None;
            return true;
        }
        if ctx.input_mut(|i| shortcut::EDITOR_PALETTE.consume_once(i)) {
            self.keys.prefix_until = None;
            self.open_palette(ctx);
            return true;
        }
        let focus = ctx.memory(|m| m.focused());
        let editor = self.open.as_ref().map(|open| open.editor.focus_id());
        let in_code = focus.is_none() || focus == editor;
        let key = ctx.input_mut(|i| {
            if shortcut::EDITOR_TAB.consume_once(i) {
                return Some(Action::NewTab(false));
            }
            if shortcut::EDITOR_WINDOW.consume_once(i) {
                return Some(Action::NewTab(true));
            }
            if shortcut::EDITOR_CONSOLE.consume_once(i) {
                return Some(Action::Console);
            }
            if !in_code {
                self.keys.prefix_until = None;
                return None;
            }
            if let Some(action) = self.keys.chord(i) {
                return Some(action);
            }
            if shortcut::ACCEPT_EDITS.consume_once(i) {
                return Some(Action::Apply);
            }
            None
        });
        if let Some(key) = key {
            self.run_key(key);
            ctx.request_repaint();
            return true;
        }
        self.keys.prefix_until.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Modifiers;
    fn key(k: Key) -> Event {
        Event::Key {
            key: k,
            physical_key: Some(k),
            pressed: true,
            repeat: false,
            modifiers: Modifiers {
                ctrl: true,
                command: true,
                ..Default::default()
            },
        }
    }

    #[test]
    fn prefix_owns_the_second_key_and_never_eats_a_later_save() {
        let ctx = egui::Context::default();
        let mut keys = Keys::default();
        let mut frame = |time, mut events: Vec<Event>| {
            let mut result = (None, false);
            // Separate taps, including repeated prefixes. Holding K is an auto-repeat.
            for mut event in events.clone() {
                if let Event::Key { pressed, .. } = &mut event {
                    *pressed = false;
                    events.push(event);
                }
            }
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |_| {
                    result = ctx.input_mut(|i| {
                        (
                            keys.chord(i),
                            i.events.iter().any(|e| {
                                matches!(
                                    e,
                                    Event::Copy | Event::Cut | Event::Key { pressed: true, .. }
                                )
                            }),
                        )
                    });
                },
            );
            output.textures_delta.clear();
            result
        };
        assert_eq!(frame(0.0, vec![key(Key::K)]), (None, false));
        assert_eq!(
            frame(0.1, vec![key(Key::S)]),
            (Some(Action::New(ScriptType::Strategy)), false)
        );
        assert_eq!(
            frame(0.2, vec![key(Key::K), Event::Copy]),
            (Some(Action::Editor(Command::AddComment)), false)
        );
        assert_eq!(
            frame(0.3, vec![key(Key::K), key(Key::X), Event::Cut]),
            (Some(Action::Editor(Command::Trim)), false)
        );
        assert_eq!(frame(0.4, vec![key(Key::K)]), (None, false));
        assert_eq!(frame(4.0, vec![key(Key::S)]), (None, true));
    }
}
