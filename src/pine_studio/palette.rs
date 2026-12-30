//! A searchable view of the editor's own commands. Build it only on opening,
//! while the real editor still owns the selection and undo history.
use super::{
    Cmd, PineStudio,
    editor::keymap::{Bookmark, Command},
    keyboard::Action,
    menu_bar,
};
use crate::{
    i18n::tr,
    model::pine::script::ScriptType,
    ui::{accessibility, kit, shortcut, theme},
};
use eframe::egui::{self, Align, Id, Key, Modifiers, Sense, Ui, pos2, vec2};

enum Choice {
    Menu(Cmd),
    Key(Action),
}
struct Row {
    label: String,
    hint: String,
    index: String,
    choice: Choice,
}

impl Row {
    fn new(label: String, hint: String, choice: Choice) -> Self {
        let index = format!("{label} {hint}").to_lowercase();
        Self {
            label,
            hint,
            index,
            choice,
        }
    }
    fn key(label: &str, hint: String, choice: Action) -> Self {
        Self::new(label.to_owned(), hint, Choice::Key(choice))
    }

    fn show(&self, ui: &mut Ui, active: bool, reveal: bool) -> bool {
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 31.0), Sense::click());
        let response = accessibility::label(response, &self.label);
        if reveal {
            response.scroll_to_me(Some(Align::Center));
        }
        if active || response.hovered() {
            ui.painter()
                .rect_filled(rect, 5.0, theme::ink(if active { 25 } else { 13 }));
        }
        let hint = kit::galley(
            ui,
            &self.hint,
            kit::size::CAPTION,
            kit::REGULAR,
            theme::text_secondary(),
            rect.width() * 0.42,
        );
        let label = kit::galley(
            ui,
            &self.label,
            kit::size::BODY,
            kit::REGULAR,
            theme::text_primary(),
            (rect.width() - hint.size().x - 32.0).max(20.0),
        );
        let cy = rect.center().y;
        let clipped = label.elided || hint.elided;
        ui.painter().galley(
            pos2(rect.left() + 10.0, cy - label.size().y * 0.5),
            label,
            theme::text_primary(),
        );
        ui.painter().galley(
            pos2(
                rect.right() - hint.size().x - 10.0,
                cy - hint.size().y * 0.5,
            ),
            hint,
            theme::text_secondary(),
        );
        let clicked = response.clicked();
        if clipped {
            response.on_hover_text(&self.label);
        }
        clicked
    }
}

#[derive(Default)]
pub(super) struct Palette {
    rows: Vec<Row>,
    query: String,
    current: usize,
    selection: Option<Bookmark>,
    closing: Option<Option<usize>>,
}

impl PineStudio {
    pub(super) fn open_palette(&mut self, ctx: &egui::Context) {
        let mut palette = Palette::default();
        let rows = &mut palette.rows;
        let key = if shortcut::is_mac() { "⌘" } else { "Ctrl+" };
        let status = self.profiler.status(self.profiler_now.as_ref());
        if let Some(state) = self.menu_bar_state(&status)
            && let Some(open) = &mut self.open
        {
            palette.selection = Some(Bookmark::capture(ctx, &open.editor));
            if open.script_type != ScriptType::Library {
                rows.push(Row::key(
                    tr!("Add or update on chart"),
                    shortcut::ACCEPT_EDITS.label(),
                    Action::Apply,
                ));
            }
            rows.extend(
                menu_bar::commands(&state, &open.editor.menu_state(ctx))
                    .into_iter()
                    .map(|(label, hint, cmd)| {
                        Row::new(label, hint.unwrap_or_default(), Choice::Menu(cmd))
                    }),
            );
            use super::editor::folding::Operation::*;
            let shift = if shortcut::is_mac() {
                "⇧⌘"
            } else {
                "Ctrl+Shift+"
            };
            for (label, op, hint) in [
                (tr!("Fold block"), Fold, format!("{shift}[")),
                (tr!("Unfold block"), Unfold, format!("{shift}]")),
                (tr!("Fold all blocks"), FoldAll, format!("{key}K {key}0")),
                (
                    tr!("Unfold all blocks"),
                    UnfoldAll,
                    format!("{key}K {key}J"),
                ),
                (
                    tr!("Fold nested blocks"),
                    FoldRecursive,
                    format!("{key}K {key}["),
                ),
                (
                    tr!("Unfold nested blocks"),
                    UnfoldRecursive,
                    format!("{key}K {key}]"),
                ),
            ] {
                rows.push(Row::key(label, hint, Action::Editor(Command::Folding(op))));
            }
            rows.push(Row::key(
                tr!("Trim trailing whitespace"),
                format!("{key}K {key}X"),
                Action::Editor(Command::Trim),
            ));
        } else {
            rows.push(Row::new(
                tr!("Open Script…").to_owned(),
                shortcut::OPEN_SCRIPT_PICKER.label(),
                Choice::Menu(Cmd::OpenScriptPicker),
            ));
        }
        rows.extend([
            Row::key(
                tr!("New indicator"),
                format!("{key}K {key}I"),
                Action::New(ScriptType::Indicator),
            ),
            Row::key(
                tr!("New strategy"),
                format!("{key}K {key}S"),
                Action::New(ScriptType::Strategy),
            ),
            Row::key(
                tr!("New tab"),
                shortcut::EDITOR_TAB.label(),
                Action::NewTab(false),
            ),
            Row::key(
                tr!("New window"),
                shortcut::EDITOR_WINDOW.label(),
                Action::NewTab(true),
            ),
            Row::key(
                tr!("Console"),
                shortcut::EDITOR_CONSOLE.label(),
                Action::Console,
            ),
        ]);
        self.palette = Some(palette);
    }

    pub(super) fn palette_ui(&mut self, ctx: &egui::Context) {
        let Some(palette) = self.palette.as_mut() else {
            return;
        };
        if self.sheet.is_some()
            || self.error.is_some()
            || self.exit_prompt.is_some()
            || self.ai.review.is_some()
        {
            self.palette = None;
            return;
        }
        if let Some(chosen) = palette.closing {
            // egui rejects focus below the modal until the first pass without it.
            if ctx.memory(|m| m.top_modal_layer().is_some()) {
                ctx.request_repaint();
            } else {
                self.finish_palette(ctx, chosen);
            }
            return;
        }
        let id = kit::sheet::window_id(ctx, Id::unique("studio-commands"));
        let viewport = ctx.content_rect();
        let (escape, up, down, enter) = if kit::focus::modal_keys(ctx, id) {
            ctx.input_mut(|i| {
                (
                    i.consume_key(Modifiers::NONE, Key::Escape)
                        || shortcut::EDITOR_PALETTE.consume_once(i),
                    i.consume_key(Modifiers::NONE, Key::ArrowUp),
                    i.consume_key(Modifiers::NONE, Key::ArrowDown),
                    i.consume_key(Modifiers::NONE, Key::Enter),
                )
            })
        } else {
            Default::default()
        };
        let (chosen, outside) = kit::sheet::show_dismissable(
            ctx,
            id,
            (viewport.width() - 36.0).clamp(200.0, 520.0),
            |ui| {
                egui::Frame::new()
                    .inner_margin(10)
                    .show(ui, |ui| {
                        let query = id.with("query");
                        ui.memory_mut(|m| m.request_focus(query));
                        let empty = palette.query.is_empty();
                        let changed = kit::search_field(
                            ui,
                            query,
                            &mut palette.query,
                            tr!("Search commands"),
                            ui.available_width(),
                        )
                        .changed()
                            || !empty && palette.query.is_empty();
                        ui.add_space(7.0);
                        let lower = palette.query.to_lowercase();
                        let words: Vec<_> = lower.split_whitespace().collect();
                        let matches: Vec<_> = palette
                            .rows
                            .iter()
                            .enumerate()
                            .filter(|(_, r)| words.iter().all(|s| r.index.contains(*s)))
                            .collect();
                        let count = matches.len().max(1);
                        if changed {
                            palette.current = 0;
                        }
                        palette.current =
                            (palette.current + count + usize::from(down) - usize::from(up)) % count;
                        let mut choice = None;
                        let height = (viewport.height() - 120.0).clamp(48.0, 310.0);
                        egui::ScrollArea::vertical()
                            .id_salt(id)
                            .auto_shrink([false, false])
                            .max_height(height)
                            .show(ui, |ui| {
                                if matches.is_empty() {
                                    ui.add_space(12.0);
                                    ui.vertical_centered(|ui| {
                                        ui.label(kit::text(
                                            tr!("No matches"),
                                            kit::size::BODY,
                                            kit::REGULAR,
                                            theme::text_secondary(),
                                        ))
                                    });
                                }
                                for (i, (idx, row)) in matches.into_iter().enumerate() {
                                    let active = i == palette.current;
                                    if row.show(ui, active, active && (up || down || changed))
                                        || (enter && active)
                                    {
                                        choice = Some(idx);
                                    }
                                }
                            });
                        choice
                    })
                    .inner
            },
        );
        if chosen.is_none() && !outside && !escape {
            return;
        }
        palette.closing = Some(chosen.filter(|_| !outside && !escape));
        ctx.memory_mut(|m| m.surrender_focus(id.with("query")));
        ctx.request_repaint();
    }

    fn finish_palette(&mut self, ctx: &egui::Context, chosen: Option<usize>) {
        let Some(mut palette) = self.palette.take() else {
            return;
        };
        if let Some(bookmark) = palette.selection
            && !self
                .open
                .as_mut()
                .is_some_and(|open| bookmark.restore(ctx, &mut open.editor))
        {
            return; // An external reload invalidated the old commands.
        }
        if let Some(idx) = chosen {
            match palette.rows.swap_remove(idx).choice {
                Choice::Menu(cmd) => self.cmds.push(cmd),
                Choice::Key(action) => self.run_key(action),
            }
        }
    }
}

#[test]
fn a_covered_command_palette_waits_for_its_own_escape() {
    let mut rig = super::debug::studio_tests::Rig::new("palette-covered");
    rig.manager.open_palette(&rig.ctx);
    kit::sheet::under_another_sheet("min-commands", egui::vec2(620.0, 448.0), |ctx| {
        rig.manager.palette_ui(ctx);
        assert!(rig.manager.palette.as_ref().unwrap().closing.is_none());
    });
}
