//! The saved layout switcher. The list and the detail pane show the same resolved
//! layout. Only an explicit command leaves the preview and reaches the workspace.

mod controls;
mod list;
mod preview;

use super::layout_prompts::{self, NamePrompt};
use crate::i18n::{tr, tr_n};
use crate::model::{LayoutPane, LayoutPreview};
use crate::ui::icons::Icon;
use crate::ui::kit::{self, REGULAR, SEMIBOLD, focus, sheet, size};
use crate::ui::{shortcut, theme};
use eframe::egui::{self, Color32, Id, Key, Modifiers, Rect, Sense, Stroke, Ui, pos2, vec2};
use local_charts_market_core::Kline;

pub(crate) struct Input<'a> {
    pub tab: u64,
    pub layouts: &'a [LayoutPreview],
    pub templates: bool,
    pub active: Option<u64>,
    pub autosave: bool,
    pub failed: bool,
    pub candles: &'a dyn Fn(&LayoutPane) -> &'a [Kline],
}

pub(crate) enum Action {
    Close,
    New,
    Save,
    Autosave,
    Import,
    ToggleTemplates,
    Open(u64),
    Rename(u64, String),
    Delete(u64),
    MakeCopy(u64, String),
    SaveCopy(u64, String),
}

struct CopyDraft {
    name: String,
    focus: bool,
    /// Only a copy of the open tab can include edits beyond its last save.
    current: Option<LayoutPreview>,
}

pub(crate) struct State {
    pub(crate) templates: bool,
    selected: Option<u64>,
    reveal: bool,
    offset: f32,
    copy: Option<CopyDraft>,
}

impl State {
    pub(crate) fn new(active: Option<u64>) -> Self {
        Self {
            selected: active,
            templates: false,
            reveal: true,
            offset: 0.,
            copy: None,
        }
    }

    pub(crate) fn templates(selected: Option<u64>) -> Self {
        Self {
            templates: true,
            ..Self::new(selected)
        }
    }

    pub(crate) fn begin_copy(&mut self, name: &str, current: Option<LayoutPreview>) {
        self.copy = Some(CopyDraft {
            name: tr!("{name} copy", name = name),
            focus: true,
            current,
        });
    }

    fn select(&mut self, id: u64) {
        self.selected = Some(id);
        self.copy = None;
    }

    fn keys(&mut self, ctx: &egui::Context, id: Id, rows: &[LayoutPreview]) -> Option<Action> {
        if self.copy.is_some() || !focus::modal_keys(ctx, id) || ctx.text_edit_focused() {
            return None;
        }
        if ctx.input_mut(|i| shortcut::SAVE.consume_once(i)) {
            return Some(Action::Save);
        }
        if rows.is_empty() {
            return None;
        }
        let index = rows.iter().position(|row| Some(row.id) == self.selected);
        let arrow = ctx.input_mut(|i| {
            [Key::ArrowDown, Key::ArrowUp]
                .into_iter()
                .find(|&key| i.consume_key(Modifiers::NONE, key))
        });
        if let Some(arrow) = arrow {
            let n = rows.len();
            let next = if arrow == Key::ArrowDown {
                index.map_or(0, |i| (i + 1) % n)
            } else {
                index.map_or(n - 1, |i| (i + n - 1) % n)
            };
            ctx.memory_mut(|memory| {
                memory.move_focus(egui::FocusDirection::None);
                if let Some(widget) = memory.focused() {
                    memory.surrender_focus(widget);
                }
            });
            self.select(rows[next].id);
            self.reveal = true;
            return None;
        }
        let row = &rows[index?];
        if !self.templates && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F2)) {
            return Some(Action::Rename(row.id, row.name.clone()));
        }
        if ctx.input_mut(|i| shortcut::REMOVE_ROW.consume_once(i)) {
            return Some(Action::Delete(row.id));
        }
        focus::default_enter(ctx, id, true).then_some(Action::Open(row.id))
    }

    pub(crate) fn show(&mut self, ctx: &egui::Context, input: &Input<'_>) -> Option<Action> {
        let id = Id::unique(("layout-switcher", input.tab, ctx.viewport_id()));
        let room = ctx.content_rect().size() - vec2(24., 24.);
        let size = room.min(vec2(978., 606.)).max(vec2(320., 300.));
        if self.selected.is_none() {
            self.selected = input.layouts.first().map(|layout| layout.id);
        }
        let keys = self.keys(ctx, id, input.layouts);
        let typing = ctx.text_edit_focused();
        let (clicked, dismissed) = sheet::show_dismissable(ctx, id, size.x, |ui| {
            focus::note_modal(ui, id);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            self.contents(ui, rect, input)
        });
        let action = clicked.or(keys);
        if dismissed || matches!(action, Some(Action::Close)) {
            if self.copy.take().is_none() {
                return Some(Action::Close);
            }
            ctx.request_repaint();
            return None;
        }
        if action.is_none()
            && let Some(copy) = self.copy.as_mut()
            && focus::modal_keys(ctx, id)
            && (typing || ctx.memory(|m| m.focused().is_none()))
            && focus::take_return(ctx)
        {
            if copy.name.trim().is_empty() {
                copy.focus = true;
            } else if let Some(row) = input
                .layouts
                .iter()
                .find(|row| Some(row.id) == self.selected)
            {
                return Some(Action::SaveCopy(row.id, copy.name.trim().to_owned()));
            }
        }
        action
    }

    fn contents(&mut self, ui: &mut Ui, rect: Rect, input: &Input<'_>) -> Option<Action> {
        let narrow = rect.width() < 720.;
        let top = rect.top() + if narrow { 50. } else { 62. };
        let bottom = rect.bottom() - 52.;
        let divider = rect.left() + (rect.width() * 0.32).clamp(145., 310.);
        let left = Rect::from_min_max(pos2(rect.left(), top), pos2(divider, bottom));
        let detail = Rect::from_min_max(pos2(divider, top), pos2(rect.right(), bottom));
        let head = Rect::from_min_max(rect.min, pos2(rect.right(), top));
        let foot = Rect::from_min_max(pos2(rect.left(), bottom), rect.max);
        let rule = Stroke::new(1., theme::border());
        ui.painter().rect_filled(left, 0., theme::chrome());
        ui.painter().vline(divider, left.y_range(), rule);
        for y in [top, bottom] {
            ui.painter().hline(rect.x_range(), y, rule);
        }

        let mut action = controls::header(ui, head, input, self.copy.is_some());
        action = self.list(ui, left, input).or(action);
        let row = input
            .layouts
            .iter()
            .find(|row| Some(row.id) == self.selected);
        if let Some(row) = row {
            let pad = if narrow { 12. } else { 24. };
            let area = detail.shrink2(vec2(pad, 0.));
            let (layout, start) = if let Some(draft) = &mut self.copy {
                let start = editor(ui, area, draft);
                (draft.current.as_ref().unwrap_or(row), start)
            } else {
                let (start, copy) = controls::title(ui, area, row, self.templates);
                if copy {
                    action = Some(Action::MakeCopy(row.id, row.name.clone()));
                }
                action = self.manage(ui, left, row).or(action);
                (row, start)
            };
            preview::show(
                ui,
                Rect::from_min_max(pos2(area.left(), start), area.max),
                layout,
                input,
            );
        } else {
            let message = if self.templates && input.layouts.is_empty() {
                tr!("New layouts can start from it. Drawings are not part of a template.")
            } else if input.layouts.is_empty() {
                tr!("Save a layout from the layout menu and it will show up here.")
            } else {
                tr!("The layout changed or is no longer available.")
            };
            let label = kit::centered_paragraph(
                ui,
                message,
                size::BODY,
                REGULAR,
                theme::text_secondary(),
                (detail.width() - 32.).max(1.).min(320.),
            );
            ui.painter().galley(
                detail.center() - vec2(0., label.size().y / 2.),
                label,
                theme::text_secondary(),
            );
        }
        controls::buttons(
            ui,
            foot,
            row,
            input.active,
            self.copy.as_ref(),
            self.templates,
        )
        .or(action)
    }
}

fn editor(ui: &mut Ui, area: Rect, draft: &mut CopyDraft) -> f32 {
    let mut field = ui.new_child(egui::UiBuilder::new().max_rect(area));
    field.add_space(if area.height() < 360. { 10. } else { 21. });
    field.label(kit::text(
        tr!("Make a copy"),
        size::TITLE2,
        SEMIBOLD,
        theme::text_primary(),
    ));
    field.add_space(12.);
    kit::field_title(&mut field, tr!("Layout name"));
    let id = field.scope_id().with("layout-copy-name");
    layout_prompts::name_field(&mut field, id, &mut draft.name, &mut draft.focus);
    field.add_space(10.);
    field.label(kit::text(
        NamePrompt::Copy.message(),
        size::CALLOUT,
        REGULAR,
        theme::text_secondary(),
    ));
    field.min_rect().bottom() + 15.
}

/// A single line, vertically centred in its slot. Its measured width lets a
/// neighbour follow the actual translation.
fn label(ui: &Ui, rect: Rect, text: &str, size: f32, weight: f32, color: Color32) -> f32 {
    if rect.width() <= 0. {
        return 0.;
    }
    let galley = kit::galley(ui, text, size, weight, color, rect.width());
    let measured = galley.size();
    ui.painter_at(rect).galley(
        pos2(rect.left(), rect.center().y - measured.y / 2.),
        galley,
        color,
    );
    measured.x
}

fn summary(row: &LayoutPreview, subtitle: &str) -> String {
    let panels: Vec<_> = row
        .panes
        .iter()
        .filter_map(|pane| pane.panel().map(|kind| kind.title()))
        .collect();
    let count = row.panes.len() - panels.len();
    if count == 0 && !panels.is_empty() {
        return panels.join(", ");
    }
    let subtitle = std::iter::once(subtitle)
        .filter(|value| !value.is_empty())
        .chain(panels)
        .collect::<Vec<_>>()
        .join(", ");
    if subtitle.is_empty() {
        tr_n!(count, "{count} chart", "{count} charts")
    } else {
        tr_n!(
            count,
            "{count} chart · {timeframe}",
            "{count} charts · {timeframe}",
            timeframe = subtitle
        )
    }
}

pub(crate) fn confirm_delete(ctx: &egui::Context, tab: u64, name: &str) -> Option<bool> {
    let confirm = kit::Confirm {
        icon: Icon::Trash,
        title: &tr!("Delete “{name}”?", name = name),
        message: tr!("This can't be undone"),
        destructive: tr!("Delete"),
    };
    kit::confirm(ctx, Id::unique(("layout-delete", tab)), &confirm)
        .map(|outcome| outcome == kit::ConfirmOutcome::Confirmed)
}
