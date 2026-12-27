//! The edges between the grid's columns, and between the cards of one column: a drag on one moves
//! room between the two it separates, a double click evens them out. Nothing is changed while the
//! drag lasts: the grid is drawn from a preview and the new sizes are handed over on release, so
//! autosave never sees a half-made drag.

use crate::i18n::tr;
use crate::ui::theme;
use eframe::egui::{self, CursorIcon, Id, Rect, Response, Role, Sense, Ui, Vec2, WidgetInfo, pos2};
use local_charts_chart_core::grid::{self, ChartColumn, MIN_COLUMN_WIDTH, MIN_ROW_HEIGHT};

/// How far either side of an edge the pointer still grabs it.
const GRAB: f32 = 3.0;

/// New sizes for the columns, or for the cards of one column.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Resize {
    /// The column whose cards are sized; `None` sizes the columns.
    column: Option<u64>,
    shares: Vec<u32>,
    rows: Vec<(u64, Vec<u32>)>,
}

impl Resize {
    pub fn apply(&self, columns: &mut [ChartColumn]) {
        match self.column {
            Some(column) => grid::set_row_heights(columns, column, &self.shares),
            None => grid::set_widths(columns, &self.shares),
        }
        for (id, weights) in &self.rows {
            grid::set_row_heights(columns, *id, weights);
        }
    }

    fn reset(columns: &[ChartColumn]) -> Self {
        Self {
            column: None,
            shares: vec![1; columns.len()],
            rows: columns
                .iter()
                .map(|c| (c.id, vec![1; c.chart_ids().len()]))
                .collect(),
        }
    }
}

/// One edge: after the card or column at `index`, in the column `column` for a card.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Edge {
    column: Option<u64>,
    index: usize,
}

impl Edge {
    /// The shares of what the edge separates, as `columns` has them.
    fn shares(self, columns: &[ChartColumn]) -> Vec<u32> {
        match self.column {
            Some(id) => columns
                .iter()
                .find(|column| column.id == id)
                .map(ChartColumn::row_shares)
                .unwrap_or_default(),
            None => grid::column_shares(columns),
        }
    }
}

/// A drag in progress, and the grid as it found it. Every frame is measured from there, so
/// rounding never builds up over a slow drag.
#[derive(Clone, Debug)]
pub struct EdgeDrag {
    /// The edge's widget, which egui holds for as long as the drag lasts.
    id: Id,
    edge: Edge,
    size: Vec2,
    columns: Vec<ChartColumn>,
    preview: Resize,
}

impl EdgeDrag {
    /// The sizes to draw while the edge is held.
    pub fn preview(&self) -> &Resize {
        &self.preview
    }
}

/// Ends a drag that should be over before the grid is drawn from it.
///
/// Esc gives it up, and the press is spent on that: ask before the cards are drawn, or a chart
/// takes the key first. And a drag egui no longer holds is dropped: its release came while this
/// grid was not on screen (another tab turned to by keyboard), so no edge ever heard it.
pub fn settle(ctx: &egui::Context, drag: &mut Option<EdgeDrag>) {
    let Some(held) = drag else {
        return;
    };
    let id = held.id;
    if crate::ui::kit::focus::take_escape(ctx) {
        *drag = None;
        ctx.stop_dragging();
    } else if !ctx.is_being_dragged(id) && ctx.drag_stopped_id() != Some(id) {
        *drag = None;
    }
}

/// Lets the pointer take the edges of `columns` laid out in `area`; call after the cards, so an
/// edge wins over the plot under it. Returns the sizes to keep, once.
///
/// `enabled` is off while something else owns the pointer over the charts (a card being dragged,
/// a pick of bars, Select portion): then there are no edges at all.
pub fn show(
    ui: &Ui,
    area: Rect,
    columns: &[ChartColumn],
    drag: &mut Option<EdgeDrag>,
    enabled: bool,
) -> Option<Resize> {
    // Charts added or removed, or a window resized, leave a drag's start saying nothing.
    let axes = super::Axes::for_groups(columns);
    let area = axes.rect(area);
    if !enabled
        || drag
            .as_ref()
            .is_some_and(|held| held.columns != columns || held.size != area.size())
    {
        *drag = None;
    }
    if !enabled {
        return None;
    }
    let mut shown = columns.to_vec();
    if let Some(held) = drag {
        held.preview.apply(&mut shown);
    }
    let widths = grid::spans(area.width(), &grid::column_shares(&shown));
    let mut kept = None;
    // The cards' edges first: where one meets a column's edge, the column's wins.
    for (column, (from, to)) in shown.iter().zip(&widths) {
        let heights = grid::spans(area.height(), &column.row_shares());
        for (index, (_, bottom)) in heights.iter().enumerate().take(heights.len() - 1) {
            let y = area.top() + bottom;
            let line = Rect::from_x_y_ranges(area.left() + from..=area.left() + to, y..=y);
            let edge = Edge {
                column: Some(column.id),
                index,
            };
            let id = Id::unique(("grid-card-edge", column.chart_ids()[index]));
            let grab = line.expand2(egui::vec2(0.0, GRAB));
            let response = ui.interact(axes.rect(grab), id, Sense::click_and_drag());
            response
                .widget_info(|| WidgetInfo::labeled(Role::Splitter, true, tr!("Resize charts")));
            kept = kept.or(follow(ui, &response, edge, area, columns, drag));
            paint(
                ui,
                &response,
                axes.rect(line),
                if axes.horizontal() {
                    CursorIcon::ResizeColumn
                } else {
                    CursorIcon::ResizeRow
                },
            );
        }
    }
    for (index, (_, to)) in widths
        .iter()
        .enumerate()
        .take(widths.len().saturating_sub(1))
    {
        let x = area.left() + to;
        let line = Rect::from_min_max(pos2(x, area.top()), pos2(x, area.bottom()));
        let edge = Edge {
            column: None,
            index,
        };
        let id = Id::unique(("grid-column-edge", shown[index].id));
        let grab = line.expand2(egui::vec2(GRAB, 0.0));
        let response = ui.interact(axes.rect(grab), id, Sense::click_and_drag());
        response.widget_info(|| WidgetInfo::labeled(Role::Splitter, true, tr!("Resize columns")));
        kept = kept.or(follow(ui, &response, edge, area, columns, drag));
        paint(
            ui,
            &response,
            axes.rect(line),
            if axes.horizontal() {
                CursorIcon::ResizeRow
            } else {
                CursorIcon::ResizeColumn
            },
        );
    }
    kept
}

/// Carries one edge's pointer into `drag`, and returns the sizes once they are meant.
fn follow(
    ui: &Ui,
    response: &Response,
    edge: Edge,
    area: Rect,
    columns: &[ChartColumn],
    drag: &mut Option<EdgeDrag>,
) -> Option<Resize> {
    if response.double_clicked() {
        *drag = None;
        return Some(Resize::reset(columns));
    }
    if response.drag_started() {
        *drag = Some(EdgeDrag {
            id: response.id,
            edge,
            size: area.size(),
            columns: columns.to_vec(),
            preview: Resize {
                column: edge.column,
                shares: edge.shares(columns),
                rows: Vec::new(),
            },
        });
    }
    let held = drag.as_mut().filter(|held| held.edge == edge)?;
    if response.dragged()
        && let Some(origin) = ui.input(|input| input.pointer.press_origin())
        && let Some(now) = response.interact_pointer_pos()
    {
        let axes = super::Axes::for_groups(columns);
        let (now, origin) = (axes.point(now), axes.point(origin));
        let (delta, total, min) = match edge.column {
            Some(_) => (
                now.y - origin.y,
                area.height(),
                if axes.horizontal() {
                    MIN_COLUMN_WIDTH
                } else {
                    MIN_ROW_HEIGHT
                },
            ),
            None => (
                now.x - origin.x,
                area.width(),
                if axes.horizontal() {
                    MIN_ROW_HEIGHT
                } else {
                    MIN_COLUMN_WIDTH
                },
            ),
        };
        let shares = grid::drag_edge(&edge.shares(columns), edge.index, delta, total, min);
        let rows = if ui.input(|i| i.modifiers.shift) {
            aligned_edges(columns, edge, delta, total, min)
        } else {
            Vec::new()
        };
        if shares != held.preview.shares || rows != held.preview.rows {
            held.preview.rows = rows;
            held.preview.shares = shares;
            ui.ctx().request_repaint();
        }
    }
    if !response.drag_stopped() {
        return None;
    }
    let held = drag.take()?;
    ui.ctx().request_repaint();
    (held.preview.shares != edge.shares(columns) || !held.preview.rows.is_empty())
        .then_some(held.preview)
}

/// An edge shows itself only under the pointer: at rest the seam between the cards is all there is.
fn paint(ui: &Ui, response: &Response, line: Rect, cursor: CursorIcon) {
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(cursor);
        let line = line.expand(0.5);
        ui.painter().rect_filled(line, 0.0, theme::text_tertiary());
    }
}

/// Shift moves all boundaries on the same line, even across columns with different
/// numbers of panels. Each column retains its unrelated splits and minimum heights.
fn aligned_edges(
    columns: &[ChartColumn],
    edge: Edge,
    delta: f32,
    total: f32,
    min: f32,
) -> Vec<(u64, Vec<u32>)> {
    let Some(id) = edge.column else {
        return Vec::new();
    };
    let Some(&(_, start)) = grid::spans(total, &edge.shares(columns)).get(edge.index) else {
        return Vec::new();
    };
    columns
        .iter()
        .filter(|c| c.id != id)
        .filter_map(|c| {
            let shares = c.row_shares();
            let index = grid::spans(total, &shares)
                .iter()
                .take(shares.len().saturating_sub(1))
                .position(|(_, y)| (start - y).abs() <= 1.0)?;
            let moved = grid::drag_edge(&shares, index, delta, total, min);
            (moved != shares).then_some((c.id, moved))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shift_adjusts_only_aligned_edges_and_reset_keeps_chart_membership() {
        let mut cols = vec![
            ChartColumn::new(1, vec![1, 2]),
            ChartColumn::new(2, vec![3, 4]),
            ChartColumn::new(3, vec![5, 6, 7]),
        ];
        let original = cols.clone();
        let edge = Edge {
            column: Some(1),
            index: 0,
        };
        let rows = aligned_edges(&cols, edge, 65., 800., MIN_ROW_HEIGHT);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, 2);
        let changed = grid::drag_edge(&edge.shares(&cols), 0, 65., 800., MIN_ROW_HEIGHT);
        Resize {
            column: Some(1),
            shares: changed,
            rows,
        }
        .apply(&mut cols);
        assert_ne!(cols[1], original[1]);
        assert_eq!(cols[0].row_shares(), cols[1].row_shares());
        assert_eq!(cols[2], original[2]);
        grid::set_widths(&mut cols, &[3, 2, 1]);
        Resize::reset(&cols).apply(&mut cols);
        assert_eq!(cols, original);
    }
}
