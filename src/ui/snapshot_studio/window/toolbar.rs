//! The picture's options stay beside the preview. Controls can wrap inside the column
//! for longer translations. A narrow or short window scrolls only the settings.

use super::{Action, Input, Output, footer, swatches};
use crate::i18n::{tr, tr_c};
use crate::model::chart::snapshot::studio::{Area, AspectRatio, Include, Style};
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, REGULAR, Segment, size};
use crate::ui::theme;
use eframe::egui::{
    self, Align, Id, Layout, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2,
};

/// Enough for the three area choices, all six swatches and the two rulers.
pub(super) const WIDTH: f32 = 344.;

/// Which segments share a line: each takes the next place on the line it is on unless it would
/// pass `room`, then starts the next. Always at least one group a line.
pub(super) fn lines(widths: &[f32], room: f32, gap: f32) -> Vec<Vec<usize>> {
    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut used = 0.0;
    for (index, width) in widths.iter().enumerate() {
        match lines.last_mut() {
            Some(line) if used + gap + width <= room => {
                line.push(index);
                used += gap + width;
            }
            _ => {
                lines.push(vec![index]);
                used = *width;
            }
        }
    }
    lines
}

fn area_options(input: &Input<'_>) -> Vec<Segment<'static, Area>> {
    input
        .areas
        .iter()
        .map(|&area| Segment::new(area, area.control_label()).tooltip(area.tooltip()))
        .collect()
}

fn style_options() -> Vec<Segment<'static, Style>> {
    Style::ALL
        .into_iter()
        .map(|style| Segment::new(style, style.label()).tooltip(style.tooltip()))
        .collect()
}

fn size_options(enabled: bool) -> Vec<Segment<'static, AspectRatio>> {
    AspectRatio::ALL
        .into_iter()
        .map(|size| {
            Segment::new(size, size.label()).tooltip(if enabled {
                size.tooltip()
            } else {
                tr!("Size applies to the Styled look")
            })
        })
        .collect()
}

fn options<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: Id,
    choices: &[Segment<'_, T>],
    current: T,
    enabled: bool,
) -> Option<T> {
    let width = ui.available_width();
    let widths = choices
        .iter()
        .map(|choice| kit::segments_width(ui, std::slice::from_ref(choice)))
        .collect::<Vec<_>>();
    let mut picked = None;
    for row in lines(&widths, width, -2. * kit::outline::INSET) {
        let first = row[0];
        let items = &choices[first..first + row.len()];
        let key = if first == 0 {
            id
        } else {
            id.with(("wrap", first))
        };
        let even = width / items.len() as f32;
        let response = if enabled && row.iter().all(|&i| widths[i] <= even) {
            kit::segments_filling(ui, key, items, current, width)
        } else {
            kit::segments(ui, key, items, current, enabled)
        };
        if response.is_some() {
            picked = response;
        }
    }
    picked
}

fn label(ui: &mut Ui, name: &str, value: Option<&str>) {
    let left = kit::galley(
        ui,
        name,
        size::BODY,
        kit::SEMIBOLD,
        theme::text_primary(),
        f32::INFINITY,
    );
    let right = value.map(|text| {
        kit::paragraph(
            ui,
            text,
            size::SUBHEADLINE,
            REGULAR,
            theme::text_secondary(),
            ui.available_width(),
        )
    });
    let together = right
        .as_ref()
        .is_none_or(|v| v.size().x + left.size().x + 8. <= ui.available_width());
    let extra = right.as_ref().map_or(0., |v| v.size().y);
    let height = if together {
        left.size().y.max(extra)
    } else {
        left.size().y + extra
    };
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.painter().galley(row.min, left, theme::text_primary());
    if let Some(value) = right {
        let pos = if together {
            pos2(
                row.right() - value.size().x,
                row.center().y - value.size().y * 0.5,
            )
        } else {
            pos2(row.left(), row.bottom() - value.size().y)
        };
        ui.painter().galley(pos, value, theme::text_secondary());
    }
}

pub(super) fn show(ui: &mut Ui, rect: Rect, input: &Input<'_>, output: &mut Output) {
    let mut side = ui.new_child(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    side.set_clip_rect(rect.intersect(ui.clip_rect()));
    let short = rect.height() < 550.;
    let gap = if short { 4. } else { 9. };
    side.spacing_mut().item_spacing = vec2(0., gap);
    egui::ScrollArea::vertical()
        .id_salt("picture-options")
        .auto_shrink([false, false])
        .show(&mut side, |ui| {
            let config = input.config;
            let divider = |ui: &mut Ui| {
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), gap), Sense::hover());
                ui.painter().hline(
                    rect.x_range(),
                    rect.center().y,
                    Stroke::new(1., theme::separator()),
                );
            };
            ui.add_space(gap);
            label(ui, tr_c!("what the image shows", "Area"), None);
            if let Some(area) = options(
                ui,
                Id::unique("studio-area"),
                &area_options(input),
                config.area,
                true,
            ) && (area != config.area || area == Area::Portion)
            {
                output.actions.push(Action::SetArea(area));
            }
            ui.add_space(gap);
            label(ui, tr!("Style"), None);
            if let Some(style) = options(
                ui,
                Id::unique("studio-style"),
                &style_options(),
                config.style,
                true,
            ) && style != config.style
            {
                output.actions.push(Action::SetStyle(style));
            }
            ui.add_space(gap);
            let shown = config.effective_size();
            label(ui, tr!("Aspect ratio"), Some(shown.tooltip()));
            let enabled = config.size_enabled();
            if let Some(size) = options(
                ui,
                Id::unique("studio-size"),
                &size_options(enabled),
                shown,
                enabled,
            ) && size != config.size
            {
                output.actions.push(Action::SetSize(size));
            }
            divider(ui);
            label(ui, tr!("Background"), Some(config.background.label()));
            ui.add_space(3.);
            if let Some(background) = swatches::row(ui, config.background, rect.height() >= 665.)
                && background != config.background
            {
                output.actions.push(Action::SetBackground(background));
            }
            ui.add_space(3.);
            divider(ui);
            label(ui, tr!("Include"), None);
            include(ui, input, output);
            divider(ui);
            footer::framing(ui, input, output);
            ui.add_space(gap);
        });
}

/// What an Include toggle says, and whether it can be used.
struct Toggle {
    name: &'static str,
    on: bool,
    /// Why it cannot be used, if it cannot.
    unavailable: Option<&'static str>,
}

/// Three named checkboxes, each switching its part on and off by itself.
fn include(ui: &mut Ui, input: &Input<'_>, output: &mut Output) {
    let config = input.config;
    let include = config.include;
    let toggles = [
        Toggle {
            name: tr!("Indicators"),
            on: include.indicators,
            unavailable: (!input.has_indicators).then_some(tr!("No indicators on this chart")),
        },
        Toggle {
            name: tr!("Drawings"),
            on: include.drawings,
            unavailable: (!input.has_drawings).then_some(tr!("No visible drawings")),
        },
        Toggle {
            name: tr!("Local Charts mark"),
            on: include.branding,
            unavailable: (config.style != Style::Styled)
                .then_some(tr!("The mark belongs to the Styled look")),
        },
    ];
    for (index, toggle) in toggles.iter().enumerate() {
        let usable = toggle.unavailable.is_none();
        let lit = toggle.on && usable;
        let color = if usable {
            theme::text_primary()
        } else {
            theme::text_tertiary()
        };
        let width = ui.available_width();
        let text = kit::paragraph(
            ui,
            toggle.name,
            size::BODY,
            REGULAR,
            color,
            (width - 32.).max(32.),
        );
        let (cell, _) =
            ui.allocate_exact_size(vec2(width, (text.size().y + 4.).max(23.)), Sense::hover());
        let response = ui.interact(
            cell,
            Id::unique(("studio-include", index)),
            if usable {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let described = if lit {
            tr!("{name}, on", name = toggle.name)
        } else {
            tr!("{name}, off", name = toggle.name)
        };
        let response = crate::ui::accessibility::label(response, described)
            .on_hover_text(toggle.unavailable.unwrap_or(toggle.name));
        if usable && response.hovered() {
            ui.painter().rect_filled(cell, 4., theme::ink(10));
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if response.has_focus() {
            ui.painter()
                .rect_stroke(cell, 4., Stroke::new(1., color), StrokeKind::Inside);
        }
        let check =
            Rect::from_center_size(pos2(cell.left() + 10., cell.center().y), vec2(16., 16.));
        if lit {
            ui.painter().rect_filled(check, 4., color);
            icons::paint(
                ui.painter(),
                check.shrink(2.),
                Icon::Check,
                theme::floating(),
            );
        } else {
            ui.painter().rect_stroke(
                check,
                4.,
                Stroke::new(1., theme::text_tertiary()),
                StrokeKind::Inside,
            );
        }
        ui.painter().galley(
            pos2(cell.left() + 28., cell.center().y - text.size().y * 0.5),
            text,
            color,
        );
        if usable && response.clicked() {
            output
                .actions
                .push(Action::SetInclude(toggled(include, index)));
        }
    }
}

fn toggled(mut include: Include, index: usize) -> Include {
    match index {
        0 => include.indicators = !include.indicators,
        1 => include.drawings = !include.drawings,
        _ => include.branding = !include.branding,
    }
    include
}

#[cfg(test)]
mod line_tests {
    use super::*;

    #[test]
    fn groups_share_a_line_until_the_next_would_not_fit() {
        let widths = [100.0, 100.0, 100.0, 100.0];
        assert_eq!(lines(&widths, 1_000.0, 10.0), vec![vec![0, 1, 2, 3]]);
        assert_eq!(lines(&widths, 330.0, 10.0), vec![vec![0, 1, 2], vec![3]]);
        assert_eq!(lines(&widths, 210.0, 10.0), vec![vec![0, 1], vec![2, 3]]);
        // Exactly the room is room enough.
        assert_eq!(lines(&widths, 430.0, 10.0), vec![vec![0, 1, 2, 3]]);
    }

    #[test]
    fn a_group_wider_than_the_window_still_gets_a_line() {
        assert_eq!(lines(&[500.0, 40.0], 300.0, 10.0), vec![vec![0], vec![1]]);
        assert!(lines(&[], 300.0, 10.0).is_empty());
    }
}
