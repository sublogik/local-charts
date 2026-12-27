//! What the chart grid draws around its cards: the cards' own frame, the cues of a card being
//! dragged and the edges that resize. Where everything lies is `local_charts_chart_core::grid`'s.

pub mod card;
pub mod drop;
pub mod menu;
pub mod splitter;

/// A grid can be split vertically into columns or horizontally into bands of cards.
/// Use the same logical coordinate system for layout, pointer hits and resizing.
#[derive(Clone, Copy, Debug)]
pub struct Axes(bool);

impl Axes {
    pub fn for_groups(groups: &[local_charts_chart_core::grid::ChartColumn]) -> Self {
        Self(groups.first().is_some_and(|group| group.horizontal()))
    }

    pub fn horizontal(self) -> bool {
        self.0
    }

    pub fn point(self, point: eframe::egui::Pos2) -> eframe::egui::Pos2 {
        if self.0 {
            eframe::egui::pos2(point.y, point.x)
        } else {
            point
        }
    }

    pub fn rect(self, rect: eframe::egui::Rect) -> eframe::egui::Rect {
        eframe::egui::Rect::from_min_max(self.point(rect.min), self.point(rect.max))
    }

    pub fn slot(self, at: card::Slot) -> card::Slot {
        if self.0 {
            card::Slot {
                columns: at.rows,
                column: at.row,
                rows: at.columns,
                row: at.column,
            }
        } else {
            at
        }
    }
}
