//! The header and rows consume one layout. Dragging a divider changes one preference.
//! Hiding a low-priority column for lack of space never changes a preference.
use super::appearance::{Column, Field, ListStyle};
use super::style::{LEADING_INSET, TRAILING_INSET};
use crate::model::watchlist::WatchlistColumn as Basic;
use eframe::egui::Rect;

pub(super) const GAP: f32 = 6.0;

#[derive(Clone, Copy)]
pub(super) struct Cell {
    pub column: Column,
    start: f32,
    pub width: f32,
}

impl Cell {
    pub fn rect(&self, mut row: Rect) -> Rect {
        row.min.x += self.start;
        row.max.x = row.left() + self.width;
        row
    }
}

pub(super) struct Grid {
    pub cells: Vec<Cell>,
    pub symbol_width: f32,
}

impl Grid {
    /// Width after the scroll bar. The symbol is compulsory, even when a saved
    /// manual width exceeds the new screen. Spend spare width on automatic columns
    /// up to their preferred widths, then the name.
    pub fn new(list: &ListStyle, width: f32) -> Self {
        let available = (width - LEADING_INSET - TRAILING_INSET).max(0.0);
        let symbol = if list.symbol_width != 0 {
            f32::from(list.symbol_width)
        } else {
            // Extra names and marks use spare space. Keep the highest
            // priority figure beside the lead when both will fit.
            let identity = list.identity;
            let lead = identity.slot() + 52.;
            let preferred = if identity.subtitle || identity.both {
                identity.slot() + 7. * f32::from(identity.font_size)
            } else if identity.earnings || identity.dividend {
                lead + 26.
            } else {
                lead
            };
            let figure = list
                .columns
                .iter()
                .filter(|c| c.visible)
                .min_by_key(|c| c.priority)
                .map_or(0., |c| limits(*c).0 + GAP);
            preferred.min((available - figure).max(lead))
        };
        let mut remaining = available - symbol.min(available);
        let mut cells = Vec::new();
        for &column in list.columns.iter().filter(|c| c.visible) {
            let width = limits(column).0;
            remaining -= width + GAP;
            cells.push(Cell {
                column,
                start: 0.0,
                width,
            });
        }
        while remaining < 0.0 {
            let Some((i, _)) = cells
                .iter()
                .enumerate()
                .max_by_key(|(_, c)| c.column.priority)
            else {
                break;
            };
            remaining += cells.remove(i).width + GAP;
        }
        let desired: f32 = cells.iter().map(|c| limits(c.column).1 - c.width).sum();
        let ratio = if desired > 0.0 {
            (remaining / desired).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let mut x = available + LEADING_INSET;
        for cell in cells.iter_mut().rev() {
            cell.width += ((limits(cell.column).1 - cell.width) * ratio).floor();
            x -= cell.width;
            cell.start = x;
            x -= GAP;
        }
        Self {
            cells,
            symbol_width: (x - LEADING_INSET).max(0.0),
        }
    }

    pub fn symbol(&self, mut row: Rect) -> Rect {
        row.min.x += LEADING_INSET;
        row.max.x = row.left() + self.symbol_width;
        row
    }

    pub fn contains(&self, field: Field) -> bool {
        self.cells.iter().any(|c| c.column.field == field)
    }
}

fn limits(column: Column) -> (f32, f32) {
    if column.width != 0 {
        let w = f32::from(column.width);
        return (w, w);
    }
    match column.field {
        Field::Trend => (32.0, 54.0),
        Field::Basic(Basic::Last) => (50.0, 74.0),
        Field::Basic(Basic::Volume) | Field::Alerts => (42.0, 54.0),
        Field::Basic(Basic::Status | Basic::Exchange) | Field::Note => (70.0, 112.0),
        Field::Basic(Basic::Change) => (40.0, 58.0),
        Field::Basic(Basic::ChangePercent | Basic::ExtendedHours) => (49.0, 60.0),
        Field::Earnings | Field::ExDate => (80.0, 102.0),
        _ => (58.0, 82.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::watchlist::appearance::Density;

    #[test]
    fn narrowing_honours_priority_and_never_forgets_the_users_choice() {
        let mut list = ListStyle::preset(Density::Compact);
        let last = Field::Basic(Basic::Last);
        let change = Field::Basic(Basic::ChangePercent);
        for c in &mut list.columns {
            if c.field == last {
                c.priority = 90;
            }
        }
        let visible = |width| {
            Grid::new(&list, width)
                .cells
                .into_iter()
                .map(|c| c.column.field)
                .collect::<Vec<_>>()
        };
        assert_eq!(visible(500.0), vec![Field::Trend, last, change]);
        assert_eq!(visible(190.0), vec![Field::Trend, change]);
        assert_eq!(visible(160.0), vec![change]);
        assert!(visible(90.0).is_empty());
        assert_eq!(visible(500.0), vec![Field::Trend, last, change]);

        // Two labels still share a single symbol column. Asking to see a
        // name next to the ticker must not evict the last visible price.
        let mut slim = ListStyle::preset(Density::Slim);
        slim.identity.both = true;
        slim.identity.logo = false;
        assert!(Grid::new(&slim, 170.).contains(last));
    }
}
