//! The Background swatches: six samples, each painted from the same colour definitions the
//! composer paints the backdrop with (`background::swatch`), so what is picked is what is made.

use crate::i18n::tr;
use crate::model::chart::snapshot::studio::Background;
use crate::ui::snapshot_studio::compose::background::{self, SwatchLook};
use crate::ui::{kit, theme};
use eframe::egui::{self, Color32, Id, Mesh, Painter, Pos2, Sense, Shape, Stroke, Ui, pos2, vec2};

const GAP: f32 = 8.;
const CORNER: f32 = 5.;

/// Taller sheets have room to name every sample under it. Keep all six choices in
/// reach on a short sheet, with the selected name beside the heading.
pub(super) fn row(ui: &mut Ui, selected: Background, tall: bool) -> Option<Background> {
    let count = Background::ALL.len();
    let columns = if tall { 3 } else { count };
    let width = (ui.available_width() - GAP * (columns - 1) as f32) / columns as f32;
    let height = if tall { 38. } else { 29. };
    let mut picked = None;
    for (line, group) in Background::ALL.chunks(columns).enumerate() {
        let labels = group
            .iter()
            .map(|b| {
                kit::paragraph(
                    ui,
                    b.label(),
                    kit::size::CAPTION,
                    kit::REGULAR,
                    theme::text_secondary(),
                    width,
                )
            })
            .collect::<Vec<_>>();
        let extra = if tall {
            labels.iter().map(|g| g.size().y).fold(0., f32::max) + 5.
        } else {
            0.
        };
        let (row, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), height + extra), Sense::hover());
        for (column, &background) in group.iter().enumerate() {
            let index = line * columns + column;
            let cell = egui::Rect::from_min_size(
                pos2(row.left() + column as f32 * (width + GAP), row.top()),
                vec2(width, height + extra),
            );
            let sample = egui::Rect::from_min_size(cell.min, vec2(width, height));
            let response = ui
                .interact(
                    cell,
                    Id::unique(("studio-background", index)),
                    Sense::click(),
                )
                .on_hover_text(background.label())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let response = crate::ui::accessibility::label(
                response,
                tr!("{name} background", name = background.label()),
            );
            let painter = ui.painter();
            paint(painter, sample, background::swatch(background));
            let ring = if background == selected {
                Some(theme::text_primary())
            } else if response.has_focus() || response.hovered() {
                Some(theme::text_secondary())
            } else {
                None
            };
            if let Some(color) = ring {
                painter.rect_stroke(
                    sample.expand(2.),
                    CORNER + 2.,
                    Stroke::new(1.5, color),
                    egui::StrokeKind::Outside,
                );
            }
            if tall {
                let g = &labels[column];
                painter.galley(
                    pos2(cell.center().x - g.size().x * 0.5, sample.bottom() + 5.),
                    g.clone(),
                    theme::text_secondary(),
                );
            }
            if response.clicked() {
                picked = Some(background);
            }
        }
    }
    picked
}

fn paint(painter: &Painter, rect: egui::Rect, look: SwatchLook) {
    match look {
        SwatchLook::Slashed => {
            painter.rect_filled(rect, CORNER, theme::background());
            painter.line_segment(
                [
                    rect.left_bottom() + vec2(3., -3.),
                    rect.right_top() + vec2(-3., 3.),
                ],
                Stroke::new(1., theme::ink(90)),
            );
        }
        SwatchLook::Dots { field, dot } => {
            painter.rect_filled(rect, CORNER, field);
            let middle = rect.center();
            let cols = ((rect.width() * 0.5 - 3.) / 6.) as i32;
            let rows = ((rect.height() * 0.5 - 3.) / 6.) as i32;
            for y in -rows..=rows {
                for x in -cols..=cols {
                    painter.circle_filled(middle + vec2(x as f32, y as f32) * 6., 0.8, dot);
                }
            }
        }
        SwatchLook::Gradient { corners } => {
            painter.add(Shape::mesh(gradient_sample(rect, corners)));
        }
    }
    painter.rect_stroke(
        rect,
        CORNER,
        Stroke::new(1., theme::ink(60)),
        egui::StrokeKind::Inside,
    );
}

/// Interpolate the composer's four corner colours around the rounded sample.
fn gradient_sample(rect: egui::Rect, corners: [Color32; 4]) -> Mesh {
    let at = |point: Pos2| {
        let uv = background::uv_in(rect, point);
        let top = corners[0].lerp_to_gamma(corners[1], uv.x);
        let bottom = corners[2].lerp_to_gamma(corners[3], uv.x);
        top.lerp_to_gamma(bottom, uv.y)
    };
    let mut path = Vec::new();
    egui::epaint::tessellator::path::rounded_rectangle(
        &mut path,
        egui::epaint::RoundedRect::new(rect, CORNER),
    );
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.center(), at(rect.center()));
    for &point in &path {
        mesh.colored_vertex(point, at(point));
    }
    let count = path.len() as u32;
    for i in 0..count {
        mesh.add_triangle(0, i + 1, 1 + (i + 1) % count);
    }
    mesh
}
