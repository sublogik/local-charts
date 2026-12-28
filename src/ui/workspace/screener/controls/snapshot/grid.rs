//! Only visible rows and columns draw. The symbol stays fixed while scrolling.
use super::*;

pub(super) struct Rows<'a> {
    pub shown: &'a [usize],
    pub current: &'a mut Option<usize>,
    /// One click on a symbol opens its chart; otherwise it only selects the row.
    pub click_opens: bool,
    pub keys: bool,
}

impl Rows<'_> {
    /// The row Enter was pressed on, unless the search has put it out of the list.
    fn opened(&self, ui: &Ui, table: &Table) -> Option<String> {
        let row = self.current.filter(|row| self.shown.contains(row))?;
        if !self.keys || !kit::focus::chords_reach(ui) || kit::focus::any_menu_open(ui.ctx()) {
            return None;
        }
        ui.input_mut(|i| crate::ui::shortcut::OPEN_ROW.consume_once(i))
            .then(|| table.chart_ticker(row))?
    }
}

pub(super) fn show(
    ui: &mut Ui,
    table: &Table,
    rows: Rows,
    order: &mut (usize, bool),
    source: DataSource,
) -> Option<String> {
    let mut result = rows.opened(ui, table);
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
                .show_rows(ui, 34., rows.len(), |ui, range| {
                    let old = ui.clip_rect();
                    for slot in range {
                        let row = rows[slot];
                        let rect = strip(ui, 34.);
                        let hovered = ui.rect_contains_pointer(rect);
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
                                    if let Some(ticker) = table.chart_ticker(row) {
                                        let resp = hit(ui, cropped, ("ticker", row), value)
                                            .on_hover_text(format!(
                                                "{}  ·  {}  ·  {}",
                                                tr!("Chart"),
                                                source.display_name(),
                                                ticker
                                            ));
                                        if resp.clicked() {
                                            *current = Some(row);
                                            if click_opens || resp.double_clicked() {
                                                result = Some(ticker);
                                            }
                                        }
                                        ink = fg;
                                    } else {
                                        ui.interact(
                                            cropped,
                                            ui.scope_id().with(("unsupported", row)),
                                            Sense::hover(),
                                        )
                                        .on_hover_text(tr!("Unavailable"));
                                    }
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
