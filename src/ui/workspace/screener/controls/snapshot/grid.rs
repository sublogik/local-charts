//! Only visible rows and columns draw. The symbol stays fixed while scrolling.
use super::*;

pub(super) struct Rows<'a> {
    pub shown: &'a [usize],
    pub current: &'a mut Option<usize>,
    /// One click on a row opens its chart; otherwise it only selects the row.
    pub click_opens: bool,
    /// The arrow keys open each row they reach.
    pub follow: bool,
    pub keys: bool,
}

/// The height of a row.
const ROW: f32 = 34.;

impl Rows<'_> {
    /// Enter opens the current row, unless the search has put it out of the list, and the arrow keys
    /// move it: where they moved it to is the second answer.
    fn keys(&mut self, ui: &Ui, table: &Table) -> (Option<Action>, Option<usize>) {
        use kit::row_keys::Intent;
        if !self.keys || !kit::focus::chords_reach(ui) || kit::focus::any_menu_open(ui.ctx()) {
            return (None, None);
        }
        let at = self
            .current
            .and_then(|current| self.shown.iter().position(|row| *row == current));
        if at.is_some() && ui.input_mut(|i| crate::ui::shortcut::OPEN_ROW.consume_once(i)) {
            let ticker = self.current.and_then(|row| table.chart_ticker(row));
            return (ticker.map(Action::Chart), None);
        }
        // One row at a time: neither a range nor all of them can be selected here.
        let Some(Intent::Move { down, .. }) = Intent::take(ui, false, false) else {
            return (None, None);
        };
        let Some(last) = self.shown.len().checked_sub(1) else {
            return (None, None);
        };
        let to = match at {
            Some(at) if down => (at + 1).min(last),
            Some(at) => at.saturating_sub(1),
            None if down => 0,
            None => last,
        };
        let row = self.shown[to];
        *self.current = Some(row);
        let ticker = table
            .chart_ticker(row)
            .filter(|_| self.follow && at != Some(to));
        (ticker.map(Action::Browse), Some(to))
    }
}

pub(super) fn show(
    ui: &mut Ui,
    table: &Table,
    mut rows: Rows,
    order: &mut (usize, bool),
    source: DataSource,
) -> Option<Action> {
    let (mut result, scroll_to) = rows.keys(ui, table);
    let Rows {
        shown: rows,
        current,
        click_opens,
        ..
    } = rows;
    let columns = &table.columns;
    let frozen = if ui.available_width() < 420. {
        104.
    } else {
        148.
    };
    let left = ui.cursor().left();
    let mut next = 0.;
    let sizes: Vec<_> = columns
        .iter()
        .enumerate()
        .map(|(i, col)| {
            let width = if i == 0 {
                frozen
            } else {
                (col.name.chars().count() as f32 * 7. + 42.)
                    .clamp(if col.kind == Kind::Text { 184. } else { 116. }, 264.)
            };
            next += width;
            (next - width, width)
        })
        .collect();
    let width = ui.available_width().max(next);
    let fg = theme::text_primary();
    let gray = theme::text_secondary();
    let line = Stroke::new(1., theme::ink(22));
    egui::ScrollArea::horizontal()
        .id_salt("csv-x")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_min_width(width);
            let head = strip(ui, 36.);
            let pin = head.left().max(left);
            let visible = sizes
                .iter()
                .enumerate()
                .filter_map(|(i, &(offset, w))| {
                    let x = if i == 0 { pin } else { head.left() + offset };
                    let r = at(x, head.center().y, w, head.height());
                    let min = if i == 0 { pin } else { pin + frozen };
                    let clip = r.with_min_x(min.max(x));
                    if !clip.is_positive() || !ui.is_rect_visible(clip) {
                        return None;
                    }
                    Some((i, r, clip))
                })
                .collect::<Vec<_>>();
            ui.painter().rect_filled(head, 0., theme::ink(7));
            let prior = ui.clip_rect();
            for &(i, r, clip) in &visible {
                let col = &columns[i];
                let label = &col.name;
                let resp = hit(ui, clip, ("order", i), label).on_hover_text(label);
                if resp.clicked() {
                    *order = (
                        i,
                        if order.0 == i {
                            !order.1
                        } else {
                            col.kind == Kind::Number
                        },
                    )
                }
                let selected = order.0 == i;
                let ink = if selected || resp.hovered() { fg } else { gray };
                ui.set_clip_rect(prior.intersect(clip));
                let mut area = r.shrink2(vec2(13., 0.));
                if selected {
                    icon(
                        ui,
                        r.right() - 13.,
                        r.center().y,
                        12.,
                        if order.1 {
                            Icon::ArrowDown
                        } else {
                            Icon::ArrowUp
                        },
                        ink,
                    );
                    area = area.with_max_x(area.right() - 12.);
                }
                ma::label(
                    ui,
                    area,
                    label,
                    col.kind == Kind::Number,
                    ink,
                    12.,
                    kit::MEDIUM,
                );
                ui.set_clip_rect(prior);
            }
            rule(ui, head);
            if rows.is_empty() {
                let row = strip(ui, 60.);
                ma::label(
                    ui,
                    row.with_min_x(pin + 16.),
                    tr!("No matches"),
                    false,
                    gray,
                    13.,
                    kit::MEDIUM,
                );
                return;
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .id_salt("csv-y")
                .show_rows(ui, ROW, rows.len(), |ui, range| {
                    let old = ui.clip_rect();
                    if let Some(index) = scroll_to {
                        let top = ui.cursor().top() + (index as f32 - range.start as f32) * ROW;
                        let to = Rect::from_min_size(pos2(pin, top), vec2(frozen, ROW));
                        ui.scroll_to_rect(to, None);
                    }
                    for slot in range {
                        let row = rows[slot];
                        let rect = strip(ui, ROW);
                        let hovered = ui.rect_contains_pointer(rect);
                        let ticker = table.chart_ticker(row);
                        let name = ticker.as_deref().unwrap_or_else(|| columns[0].get(row));
                        let resp = hit(ui, rect, ("row", row), name);
                        if resp.clicked() {
                            // A second click on the same row: the table can be sorted in between.
                            let again = current.replace(row) == Some(row) && resp.double_clicked();
                            if (click_opens || again)
                                && let Some(ticker) = &ticker
                            {
                                result = Some(Action::Chart(ticker.clone()));
                            }
                        }
                        let selected = *current == Some(row);
                        if hovered || selected {
                            let shade = theme::ink(if selected { 27 } else { 11 });
                            ui.painter().rect_filled(rect, 0., shade);
                        }
                        for &(i, r, clip) in &visible {
                            let cell = rect.with_min_x(r.left()).with_max_x(r.right());
                            let cropped = rect.with_min_x(clip.left()).with_max_x(clip.right());
                            let col = &columns[i];
                            let value = col.get(row);
                            let signed = col.kind == Kind::Number
                                && (value.starts_with(['-', '+', '−', '('])
                                    || value.ends_with('%'));
                            let mut ink = if value.is_empty() {
                                gray
                            } else if signed {
                                ma::ink(col.number(row).unwrap_or_default())
                            } else {
                                fg
                            };
                            if hovered && ui.rect_contains_pointer(cropped) {
                                if i == 0 {
                                    let hint = match &ticker {
                                        Some(ticker) => {
                                            ink = fg;
                                            format!(
                                                "{}  ·  {}  ·  {}",
                                                tr!("Chart"),
                                                source.display_name(),
                                                ticker
                                            )
                                        }
                                        None => tr!("Unavailable").to_owned(),
                                    };
                                    ui.interact(
                                        cropped,
                                        ui.scope_id().with(("ticker", row)),
                                        Sense::hover(),
                                    )
                                    .on_hover_text(hint);
                                } else if !value.is_empty() {
                                    ui.interact(
                                        cropped,
                                        ui.scope_id().with(("cell", i, row)),
                                        Sense::hover(),
                                    )
                                    .on_hover_text(value);
                                }
                            }
                            ui.set_clip_rect(old.intersect(cropped));
                            ma::label(
                                ui,
                                cell.shrink2(vec2(13., 0.)),
                                if value.is_empty() { "—" } else { value },
                                col.kind == Kind::Number,
                                ink,
                                13.,
                                if i == 0 { kit::SEMIBOLD } else { kit::REGULAR },
                            );
                            ui.set_clip_rect(old);
                        }
                        ui.painter().hline(rect.x_range(), rect.bottom(), line);
                        ui.painter().vline(pin + frozen, rect.y_range(), line);
                    }
                });
        });
    result
}
