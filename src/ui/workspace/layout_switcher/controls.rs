//! Controls belonging to the switcher itself. Measure translations before
//! dropping a label, and keep the same accessible action on the bare icon.

use super::{Action, CopyDraft, Input, label, summary};
use crate::i18n::tr;
use crate::model::LayoutPreview;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::hints::{self, Hint};
use crate::ui::kit::{self, REGULAR, SEMIBOLD, focus, size};
use crate::ui::{accessibility, shortcut, theme};
use eframe::egui::{self, Color32, Rect, Response, Sense, Ui, Vec2, pos2, vec2};

fn width(ui: &Ui, text: &str, size: f32, weight: f32) -> f32 {
    kit::galley(ui, text, size, weight, Color32::PLACEHOLDER, f32::INFINITY)
        .size()
        .x
}

pub(super) fn tool_width(ui: &Ui, text: &str) -> f32 {
    42. + width(ui, text, size::BODY, REGULAR)
}

pub(super) fn tool(
    ui: &mut Ui,
    rect: Rect,
    key: &str,
    icon: Icon,
    text: &str,
    enabled: bool,
) -> Response {
    let rect = Rect::from_center_size(rect.center(), vec2(rect.width(), 34.));
    let response = ui.interact(
        rect,
        ui.scope_id().with(key),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let color = if enabled {
        theme::text_secondary()
    } else {
        theme::text_tertiary()
    };
    if response.hovered() && enabled {
        ui.painter().rect_filled(rect, 6., theme::ink(16));
    }
    if response.has_focus() {
        focus::paint_ring(ui.painter(), rect, 6.);
    }
    let compact = rect.width() < 42.;
    let center = if compact {
        rect.center()
    } else {
        pos2(rect.left() + 16., rect.center().y)
    };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(center, Vec2::splat(16.)),
        icon,
        if icon == Icon::TriangleFill {
            kit::ORANGE
        } else {
            color
        },
    );
    if !compact {
        label(
            ui,
            Rect::from_min_max(rect.min + vec2(32., 0.), rect.max - vec2(6., 0.)),
            text,
            size::BODY,
            REGULAR,
            if enabled {
                theme::text_primary()
            } else {
                color
            },
        );
    }
    let response = accessibility::button(response, text, enabled);
    if compact {
        response.on_hover_text(text)
    } else {
        response
    }
}

pub(super) fn header(ui: &mut Ui, rect: Rect, input: &Input<'_>, editing: bool) -> Option<Action> {
    let inset = if rect.width() < 720. { 12. } else { 24. };
    let title = if input.templates {
        tr!("Templates")
    } else {
        tr!("Layouts")
    };
    let title_width = width(ui, title, size::TITLE2, SEMIBOLD).min(rect.width() * 0.28);
    label(
        ui,
        Rect::from_min_size(rect.min + vec2(inset, 0.), vec2(title_width, rect.height())),
        title,
        size::TITLE2,
        SEMIBOLD,
        theme::text_primary(),
    );

    let autosave = if input.failed {
        Icon::TriangleFill
    } else if input.autosave {
        Icon::Check
    } else {
        Icon::Minus
    };
    let items = if input.templates {
        vec![
            (
                "layouts",
                Icon::Layers,
                tr!("Layouts"),
                Action::ToggleTemplates,
            ),
            (
                "save-template",
                Icon::Save,
                tr!("Save as template"),
                Action::Save,
            ),
        ]
    } else {
        vec![
            ("new", Icon::Plus, tr!("New layout"), Action::New),
            ("save", Icon::Save, tr!("Save layout"), Action::Save),
            ("autosave", autosave, tr!("Autosave"), Action::Autosave),
            (
                "import",
                Icon::Download,
                tr!("Import from TradingView…"),
                Action::Import,
            ),
            (
                "templates",
                Icon::Books,
                tr!("Templates"),
                Action::ToggleTemplates,
            ),
        ]
    };
    let hint = shortcut::SAVE.label();
    let hint_width = width(ui, &hint, size::SUBHEADLINE, REGULAR) + 12.;
    let start = rect.left() + inset + title_width;
    let end = rect.right() - 48.;
    let room = end - start;
    let mut widths: Vec<_> = items
        .iter()
        .map(|(_, _, text, _)| tool_width(ui, text))
        .collect();
    let show_hint = widths.iter().sum::<f32>() + hint_width + 52. <= room;
    if show_hint {
        widths[1] += hint_width;
    }
    for i in [3, 0, 1, 2, 4] {
        if i >= widths.len() {
            continue;
        }
        if widths.iter().sum::<f32>() + 24. <= room {
            break;
        }
        widths[i] = 34.;
    }
    let gap = ((room - widths.iter().sum::<f32>()) / 5.).max(0.);
    let mut x = start + gap;
    let mut action = None;
    for ((key, icon, text, request), w) in items.into_iter().zip(widths) {
        let toggle = matches!(request, Action::Autosave);
        let enabled = if toggle {
            input.active.is_some()
        } else {
            !editing
        };
        let slot = Rect::from_min_size(pos2(x, rect.top()), vec2(w, rect.height()));
        let mut button = tool(ui, slot, key, icon, text, enabled);
        if show_hint && matches!(request, Action::Save) {
            label(
                ui,
                Rect::from_min_max(pos2(slot.right() - hint_width, slot.top()), slot.max),
                &hint,
                size::SUBHEADLINE,
                REGULAR,
                theme::text_secondary(),
            );
        }
        if toggle {
            let status = if input.autosave {
                tr!("Autosave, on")
            } else {
                tr!("Autosave, off")
            };
            let explanation = if !enabled {
                tr!("Save the layout first, then Autosave can keep it up to date.")
            } else if input.failed {
                tr!("The last autosave could not be written. Choose Save layout.")
            } else {
                tr!("Write changes to this layout a moment after you make them.")
            };
            button = accessibility::selected_as_with_availability(
                button,
                egui::Role::CheckBox,
                status,
                input.autosave,
                enabled,
            )
            .on_hover_text(explanation);
        }
        if enabled && button.clicked() {
            action = Some(request);
        }
        x += w + gap;
    }
    let close = Rect::from_center_size(pos2(rect.right() - 29., rect.center().y), Vec2::splat(32.));
    if tool(
        ui,
        close,
        "close",
        Icon::Xmark,
        if editing { tr!("Cancel") } else { tr!("Close") },
        true,
    )
    .clicked()
    {
        return Some(Action::Close);
    }
    action
}

pub(super) fn title(ui: &mut Ui, rect: Rect, row: &LayoutPreview, template: bool) -> (f32, bool) {
    let y = rect.top() + if rect.height() < 360. { 22. } else { 34. };
    let copy = tr!("Make a copy");
    let width = tool_width(ui, copy);
    let width = if width < rect.width() * 0.57 {
        width
    } else {
        34.
    };
    let button = Rect::from_center_size(pos2(rect.right() - width / 2., y), vec2(width, 34.));
    let copy = !template && tool(ui, button, "copy", Icon::Duplicate, copy, true).clicked();
    let title = Rect::from_min_max(
        pos2(rect.left(), y - 14.),
        pos2(
            if template {
                rect.right()
            } else {
                button.left() - 8.
            },
            y + 14.,
        ),
    );
    label(
        ui,
        title,
        &row.name,
        size::TITLE2,
        SEMIBOLD,
        theme::text_primary(),
    );
    ui.interact(title, ui.scope_id().with("title"), Sense::hover())
        .on_hover_text(&row.name);
    let linked = if row.panes.iter().filter(|p| p.market().is_some()).count() < 2 {
        ""
    } else if row.linked {
        tr!("Linked symbol")
    } else {
        tr!("Independent symbols")
    };
    let sub = Rect::from_min_size(pos2(rect.left(), y + 15.), vec2(rect.width(), 20.));
    label(
        ui,
        sub,
        &summary(row, linked),
        size::CALLOUT,
        REGULAR,
        theme::text_secondary(),
    );
    (sub.bottom() + 17., copy)
}

pub(super) fn buttons(
    ui: &mut Ui,
    rect: Rect,
    row: Option<&LayoutPreview>,
    active: Option<u64>,
    draft: Option<&CopyDraft>,
    template: bool,
) -> Option<Action> {
    let rect = rect.shrink2(vec2(if rect.width() < 720. { 12. } else { 24. }, 0.));
    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    bar.spacing_mut().item_spacing.x = 12.;
    let mut press = |text, primary, enabled, min| {
        let response = kit::neutral_button(&mut bar, text, primary, enabled, false, min);
        if response.has_focus() {
            focus::paint_ring(bar.painter(), response.rect, 8.);
        }
        enabled && response.clicked()
    };
    let escape = if let Some(draft) = draft {
        let name = draft.name.trim();
        if press(
            tr!("Save copy"),
            true,
            row.is_some() && !name.is_empty(),
            124.,
        ) {
            return row.map(|row| Action::SaveCopy(row.id, name.to_owned()));
        }
        if press(tr!("Cancel"), false, true, 90.) {
            return Some(Action::Close);
        }
        tr!("Cancel")
    } else {
        if press(
            if template {
                tr!("New layout")
            } else {
                tr!("Open layout")
            },
            true,
            row.is_some(),
            148.,
        ) {
            return row.map(|row| Action::Open(row.id));
        }
        if row.is_some_and(|row| Some(row.id) == active) {
            bar.add_space(8.);
            bar.label(kit::text(
                tr!("Current layout"),
                size::CALLOUT,
                REGULAR,
                theme::text_secondary(),
            ));
        }
        tr!("Close")
    };
    let mut keys = Vec::new();
    if draft.is_none() && row.is_some() {
        keys.push(Hint::new(&["↑", "↓"], tr!("Preview")));
    }
    keys.push(Hint::new(&["Esc"], escape));
    hints::spaced_hint_row(
        ui,
        bar.available_rect_before_wrap(),
        keys,
        size::CALLOUT,
        hints::WIDE_HINT_GAP,
        &[tr!("Preview"), escape],
    );
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::accessibility::AccessNodes;
    use egui::accesskit::Toggled;

    fn header_nodes(
        active: Option<u64>,
        autosave: bool,
        editing: bool,
        enabled: bool,
    ) -> AccessNodes {
        let ctx = egui::Context::default();
        let mut nodes = AccessNodes::start(&ctx);
        let input = Input {
            tab: 1,
            layouts: &[],
            templates: false,
            active,
            autosave,
            failed: false,
            candles: &|_| &[],
        };
        nodes.absorb(ctx.run_ui(Default::default(), |ui| {
            ui.add_enabled_ui(enabled, |ui| {
                let rect = Rect::from_min_size(ui.cursor().min, vec2(760., 62.));
                header(ui, rect, &input, editing);
            });
        }));
        nodes
    }

    #[test]
    fn assistive_technology_knows_when_autosave_is_unavailable_and_when_it_is_off() {
        let unnamed = header_nodes(None, false, false, true);
        let toggle = unnamed.find("Autosave, off").unwrap();
        assert_eq!(toggle.toggled(), Some(Toggled::False));
        assert!(toggle.is_disabled());
        let named = header_nodes(Some(7), false, false, true);
        assert!(!named.find("Autosave, off").unwrap().is_disabled());
        let blocked = header_nodes(Some(7), true, false, false);
        let toggle = blocked.find("Autosave, on").unwrap();
        assert_eq!(toggle.toggled(), Some(Toggled::True));
        assert!(toggle.is_disabled());
    }

    #[test]
    fn assistive_technology_knows_which_actions_are_available_while_naming_a_copy() {
        let draft = header_nodes(Some(7), true, true, true);
        let normal = header_nodes(Some(7), true, false, true);
        for name in ["New layout", "Save layout", "Import from TradingView…"] {
            assert!(draft.find(name).unwrap().is_disabled(), "{name}");
            assert!(!normal.find(name).unwrap().is_disabled(), "{name}");
        }
        assert!(!draft.find("Cancel").unwrap().is_disabled());
        assert!(!draft.find("Autosave, on").unwrap().is_disabled());
    }
}
