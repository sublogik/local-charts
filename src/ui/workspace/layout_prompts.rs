//! The sheets around saved layouts: the name prompt (save, copy, rename), the "save changes?"
//! question before switching layouts, and the error alert. Pure views: the workspace owns the
//! state and acts on what they report.

use crate::i18n::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::dialog;
use crate::ui::kit::sheet;
use crate::ui::kit::{self, REGULAR, size};
use crate::ui::theme;
use eframe::egui::{self, Id};

const WIDTH: f32 = 420.0;

/// What happens after a dirty layout is saved or discarded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PendingLayout {
    Open(u64),
    New,
    /// A new layout from this template.
    Template(u64),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NamePrompt {
    /// First save of an unnamed layout, optionally followed by switching or starting fresh.
    Save {
        then: Option<PendingLayout>,
    },
    Copy,
    Rename {
        id: u64,
        original: String,
    },
    /// The new layout that takes a panel, so that the open one stays as it is.
    Panels,
    Template,
}

impl NamePrompt {
    fn title(&self) -> &'static str {
        match self {
            Self::Save { .. } => tr!("Save Layout"),
            Self::Copy => tr!("Make a Copy"),
            Self::Rename { .. } => tr!("Rename Layout"),
            Self::Panels => tr!("Save as New Layout"),
            Self::Template => tr!("Save as Template"),
        }
    }

    pub(super) fn message(&self) -> &'static str {
        match self {
            Self::Save { .. } => tr!("Save the current charts, timeframe and layout under a name."),
            Self::Copy => {
                tr!("The copy keeps what you see now and saves separately from the original.")
            }
            Self::Rename { .. } => tr!("The name is also the tab title."),
            Self::Panels => {
                tr!("The new layout takes the panel. The one it came from stays as it is.")
            }
            Self::Template => {
                tr!("New layouts can start from it. Drawings are not part of a template.")
            }
        }
    }

    fn button(&self) -> &'static str {
        match self {
            Self::Rename { .. } => tr!("Rename"),
            Self::Save { .. } | Self::Copy | Self::Panels | Self::Template => tr!("Save"),
        }
    }

    fn icon(&self) -> Icon {
        match self {
            Self::Save { .. } | Self::Panels | Self::Template => Icon::Save,
            Self::Copy => Icon::Duplicate,
            Self::Rename { .. } => Icon::Pencil,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NameOutcome {
    Confirm(String),
    Cancel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnsavedChoice {
    Save,
    Discard,
    Cancel,
}

/// Shared by the standalone name prompt and the switcher's copy editor.
pub(super) fn name_field(ui: &mut egui::Ui, field_id: Id, name: &mut String, focus: &mut bool) {
    let focused = ui.memory(|memory| memory.has_focus(field_id));
    kit::field_frame(focused).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            icons::inline(ui, Icon::Layers, 13.0, theme::text_secondary());
            let width = ui.available_width();
            let response = kit::plain_field(
                ui,
                field_id,
                name,
                tr!("Layout name"),
                size::BODY,
                REGULAR,
                width,
            );
            if std::mem::take(focus) {
                response.request_focus();
                // Select the suggested name so typing replaces it.
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), field_id) {
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0),
                            egui::text::CCursor::new(name.chars().count()),
                        )));
                    state.store(ui.ctx(), field_id);
                }
            }
        });
    });
}

/// A name for the layout. `name` is edited in place; `focus` is true on the first frame so the
/// field takes the cursor.
pub fn show_name(
    ctx: &egui::Context,
    prompt: &NamePrompt,
    name: &mut String,
    focus: &mut bool,
) -> Option<NameOutcome> {
    let mut outcome = None;
    let field_id = Id::unique("layout-prompt-name");
    let can_confirm = !name.trim().is_empty();
    let sheet_id = Id::unique("layout-name-prompt");
    let (_, escaped) = sheet::show_escapable(ctx, sheet_id, WIDTH, |ui| {
        ui.add_space(24.0);
        sheet::inset(ui, |ui| {
            sheet::header(
                ui,
                prompt.icon(),
                prompt.title(),
                prompt.message(),
                theme::accent(),
            );
            ui.add_space(20.0);
            name_field(ui, field_id, name, focus);
            ui.add_space(22.0);
        });
        sheet::footer(ui, |ui| {
            if kit::sheet_button(ui, prompt.button(), true, can_confirm).clicked() {
                outcome = Some(NameOutcome::Confirm(name.trim().to_owned()));
            }
            if kit::sheet_button(ui, tr!("Cancel"), false, true).clicked() {
                outcome = Some(NameOutcome::Cancel);
            }
        });
    });
    if escaped {
        outcome = Some(NameOutcome::Cancel);
    } else if outcome.is_none()
        && kit::focus::modal_keys(ctx, sheet_id)
        && kit::focus::take_return(ctx)
    {
        if name.trim().is_empty() {
            *focus = true;
        } else {
            outcome = Some(NameOutcome::Confirm(name.trim().to_owned()));
        }
    }
    outcome
}

/// "Save changes to “X”?" before another layout opens over unsaved edits: Don't Save on the left,
/// Cancel and Save on the right; Return saves, Escape cancels.
pub fn show_unsaved(ctx: &egui::Context, layout_name: &str) -> Option<UnsavedChoice> {
    let title = tr!("Save changes to “{layout}”?", layout = layout_name);
    let mut spec = dialog::Dialog::new(
        Icon::TriangleFill,
        kit::ORANGE,
        &title,
        tr!("Your changes will be lost if you switch layouts without saving."),
        tr!("Save"),
    );
    spec.leading = Some(tr!("Don’t Save"));
    dialog::show(ctx, Id::unique("layout-unsaved"), &spec, |_| {}).map(|outcome| match outcome {
        dialog::Outcome::Accepted => UnsavedChoice::Save,
        dialog::Outcome::Dismissed => UnsavedChoice::Cancel,
        dialog::Outcome::Leading => UnsavedChoice::Discard,
    })
}

/// The tab was closed and the edits Autosave held could not be written: whether to close it all
/// the same. Escape and Return keep it open.
pub fn show_close_failed(ctx: &egui::Context, layout_name: &str, error: &str) -> Option<bool> {
    let title = tr!("Couldn’t save “{layout}”", layout = layout_name);
    let message = tr!(
        "Its latest changes are only in this tab. If you close the tab now, they are lost.\n\n{error}",
        error = error
    );
    let mut spec = dialog::Dialog::new(
        Icon::TriangleFill,
        kit::ORANGE,
        &title,
        &message,
        tr!("Close Without Saving"),
    );
    spec.destructive = true;
    dialog::show(ctx, Id::unique("layout-close-failed"), &spec, |_| {})
        .map(|outcome| outcome == dialog::Outcome::Accepted)
}

/// A layout operation failed; true once the alert is dismissed (OK, Return, Escape, the close
/// button or a click outside).
pub fn show_error(ctx: &egui::Context, message: &str) -> bool {
    let mut spec = dialog::Dialog::new(
        Icon::TriangleFill,
        kit::ORANGE,
        tr!("Layout"),
        message,
        tr!("OK"),
    );
    spec.dismiss = "";
    dialog::show(ctx, Id::unique("layout-error"), &spec, |_| {}).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rename() -> NamePrompt {
        NamePrompt::Rename {
            id: 1,
            original: String::new(),
        }
    }

    #[test]
    fn escape_first_leaves_the_layout_name_then_cancels_only_the_prompt() {
        use crate::ui::kit::focus::testing::{key, type_into};
        use crate::ui::render_tests::Screen;
        let mut screen = Screen::new(egui::vec2(960.0, 620.0));
        let ctx = screen.ctx.clone();
        let mut name = String::new();
        let mut focus = true;
        let mut frame = |events| {
            let mut outcome = None;
            let output = screen.run(events, |ui| {
                outcome = show_name(ui.ctx(), &rename(), &mut name, &mut focus);
            });
            if outcome.is_none() {
                screen.save("min-layout-name", output);
            }
            outcome
        };
        type_into(
            &ctx,
            Id::unique("layout-prompt-name"),
            Some("Copy"),
            |events| {
                assert_eq!(frame(events), None);
            },
        );
        let escape = || vec![key(egui::Key::Escape, egui::Modifiers::NONE)];
        assert_eq!(frame(escape()), None);
        assert_eq!(frame(escape()), Some(NameOutcome::Cancel));
        assert!(!ctx.input(|i| i.key_pressed(egui::Key::Escape)));
    }

    #[test]
    fn a_tab_that_cannot_save_stays_open_unless_told_to_close() {
        use crate::ui::render_tests::Clicker;
        let mut screen = Clicker::new(egui::vec2(800.0, 500.0));
        let mut answer = None;
        let mut body = |ui: &mut egui::Ui| {
            answer = show_close_failed(ui.ctx(), "Majors", "disk full").or(answer);
        };
        for _ in 0..3 {
            screen.frame(Vec::new(), &mut body);
        }
        screen.save("layout-close-failed", &mut body);
        let words = screen.words().join(" ");
        assert!(words.contains("Couldn’t save “Majors”") && words.contains("disk full"));
        screen.click_text("Close Without Saving", &mut body);
        assert_eq!(answer, Some(true));
        // Return is on Cancel.
        answer = None;
        let mut body = |ui: &mut egui::Ui| {
            answer = show_close_failed(ui.ctx(), "Majors", "disk full").or(answer);
        };
        let mut screen = Clicker::new(egui::vec2(800.0, 500.0));
        for _ in 0..3 {
            screen.frame(Vec::new(), &mut body);
        }
        let enter = kit::focus::testing::key(egui::Key::Enter, egui::Modifiers::NONE);
        screen.frame(vec![enter], &mut body);
        assert_eq!(answer, Some(false));
    }

    #[test]
    fn a_blank_name_cannot_be_confirmed() {
        let mut name = String::from("   ");
        let mut focus = false;
        let ctx = egui::Context::default();
        let mut outcome = None;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            outcome = show_name(ui.ctx(), &rename(), &mut name, &mut focus);
        });
        output.textures_delta.clear();
        assert_eq!(outcome, None);
        assert_eq!(rename().button(), "Rename");
        assert_eq!(NamePrompt::Copy.button(), "Save");
    }
}
