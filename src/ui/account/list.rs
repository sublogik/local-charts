//! The table of the account pages: columns to choose from, sorted by a click, rows that open, and
//! only the rows in view laid out. A list narrower than its columns scrolls sideways.

use super::{Look, Room};
use crate::i18n::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, REGULAR, SEMIBOLD, Tone, size};
use crate::ui::portfolio::grid::{self, CELL_PAD, Col, Navigation, ROW_INSET, TableSpec};
use crate::ui::theme;
use eframe::egui::{self, Color32, Rect, Ui, Vec2, pos2, vec2};

pub const ROW: f32 = 32.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    /// Its name in the settings and in the sort, never shown.
    pub slug: &'static str,
    pub title: &'static str,
    min: f32,
    share: f32,
    right: bool,
    sortable: bool,
}

impl Column {
    pub const fn new(slug: &'static str, title: &'static str, min: f32) -> Self {
        Self {
            slug,
            title,
            min,
            share: min,
            right: false,
            sortable: true,
        }
    }

    pub const fn figure(slug: &'static str, title: &'static str, min: f32) -> Self {
        Self {
            right: true,
            ..Self::new(slug, title, min)
        }
    }

    /// Takes more of the width that is left than its size alone gives it.
    pub const fn growing(mut self, by: f32) -> Self {
        self.share = self.min * by;
        self
    }

    pub const fn unsortable(mut self) -> Self {
        self.sortable = false;
        self
    }
}

#[derive(Clone, Debug, Default)]
pub struct Cell {
    pub text: String,
    /// `None` is the text's usual colour.
    pub ink: Option<Color32>,
    /// Small words after the text: where an order came from, that a price is late.
    pub tags: Vec<String>,
    pub status: Option<(String, Tone)>,
    pub hover: Option<String>,
}

impl Cell {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    pub fn quiet(text: impl Into<String>) -> Self {
        Self::new(text).ink(theme::text_secondary())
    }

    pub fn ink(mut self, ink: Color32) -> Self {
        self.ink = Some(ink);
        self
    }

    pub fn tag(mut self, tag: impl Into<String>) -> Self {
        self.tags.push(tag.into());
        self
    }

    pub fn hover(mut self, hover: impl Into<String>) -> Self {
        self.hover = Some(hover.into());
        self
    }

    /// As it is copied.
    fn plain(&self) -> String {
        let mut parts: Vec<&str> = vec![&self.text];
        parts.extend(self.tags.iter().map(String::as_str));
        parts.extend(self.status.iter().map(|(status, _)| status.as_str()));
        parts.retain(|part| !part.is_empty());
        parts.join(" ")
    }
}

/// How a row starts.
#[derive(Clone, Debug, Default)]
pub struct Lead {
    pub indent: usize,
    /// Whether what is under it is shown; `None` for a row that has nothing under it.
    pub open: Option<bool>,
}

pub enum RowLook {
    Cells(Lead),
    /// A line across the table over the rows that belong to it.
    Heading {
        open: bool,
        title: String,
        notes: Vec<Cell>,
    },
}

#[derive(Default)]
pub struct ListState {
    pub sort: Option<(&'static str, bool)>,
    pub selected: Option<String>,
    navigation: Navigation,
}

#[derive(Debug, Default, PartialEq)]
pub struct ListOutput {
    /// A row that opens was clicked, or its key was pressed.
    pub toggled: Option<usize>,
    /// Return, a double click or the menu asks for this row's chart.
    pub chart: Option<usize>,
    pub sorted: bool,
}

/// What the list asks about each row in view.
pub trait Rows {
    fn count(&self) -> usize;
    fn key(&self, row: usize) -> String;
    fn look(&self, _row: usize) -> RowLook {
        RowLook::Cells(Lead::default())
    }
    fn cell(&mut self, row: usize, column: &'static str) -> Cell;
    /// Whether the app can chart what the row is of.
    fn has_chart(&self, row: usize) -> bool;
}

/// Compact lists omit the account column. Keep the owner under the instrument when
/// the scope in the bar no longer tells whose row this is.
fn inline_account(page: &Look) -> bool {
    page.room == Room::Small && page.accounts.len() > 1
}

/// Draws the list over all the room the page has.
pub fn show(
    ui: &mut Ui,
    id: &'static str,
    columns: &[Column],
    state: &mut ListState,
    rows: &mut dyn Rows,
    page: &Look,
) -> ListOutput {
    let (area, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
    let mut output = ListOutput::default();
    let cols: Vec<Col> = columns
        .iter()
        .map(|column| {
            // A title is never cut, in no language, and keeps room for its arrow.
            let title = kit::galley(
                ui,
                column.title,
                size::SUBHEADLINE,
                SEMIBOLD,
                Color32::PLACEHOLDER,
                f32::INFINITY,
            );
            let min = column.min.max(title.size().x + 2.0 * CELL_PAD + 14.0);
            let col = Col::new(min, column.share.max(min), column.right);
            if column.sortable {
                col
            } else {
                col.unsortable()
            }
        })
        .collect();
    let headers: Vec<String> = columns.iter().map(|c| c.title.to_owned()).collect();
    let narrowest: f32 = cols.iter().map(|col| col.min).sum::<f32>() + 2.0 * ROW_INSET;
    let width = area.width().max(narrowest);
    let count = rows.count();
    let selected = state
        .selected
        .as_ref()
        .and_then(|wanted| (0..count).find(|row| rows.key(*row) == *wanted));
    let sorted = state.sort.and_then(|(slug, ascending)| {
        Some((columns.iter().position(|c| c.slug == slug)?, ascending))
    });
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
    child.spacing_mut().item_spacing = Vec2::ZERO;
    let table = egui::ScrollArea::horizontal()
        .id_salt((id, "sideways"))
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            let (outer, _) =
                ui.allocate_exact_size(vec2(width, area.height()), egui::Sense::hover());
            let spec = TableSpec {
                id,
                columns: &cols,
                headers: &headers,
                row_height: if inline_account(page) { 40.0 } else { ROW },
                count,
                sorted,
                selected,
                has_footer: false,
            };
            grid::show_table(ui, outer, &spec, &mut state.navigation, |ui, context| {
                paint_row(ui, columns, &cols, rows, context, page, &mut output);
            })
        })
        .inner;
    if let Some(column) = table.header_clicked {
        let slug = columns[column].slug;
        // Names start at A, figures at the largest, and a third click ends the order.
        let first = !columns[column].right;
        state.sort = match state.sort {
            Some((held, way)) if held == slug && way == first => Some((slug, !first)),
            Some((held, _)) if held == slug => None,
            _ => Some((slug, first)),
        };
        output.sorted = true;
    }
    if let Some(row) = table.row_clicked.or(table.moved_to) {
        state.selected = Some(rows.key(row));
    }
    if table.activated {
        output.chart = selected.filter(|row| rows.has_chart(*row));
    }
    if state.navigation.focused
        && ui.memory(|memory| memory.focused().is_none())
        && let Some(row) = selected
        && let Some(open) = open_of(&rows.look(row))
    {
        let pressed = ui.input_mut(|input| {
            input.consume_key(egui::Modifiers::NONE, egui::Key::Space)
                || input.consume_key(
                    egui::Modifiers::NONE,
                    if open {
                        egui::Key::ArrowLeft
                    } else {
                        egui::Key::ArrowRight
                    },
                )
        });
        if pressed {
            output.toggled = Some(row);
        }
    }
    output
}

const fn open_of(look: &RowLook) -> Option<bool> {
    match look {
        RowLook::Cells(lead) => lead.open,
        RowLook::Heading { open, .. } => Some(*open),
    }
}

fn paint_row(
    ui: &mut Ui,
    columns: &[Column],
    cols: &[Col],
    rows: &mut dyn Rows,
    context: &grid::RowContext,
    page: &Look,
    output: &mut ListOutput,
) {
    let row = context.index;
    let look = rows.look(row);
    let opens = open_of(&look);
    if opens.is_some() && context.response.clicked() {
        output.toggled = Some(row);
    }
    let lead = match look {
        RowLook::Heading { open, title, notes } => {
            return heading(ui, context.cells, open, &title, &notes);
        }
        RowLook::Cells(lead) => lead,
    };
    let cells: Vec<Cell> = columns.iter().map(|c| rows.cell(row, c.slug)).collect();
    // Use the same masked cell as the full table, including for trade summaries and combo legs.
    let account = inline_account(page).then(|| rows.cell(row, "account"));
    for (at, cell) in cells.iter().enumerate() {
        let mut rect = context.cells[at];
        if at == 0 {
            rect.min.x += lead.indent as f32 * 14.0;
            if let Some(open) = lead.open {
                chevron(ui, pos2(rect.left() + 9.0, rect.center().y), open);
                rect.min.x += 10.0;
            }
        }
        let mut main = rect;
        if columns[at].slug == "instrument"
            && let Some(owner) = &account
        {
            let split = rect.center().y + 1.0;
            main.max.y = split;
            grid::cell_text(
                ui,
                rect.with_min_y(split),
                &cols[at],
                &owner.text,
                size::SUBHEADLINE,
                REGULAR,
                theme::text_secondary(),
            );
        }
        paint_cell(ui, main, &cols[at], cell);
        if let Some(hover) = &cell.hover
            && ui.rect_contains_pointer(rect)
        {
            context.response.clone().on_hover_text(hover);
        }
    }
    let copies = !page.mask.0;
    let charts = rows.has_chart(row);
    if charts && opens.is_none() && context.response.double_clicked() {
        output.chart = Some(row);
    }
    let (chart, copy) = (tr!("Open chart"), tr!("Copy row"));
    let mut labels: Vec<(&str, Option<&str>)> = Vec::new();
    if charts {
        labels.push((chart, None));
    }
    if copies {
        labels.push((copy, None));
    }
    if labels.is_empty() {
        return;
    }
    kit::fitted_context_menu(ui, context.response, &labels, |ui| {
        if charts && kit::menu_item(ui, Icon::ChartLine, chart, true, false) {
            output.chart = Some(row);
            ui.close();
        }
        if copies && kit::menu_item(ui, Icon::CopyDoc, copy, true, false) {
            let text: Vec<String> = cells
                .iter()
                .chain(account.iter())
                .map(Cell::plain)
                .collect();
            ui.ctx().copy_text(text.join("\t"));
            ui.close();
        }
    });
}

fn chevron(ui: &Ui, center: egui::Pos2, open: bool) {
    icons::paint(
        ui.painter(),
        Rect::from_center_size(center, Vec2::splat(9.0)),
        if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        theme::text_secondary(),
    );
}

fn heading(ui: &Ui, cells: &[Rect], open: bool, title: &str, notes: &[Cell]) {
    let (Some(first), Some(last)) = (cells.first(), cells.last()) else {
        return;
    };
    let y = first.center().y;
    ui.painter()
        .rect_filled(first.union(*last), 7.0, theme::ink(10));
    chevron(ui, pos2(first.left() + 9.0, y), open);
    // At the edge of what is seen, not of a list that scrolls sideways.
    let seen = ui.clip_rect();
    let mut right = last.right().min(seen.right()) - CELL_PAD;
    let left = first.left() + 20.0;
    for note in notes.iter().rev() {
        let ink = note.ink.unwrap_or(theme::text_secondary());
        let galley = kit::galley(ui, &note.text, size::CALLOUT, REGULAR, ink, f32::INFINITY);
        if right - galley.size().x < left + 90.0 {
            break;
        }
        right -= galley.size().x;
        let at = pos2(right, y - galley.size().y / 2.0);
        ui.painter().galley(at, galley, ink);
        right -= 16.0;
    }
    let ink = theme::text_primary();
    let galley = kit::galley(ui, title, size::CALLOUT, SEMIBOLD, ink, right - left);
    ui.painter()
        .galley(pos2(left, y - galley.size().y / 2.0), galley, ink);
}

fn paint_cell(ui: &Ui, rect: Rect, col: &Col, cell: &Cell) {
    if let Some((label, tone)) = &cell.status {
        let badge = kit::status_badge_size(ui, label);
        let left = rect.left() + CELL_PAD;
        kit::paint_status_badge(ui, left + badge.x, rect.center().y, label, *tone);
        return;
    }
    let ink = cell.ink.unwrap_or(theme::text_primary());
    let mut room = rect;
    // The tags keep their room and the name is cut: a name says enough in its first letters. Where
    // not even those would be left, the last tags go.
    let mut tags: Vec<_> = cell
        .tags
        .iter()
        .map(|tag| {
            let quiet = theme::text_secondary();
            kit::galley(ui, tag, size::CAPTION, REGULAR, quiet, f32::INFINITY)
        })
        .collect();
    let widths = |tags: &[std::sync::Arc<egui::Galley>]| -> f32 {
        tags.iter().map(|tag| tag.size().x + 14.0).sum()
    };
    while !tags.is_empty() && !cell.text.is_empty() && rect.width() - widths(&tags) < 44.0 {
        tags.pop();
    }
    let taken = widths(&tags);
    if !col.right {
        room.max.x -= taken;
    }
    let drawn = grid::cell_text(ui, room, col, &cell.text, size::CALLOUT, REGULAR, ink);
    let mut x = if col.right {
        drawn.left() - taken
    } else {
        drawn.right() + 6.0
    };
    for tag in tags {
        let plate = Rect::from_min_size(
            pos2(x, rect.center().y - tag.size().y / 2.0 - 1.5),
            tag.size() + vec2(8.0, 3.0),
        );
        ui.painter().rect_filled(plate, 4.0, theme::ink(16));
        ui.painter()
            .galley(plate.min + vec2(4.0, 1.5), tag, theme::text_secondary());
        x = plate.right() + 6.0;
    }
}

/// What a column is sorted by. What is not known always comes last.
#[derive(Clone, Debug, PartialEq)]
pub enum Rank {
    Figure(Option<f64>),
    Word(String),
}

impl Rank {
    pub fn compare(&self, other: &Self, ascending: bool) -> std::cmp::Ordering {
        use std::cmp::Ordering::{Equal, Greater, Less};
        let way = |order: std::cmp::Ordering| if ascending { order } else { order.reverse() };
        match (self, other) {
            (Self::Figure(a), Self::Figure(b)) => match (a, b) {
                (Some(a), Some(b)) => way(a.total_cmp(b)),
                (Some(_), None) => Less,
                (None, Some(_)) => Greater,
                (None, None) => Equal,
            },
            (Self::Word(a), Self::Word(b)) => match (a.is_empty(), b.is_empty()) {
                (false, true) => Less,
                (true, false) => Greater,
                _ => way(a.to_lowercase().cmp(&b.to_lowercase())),
            },
            _ => Equal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    #[test]
    fn what_is_not_known_comes_last_either_way() {
        for ascending in [true, false] {
            let none = Rank::Figure(None);
            assert_eq!(
                none.compare(&Rank::Figure(Some(0.0)), ascending),
                Ordering::Greater
            );
            assert_eq!(
                Rank::Word(String::new()).compare(&Rank::Word("a".into()), ascending),
                Ordering::Greater
            );
        }
        let (one, two) = (Rank::Figure(Some(1.0)), Rank::Figure(Some(2.0)));
        assert_eq!(one.compare(&two, true), Ordering::Less);
        assert_eq!(one.compare(&two, false), Ordering::Greater);
    }
}
