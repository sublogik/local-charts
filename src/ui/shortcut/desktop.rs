//! Additional desktop tab commands, dispatched before chart type-to-search.
use super::{Chord, Event, Key, Modifiers, custom, is_mac};
use crate::model::tab::windows::{TabId, TabWindow};
use crate::ui::kit;
use eframe::egui;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Command {
    Select(TabId),
    Cycle(bool),
    NewWindow,
    Duplicate,
    Reopen,
    Exit,
}

/// Only a complete, exact Ctrl chord qualifies. Plain digits must reach the symbol
/// picker or the interval keypad unchanged. Ctrl+9 selects the last visible tab.
fn command(window: &TabWindow, key: Key, modifiers: Modifiers) -> Option<Command> {
    use Command::*;
    let chord = Chord::new(key).primary();
    let action = if chord.shift().matches(false, key, modifiers) {
        match key {
            Key::T => Reopen,
            Key::Q if crate::build_info::WINDOW_CLOSE_EXITS => Exit,
            _ => return None,
        }
    } else if chord.matches(false, key, modifiers) {
        match key {
            Key::N => NewWindow,
            Key::U => Duplicate,
            Key::PageDown => Cycle(true),
            Key::PageUp => Cycle(false),
            Key::Num9 => Select(*window.tabs.last()?),
            _ => {
                let digits = [
                    Key::Num1,
                    Key::Num2,
                    Key::Num3,
                    Key::Num4,
                    Key::Num5,
                    Key::Num6,
                    Key::Num7,
                    Key::Num8,
                ];
                let index = digits.iter().position(|digit| *digit == key)?;
                Select(*window.tabs.get(index)?)
            }
        }
    } else {
        return None;
    };
    (!custom::owns(key, modifiers)).then_some(action)
}

pub(crate) fn take(ui: &egui::Ui, window: &TabWindow, pine: bool) -> Option<Command> {
    // Ctrl+N and Ctrl+U have their own meanings in the script editor.
    if is_mac()
        || pine
        || !kit::focus::chords_reach(ui)
        || kit::focus::any_menu_open(ui.ctx())
        || kit::popover::is_open(ui.ctx())
    {
        return None;
    }
    ui.input_mut(|input| take_event(&mut input.events, window))
}

fn take_event(events: &mut Vec<Event>, window: &TabWindow) -> Option<Command> {
    let mut action = None;
    events.retain(|event| {
        if let Event::Key {
            key,
            pressed: true,
            repeat,
            modifiers,
            ..
        } = event
            && modifiers.ctrl
            && let Some(command) = command(window, *key, *modifiers)
        {
            if !repeat {
                action.get_or_insert(command);
            }
            return false;
        }
        true
    });
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::shortcut::COPY_WINDOW;

    fn window() -> TabWindow {
        TabWindow {
            id: 7,
            tabs: vec![43, 21, 66, 5],
            active: 21,
        }
    }

    fn ctrl() -> Modifiers {
        Modifiers::CTRL | Modifiers::COMMAND
    }

    fn press(key: Key, modifiers: Modifiers, repeat: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers,
        }
    }

    #[test]
    fn numbers_follow_the_strip_not_tab_ids_and_leave_typing_alone() {
        use Command::*;
        let window = window();
        for (key, result) in [
            (Key::Num1, Some(Select(43))),
            (Key::Num3, Some(Select(66))),
            (Key::Num9, Some(Select(5))),
            (Key::Num8, None),
            (Key::PageUp, Some(Cycle(false))),
            (Key::PageDown, Some(Cycle(true))),
        ] {
            assert_eq!(command(&window, key, ctrl()), result);
            assert_eq!(command(&window, key, Modifiers::NONE), None);
            assert_eq!(command(&window, key, ctrl() | Modifiers::ALT), None);
        }
        assert_eq!(command(&window, Key::T, ctrl()), None);
        assert_eq!(
            command(&window, Key::T, ctrl() | Modifiers::SHIFT),
            Some(Reopen)
        );
    }

    #[test]
    fn repeats_and_profile_overrides_never_open_extra_tabs() {
        if is_mac() {
            return;
        }
        let window = window();
        let mut events = vec![press(Key::U, ctrl(), true)];
        assert_eq!(take_event(&mut events, &window), None);
        assert!(events.is_empty());
        let mut events = vec![press(Key::U, ctrl(), false)];
        assert_eq!(take_event(&mut events, &window), Some(Command::Duplicate));
        assert!(events.is_empty());
        let saved = custom::current();
        let bind = custom::entries()
            .into_iter()
            .find(|item| item.id() == COPY_WINDOW.id)
            .unwrap();
        let change = bind.record(Key::U, ctrl()).unwrap();
        assert!(custom::install(change.bindings));
        let mut events = vec![press(Key::U, ctrl(), false)];
        let result = take_event(&mut events, &window);
        assert!(custom::install(saved));
        assert_eq!(result, None);
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn pine_and_text_fields_keep_their_own_commands() {
        if is_mac() {
            return;
        }
        let ctx = egui::Context::default();
        let mut text = String::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.text_edit_singleline(&mut text).request_focus();
            ui.input_mut(|i| i.events.push(press(Key::N, ctrl(), false)));
            assert_eq!(take(ui, &window(), false), None);
            assert!(ui.input(|i| super::super::NEW_SCRIPT.peek(i)));
        });
        output.textures_delta.clear();
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.input_mut(|i| i.events.push(press(Key::N, ctrl(), false)));
            assert_eq!(take(ui, &window(), true), None);
            assert_eq!(take(ui, &window(), false), Some(Command::NewWindow));
        });
        output.textures_delta.clear();
    }
}
