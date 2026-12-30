//! The time and price zoom rulers with Reset view, and the footer line with the
//! image's summary and the two ways to export it.

use super::{Action, Export, Input, Output, PAD};
use crate::i18n::tr;
use crate::model::chart::snapshot::framing::{Dial, MAX, MIN, Step, multiplier_text};
use crate::ui::icons::Icon;
use crate::ui::kit::ruler::{Ruler, RulerEvent, ruler};
use crate::ui::kit::{self, REGULAR, Tone, size};
use crate::ui::theme;
use eframe::egui::{self, Id, Rect, Sense, Stroke, Ui, pos2, vec2};

/// The footer stays visible when the picture controls scroll.
pub(super) const BAR_HEIGHT: f32 = 62.0;
const BUTTON_HEIGHT: f32 = 32.0;

/// Framing is about the camera, never a request to change the output pixel dimensions.
pub(super) fn framing(ui: &mut Ui, input: &Input<'_>, output: &mut Output) {
    let framing = input.config.framing;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::hover());
    let title = kit::galley(
        ui,
        tr!("Framing"),
        size::BODY,
        kit::SEMIBOLD,
        theme::text_primary(),
        f32::INFINITY,
    );
    ui.painter().galley(
        pos2(row.left(), row.center().y - title.size().y * 0.5),
        title,
        theme::text_primary(),
    );
    if input.reframable && !framing.is_default() && reset_button(ui, row).clicked() {
        output.actions.push(Action::ResetView);
    }
    for (index, (dial, label)) in [
        (Dial::Width, tr!("Time zoom")),
        (Dial::Height, tr!("Price zoom")),
    ]
    .into_iter()
    .enumerate()
    {
        let width = kit::galley(
            ui,
            label,
            size::SUBHEADLINE + 0.5,
            REGULAR,
            theme::text_secondary(),
            f32::INFINITY,
        )
        .size()
        .x;
        // The shared ruler needs 128 points for the track, two gaps and a readout.
        let above = width.ceil() + 190. > ui.available_width();
        if above {
            ui.label(kit::text(
                label,
                size::SUBHEADLINE,
                REGULAR,
                theme::text_secondary(),
            ));
        }
        let value = framing.dial(dial);
        let readout = multiplier_text(value);
        let id = Id::unique(("studio-dial", index));
        let result = ruler(
            ui,
            &Ruler {
                id,
                label: if above { "" } else { label },
                name: label,
                value,
                range: (MIN, MAX),
                home: 1.0,
                readout: &readout,
                enabled: input.reframable,
                hint: tr!("Not available for several charts"),
            },
        );
        output.interacting |= result.dragging;
        if input.reframable {
            result.response.on_hover_text(dial_hint(dial));
        }
        for event in result.events {
            output.actions.push(match event {
                RulerEvent::Dragged(value) => Action::DragDial(dial, value),
                RulerEvent::Released => Action::ReleaseDial,
                RulerEvent::Nudged { up, coarse } => Action::StepDial(
                    dial,
                    if coarse { Step::Coarse } else { Step::Fine },
                    if up { 1 } else { -1 },
                ),
                RulerEvent::Reset => Action::ResetDial(dial),
            });
        }
    }
}

fn dial_hint(dial: Dial) -> &'static str {
    match dial {
        Dial::Width => {
            tr!(
                "How much of the time axis the image shows. Drag the ruler left to zoom in, right to zoom out; double-click to reset."
            )
        }
        Dial::Height => {
            tr!(
                "How much of the price axis the image shows. Drag the ruler left to zoom in, right to zoom out; double-click to reset."
            )
        }
    }
}

/// `⟲ Reset view`, a quiet text button at the row's right end.
fn reset_button(ui: &mut Ui, row: Rect) -> egui::Response {
    let label = kit::galley(
        ui,
        tr!("Reset view"),
        size::SUBHEADLINE + 1.0,
        REGULAR,
        theme::text_primary(),
        f32::INFINITY,
    );
    let size = vec2(11.0 + 14.0 + 6.0 + label.size().x + 11.0, 26.0);
    let rect = Rect::from_min_size(
        pos2(row.right() - size.x, row.center().y - size.y / 2.0),
        size,
    );
    let response = ui
        .interact(rect, Id::unique("studio-reset-view"), Sense::click())
        .on_hover_text(tr!("Back to the view the capture started with"))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let response = crate::ui::accessibility::label(response, tr!("Reset view"));
    let painter = ui.painter();
    if response.is_pointer_button_down_on() {
        painter.rect_filled(rect, 7.0, kit::primary(0.14));
    } else if response.hovered() {
        painter.rect_filled(rect, 7.0, kit::primary(0.08));
    }
    if response.has_focus() {
        painter.rect_stroke(
            rect,
            7.0,
            Stroke::new(1.5, theme::text_secondary()),
            egui::StrokeKind::Inside,
        );
    }
    crate::ui::icons::paint(
        painter,
        Rect::from_center_size(
            pos2(rect.left() + 11.0 + 7.0, rect.center().y),
            vec2(14.0, 14.0),
        ),
        Icon::ResetView,
        theme::text_secondary(),
    );
    painter.galley(
        pos2(
            rect.left() + 11.0 + 14.0 + 6.0,
            rect.center().y - label.size().y / 2.0,
        ),
        label,
        theme::text_primary(),
    );
    response
}

/// The hairline, the summary at the left and the export buttons at the right.
pub(super) fn bar(ui: &mut Ui, input: &Input<'_>, width: f32, output: &mut Output) {
    let (row, _) = ui.allocate_exact_size(vec2(width, BAR_HEIGHT), Sense::hover());
    ui.painter().hline(
        row.x_range(),
        row.top(),
        Stroke::new(1.0, theme::separator()),
    );
    let centre = row.center().y + 0.5;
    let mut x = row.right() - PAD;
    let busy = input.exporting;
    let can = input.can_export && busy.is_none();
    // Right to left: the main action first, so it ends the row.
    for (export, label, prominent) in [
        (Export::Download, tr!("Download PNG"), true),
        (Export::CopyImage, tr!("Copy image"), false),
    ] {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_size(
                    pos2(row.left(), centre - BUTTON_HEIGHT / 2.0),
                    vec2(x - row.left(), BUTTON_HEIGHT),
                ))
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        let response = kit::neutral_button(
            &mut child,
            label,
            prominent,
            can,
            busy == Some(export),
            104.0,
        );
        x = response.rect.left() - 10.0;
        if response.clicked() && can {
            output.actions.push(Action::Export(export));
        }
    }
    let room = (x - (row.left() + PAD) - 8.0).max(40.0);
    let (text, color) = match input.summary {
        Ok(text) => (text, theme::text_secondary()),
        Err(problem) => (problem, Tone::Warning.text()),
    };
    let galley = kit::paragraph(ui, text, size::CALLOUT, REGULAR, color, room);
    let left = row.left() + PAD;
    let top = centre - galley.size().y / 2.;
    let stamp = tr!(
        "Frozen at {time} UTC",
        time = kit::time_text::time_text(input.frozen_at)
    );
    let frozen = kit::galley(
        ui,
        &stamp,
        size::SUBHEADLINE,
        REGULAR,
        theme::text_secondary(),
        room,
    );
    let stamp_space = frozen.size().y + 3.;
    let mut summary_top = top;
    if input.summary.is_ok() {
        let beside = galley.size().x + 20. + frozen.size().x <= room;
        if beside {
            ui.painter().galley(
                pos2(left + galley.size().x + 20., centre - frozen.size().y * 0.5),
                frozen,
                theme::text_secondary(),
            );
        } else if stamp_space + galley.size().y <= row.height() - 8. {
            summary_top -= stamp_space * 0.5;
            ui.painter().galley(
                pos2(left, summary_top + galley.size().y + 3.),
                frozen,
                theme::text_secondary(),
            );
        }
    }
    ui.painter().galley(pos2(left, summary_top), galley, color);
}
