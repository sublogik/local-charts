//! Per-pane reader position. Scrolling does not edit a drawing or touch undo.
use super::*;
use crate::ui::drawing::content::reader::{self, Action};
use eframe::egui::{Event, MouseWheelUnit};

#[derive(Default)]
pub(super) struct Readers {
    pub offsets: HashMap<u64, (u64, f32)>,
    captured: Option<u64>,
}

fn wheel_delta(events: &[Event], page: f32) -> f32 {
    events
        .iter()
        .filter_map(|event| {
            let Event::MouseWheel { unit, delta, .. } = event else {
                return None;
            };
            let step = match unit {
                MouseWheelUnit::Point => 1.0,
                MouseWheelUnit::Line => 42.0,
                MouseWheelUnit::Page => page.max(30.0),
            };
            Some(delta.y * step)
        })
        .sum()
}

impl DrawingLayer {
    pub(in crate::ui) fn post_owns_wheel(&self, ctx: &egui::Context) -> bool {
        self.readers.captured == Some(ctx.cumulative_pass_nr())
    }

    pub(super) fn scroll_post(&mut self, ui: &egui::Ui, frame: &DrawingFrame, proj: &Projection) {
        self.readers.captured = None;
        let Some((point, hit)) = self.pointer.zip(self.hover) else {
            return;
        };
        let Some(drawing) = frame
            .drawings
            .iter()
            .find(|d| d.id() == hit.id && d.tool() == Some(Tool::Post))
        else {
            return;
        };
        let Some(screen) = self.screen(drawing, proj) else {
            return;
        };
        let Some(view) = &screen.card else { return };
        if !view.rect.contains(point) {
            return;
        }
        if reader::hit(&view.card, view.rect, point).is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if view.card.collapsed {
            return;
        }
        // Capture before checking the delta or the scroll range. The beginning,
        // the end and a short post must not transfer a scroll to the chart.
        self.readers.captured = Some(ui.ctx().cumulative_pass_nr());
        let delta = ui.input(|input| wheel_delta(&input.events, view.rect.height() - 100.0));
        if delta.abs() < f32::EPSILON {
            return;
        }
        let max = reader::max_scroll(ui.painter(), view.rect, &view.card, view.timing);
        let next = (self.post_offset(drawing).min(max) - delta).clamp(0.0, max);
        if next == 0.0 {
            self.readers.offsets.remove(&hit.id);
        } else {
            self.readers
                .offsets
                .insert(hit.id, (view.card.link.id, next));
        }
        ui.ctx().request_repaint();
    }

    pub(in crate::ui) fn post_offset(&self, drawing: &Drawing) -> f32 {
        let Some(Geometry::Card { card, .. }) = drawing.geometry() else {
            return 0.0;
        };
        self.readers
            .offsets
            .get(&drawing.id())
            .filter(|(id, _)| *id == card.link.id)
            .map_or(0.0, |(_, v)| *v)
    }

    pub(super) fn post_action(
        &mut self,
        hit: Hit,
        point: Pos2,
        frame: &mut DrawingFrame,
        proj: &Projection,
    ) -> bool {
        let Some(drawing) = frame
            .drawings
            .iter()
            .find(|d| d.id() == hit.id && d.tool() == Some(Tool::Post))
        else {
            return false;
        };
        let Some(screen) = self.screen(drawing, proj) else {
            return false;
        };
        let Some(view) = &screen.card else {
            return false;
        };
        let Some(action) = reader::hit(&view.card, view.rect, point) else {
            return false;
        };
        let request = match action {
            Action::Open => LinkRequest::Open,
            Action::Profile => LinkRequest::Profile,
            _ if drawing.locked() => return false,
            Action::Fold => {
                let mut next = drawing.clone();
                if let Some(Geometry::Card { anchor, card }) = next.geometry_mut() {
                    card.collapsed = !card.collapsed;
                    if !card.collapsed {
                        let at = placed_card_rect(card, view.rect.min, proj.plot).min;
                        if at != view.rect.min {
                            *anchor = proj.anchor(at);
                        }
                    }
                }
                frame.commands.push(DrawingCommand::Replace {
                    id: hit.id,
                    drawing: next,
                });
                frame.select = Some(Vec::new());
                return true;
            }
            Action::Paste => {
                self.readers.offsets.remove(&hit.id);
                LinkRequest::PasteText
            }
            Action::Fetch => LinkRequest::Fetch,
        };
        frame.link_request = Some((hit.id, request));
        frame.select = Some(Vec::new());
        true
    }
}

/// Place a new link beside its candle without covering it. A link with no
/// matching visible candle stays in view and reports why there is no line.
pub(super) fn pasted_corner(
    card: &crate::model::annotation::link_card::LinkCard,
    proj: &Projection,
) -> Pos2 {
    let plot = proj.plot;
    let size = placed_card_rect(card, plot.center(), plot).size();
    let centered = Rect::from_center_size(plot.center(), size);
    let Some(point) =
        note_shapes::post_candle(card, centered, proj).filter(|p| plot.x_range().contains(p.x))
    else {
        return centered.min;
    };
    let x = if plot.right() - point.x >= point.x - plot.left() {
        point.x + 24.0
    } else {
        point.x - 24.0 - size.x
    };
    let y = if point.y >= plot.center().y {
        point.y - size.y - 24.0
    } else {
        point.y + 24.0
    };
    placed_card_rect(card, egui::pos2(x, y), plot).min
}
