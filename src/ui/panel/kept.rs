//! What a panel draws of its last visit before its data is back: plain rows, and when they were
//! true. Nothing in it can be acted on but the button that fetches again.

use crate::i18n::tr;
use crate::model::panel::sleep::Kept;
use crate::ui::kit::{self, MEDIUM, REGULAR, size};
use crate::ui::theme;
use eframe::egui::{self, Ui, vec2};

const ROW: f32 = 24.0;
const PAD: f32 = 10.0;

/// Draws `kept` over the room of `ui`. `button` is the way on, when the panel waits for one;
/// returns whether it was pressed.
pub fn show(ui: &mut Ui, id: egui::Id, kept: &Kept, button: Option<&str>) -> bool {
    let mut pressed = false;
    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(PAD);
        let time = tr!(
            "As of {time}",
            time = kit::time_text::compact_text(kept.at_ms)
        );
        ui.add(
            egui::Label::new(kit::text(
                time,
                size::CAPTION,
                REGULAR,
                theme::text_secondary(),
            ))
            .truncate(),
        );
        if let Some(label) = button {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(PAD);
                pressed = kit::push_button(ui, None, label, true).clicked();
            });
        }
    });
    ui.add_space(6.0);
    let columns = kept
        .rows
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(0)
        .max(kept.columns.len())
        .max(1);
    let line = |ui: &mut Ui, cells: &[String], ink: egui::Color32, weight: f32| {
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), ROW), egui::Sense::hover());
        let width = (rect.width() - 2.0 * PAD) / columns as f32;
        for (index, cell) in cells.iter().enumerate() {
            let text = kit::galley(ui, cell, size::SUBHEADLINE, weight, ink, width - 6.0);
            let left = rect.left() + PAD + width * index as f32;
            // The first column names the row, the others are its figures.
            let x = if index == 0 {
                left
            } else {
                left + width - text.size().x
            };
            ui.painter().galley(
                egui::pos2(x, rect.center().y - text.size().y / 2.0),
                text,
                ink,
            );
        }
    };
    if !kept.columns.is_empty() {
        line(ui, &kept.columns, theme::text_tertiary(), MEDIUM);
    }
    egui::ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false])
        .vertical_scroll_offset(kept.scroll)
        .show_rows(ui, ROW, kept.rows.len(), |ui, rows| {
            for row in &kept.rows[rows] {
                line(ui, row, theme::text_secondary(), REGULAR);
            }
        });
    pressed
}
