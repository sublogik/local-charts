//! The same page, with a file-defined field catalog. A draft never changes
//! the rows until Apply, and only an explicit ticker selection opens a chart.
use super::criteria::editor::{caption_line, input, menu};
use super::*;
use crate::model::screener::snapshot::{Filter, Kind, Table};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
mod grid;

pub(in crate::ui::workspace::screener) struct Browser {
    table: Table,
    search: String,
    query: String,
    filters: BTreeMap<usize, Filter>,
    draft: Option<Filter>,
    hidden: bool,
    active_only: bool,
    order: (usize, bool),
    rows: Vec<usize>,
    /// The row Enter opens.
    current: Option<usize>,
    copied: Option<Instant>,
}
fn ops(kind: Kind) -> Vec<&'static str> {
    if kind == Kind::Text {
        vec![
            tr!("Contains"),
            tr!("Equals"),
            tr!("Excludes"),
            tr!("Is not"),
        ]
    } else {
        vec![
            tr!("At least"),
            tr!("Above"),
            tr!("At most"),
            tr!("Below"),
            tr!("Between"),
            tr!("Equals"),
        ]
    }
}
fn child(ui: &mut Ui, rect: Rect) -> Ui {
    let mut content = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    content.set_clip_rect(ui.clip_rect().intersect(rect));
    content
}
fn small_button(ui: &Ui, area: Rect, id: &str, title: &str, what: Icon) -> bool {
    let response = hit(ui, area, id, title).on_hover_text(title);
    hover(ui, &response);
    icon(
        ui,
        area.center().x,
        area.center().y,
        16.,
        what,
        theme::text_secondary(),
    );
    response.clicked()
}
impl Browser {
    pub(in crate::ui::workspace::screener) fn new(table: Table) -> Self {
        let rows = table.matching(&BTreeMap::new(), 0, false, "");
        Self {
            table,
            search: String::new(),
            query: String::new(),
            filters: BTreeMap::new(),
            draft: None,
            hidden: false,
            active_only: false,
            order: (0, false),
            rows,
            current: None,
            copied: None,
        }
    }
    fn refresh(&mut self) {
        self.rows = self
            .table
            .matching(&self.filters, self.order.0, self.order.1, &self.query);
        self.copied = None;
    }
    pub(in crate::ui::workspace::screener) fn show(
        &mut self,
        ui: &mut Ui,
        feed: DataSource,
        data: &Input<'_>,
    ) -> Option<Action> {
        let frame = ui.available_rect_before_wrap();
        ui.painter().rect_filled(frame, 0., theme::background());
        let action = (|| {
            let mut main = frame;
            let compact = frame.width() < 760.;
            if !self.hidden && !(compact && self.draft.is_some()) {
                let rect = if compact {
                    frame
                } else {
                    frame.with_max_x(frame.left() + (frame.width() * 0.18).clamp(232., 284.))
                };
                self.catalog(&mut child(ui, rect));
                main = frame.with_min_x(rect.right());
                if compact {
                    return None;
                }
            }
            if self.draft.is_some() {
                let w = if compact {
                    main.width()
                } else {
                    (main.width() * 0.29).clamp(240., 286.)
                };
                let rect = main.with_max_x(main.left() + w);
                self.editor(&mut child(ui, rect));
                main = main.with_min_x(rect.right());
                if compact {
                    return None;
                }
            }
            let ui = &mut child(ui, main);
            self.results(ui, feed, data)
        })();
        if data.escape {
            if self.draft.take().is_some() {
                return None;
            }
            if !self.hidden && frame.width() < 760. {
                self.hidden = true;
                return None;
            }
            if data.spot.place == Place::Docked {
                return Some(Action::Release);
            }
        }
        action
    }
    fn catalog(&mut self, ui: &mut Ui) {
        let frame = ui.available_rect_before_wrap();
        ui.painter().rect_filled(frame, 0., theme::ink(6));
        ui.painter().vline(
            frame.right(),
            frame.y_range(),
            Stroke::new(1., theme::ink(24)),
        );
        let title = strip(ui, 58.).shrink2(vec2(14., 0.));
        ma::label(
            ui,
            title.with_max_x(title.right() - 32.),
            tr!("Filters"),
            false,
            theme::text_primary(),
            17.,
            kit::SEMIBOLD,
        );
        if small_button(
            ui,
            at(title.right() - 28., title.center().y, 30., 30.),
            "hide",
            tr!("Results"),
            Icon::RectLeft,
        ) {
            self.hidden = true;
            self.draft = None;
        }
        let r = strip(ui, 32.).shrink2(vec2(12., 0.));
        let id = ui.scope_id().with("lookup");
        kit::search_field(
            &mut child(ui, r),
            id,
            &mut self.search,
            tr!("Search filters"),
            r.width(),
        );
        let label = format!("{}   {}", tr!("Active filters"), self.filters.len());
        let row = strip(ui, 34.).shrink2(vec2(12., 1.));
        let toggle = hit(ui, row, "active-only", &label);
        hover(ui, &toggle);
        let color = if self.active_only {
            theme::text_primary()
        } else {
            theme::text_secondary()
        };
        ma::label(
            ui,
            row.shrink2(vec2(5., 0.)),
            &label,
            false,
            color,
            12.,
            kit::MEDIUM,
        );
        icon(
            ui,
            row.right() - 12.,
            row.center().y,
            13.,
            if self.active_only {
                Icon::ChevronRight
            } else {
                Icon::ChevronDown
            },
            color,
        );
        if toggle.clicked() {
            self.active_only = !self.active_only;
        }
        rule(ui, row);
        let query = self.search.trim().to_lowercase();
        egui::ScrollArea::vertical()
            .id_salt("fields")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut count = 0;
                for &i in &self.table.alphabetical {
                    let col = &self.table.columns[i];
                    let applied = self.filters.get(&i);
                    if (self.active_only && applied.is_none())
                        || (!query.is_empty() && !col.name.to_lowercase().contains(&query))
                    {
                        continue;
                    }
                    count += 1;
                    let row =
                        strip(ui, if applied.is_some() { 48. } else { 32. }).shrink2(vec2(9., 1.));
                    if !ui.is_rect_visible(row) {
                        continue;
                    }
                    let response = hit(ui, row, ("field", i), &col.name).on_hover_text(&col.name);
                    let selected = self.draft.as_ref().is_some_and(|d| d.field == i);
                    if selected {
                        ui.painter().rect_filled(row, 5., theme::ink(24));
                    } else {
                        hover(ui, &response);
                    }
                    let area = row.shrink2(vec2(8., 0.));
                    let line = area.with_max_y(area.top() + 29.);
                    let main = if selected || applied.is_some() {
                        theme::text_primary()
                    } else {
                        theme::text_secondary()
                    };
                    ma::label(
                        ui,
                        line.with_max_x(line.right() - 20.),
                        &col.name,
                        false,
                        main,
                        13.,
                        kit::MEDIUM,
                    );
                    icon(
                        ui,
                        line.right() - 6.,
                        line.center().y,
                        12.,
                        if applied.is_some() {
                            Icon::Check
                        } else {
                            Icon::ChevronRight
                        },
                        main,
                    );
                    if let Some(f) = applied {
                        let v = if f.op == 4 {
                            format!("{} … {}", f.first, f.second)
                        } else {
                            format!("{}  {}", ops(col.kind)[f.op], f.first)
                        };
                        ma::label(
                            ui,
                            area.with_min_y(area.top() + 22.),
                            &v,
                            false,
                            theme::text_secondary(),
                            11.5,
                            kit::MEDIUM,
                        );
                    }
                    if response.clicked() {
                        self.draft = Some(applied.cloned().unwrap_or_else(|| Filter::new(i)));
                    }
                }
                if count == 0 {
                    let row = strip(ui, 48.).shrink2(vec2(17., 0.));
                    ma::label(
                        ui,
                        row,
                        tr!("No matches"),
                        false,
                        theme::text_secondary(),
                        13.,
                        kit::REGULAR,
                    );
                }
            });
    }
    fn editor(&mut self, ui: &mut Ui) {
        let Some(d) = self.draft.as_mut() else { return };
        let i = d.field;
        let col = &self.table.columns[i];
        let frame = ui.available_rect_before_wrap();
        ui.painter().rect_filled(frame, 0., theme::ink(11));
        ui.painter().vline(
            frame.right(),
            frame.y_range(),
            Stroke::new(1., theme::ink(24)),
        );
        let inner = frame.shrink2(vec2(16., 14.));
        let mut close = false;
        let mut save = false;
        let mut clear = false;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt(("edit", i))
            .show(&mut child(ui, inner), |ui| {
                ui.add(
                    egui::Label::new(kit::text(
                        &col.name,
                        17.,
                        kit::SEMIBOLD,
                        theme::text_primary(),
                    ))
                    .wrap(),
                );
                ui.add_space(9.);
                caption_line(ui, tr!("Condition"));
                let options = ops(col.kind);
                if let Some(n) = menu(ui, "comparison", &options, d.op) {
                    d.op = n;
                }
                let range = d.op == 4;
                caption_line(ui, if range { tr!("Minimum") } else { tr!("Value") });
                input(ui, "target", &mut d.first);
                if range {
                    caption_line(ui, tr!("Maximum"));
                    input(ui, "limit", &mut d.second);
                }
                kit::field_hint(
                    ui,
                    match col.kind {
                        Kind::Number => "500K   ·   300M   ·   1.5B",
                        Kind::Day => "YYYY-MM-DD",
                        Kind::Text => tr!("Separate alternatives with a vertical bar ( | )."),
                    },
                );
                ui.add_space(18.);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8., 6.);
                    save = kit::sheet_button(ui, tr!("Apply"), true, d.valid(col.kind)).clicked();
                    close = kit::sheet_button(ui, tr!("Cancel"), false, true).clicked();
                });
                if self.filters.contains_key(&i) {
                    ui.add_space(22.);
                    clear = kit::sheet_button(ui, tr!("Remove"), false, true).clicked();
                }
            });
        if save {
            self.filters.insert(i, d.clone());
        }
        if clear {
            self.filters.remove(&i);
        }
        if save || clear || close {
            self.draft = None;
        }
        if save || clear {
            if self.filters.is_empty() {
                self.active_only = false
            }
            self.refresh();
        }
    }
    fn results(&mut self, ui: &mut Ui, feed: DataSource, data: &Input<'_>) -> Option<Action> {
        let spot = &data.spot;
        let fg = theme::text_primary();
        let gray = theme::text_secondary();
        let head = strip(ui, 56.).shrink2(vec2(14., 0.));
        let y = head.center().y;
        let mut x = head.left();
        if self.hidden {
            if small_button(
                ui,
                at(x, y, 32., 30.),
                "show",
                tr!("Filters"),
                Icon::RectLeft,
            ) {
                self.hidden = false;
            }
            x += 40.;
        }
        let (tools, asked) = place::buttons(ui, head, spot, None, None);
        if asked.is_some() {
            return asked;
        }
        let back = tr!("Close file");
        let width = (size(ui, back, 13., kit::MEDIUM) + 22.).min(head.width() * 0.38);
        let area = at(tools - width - 8., y, width, 32.);
        let leave = hit(ui, area, "file", back);
        hover(ui, &leave);
        ma::label(
            ui,
            area.shrink2(vec2(9., 0.)),
            back,
            false,
            gray,
            13.,
            kit::MEDIUM,
        );
        if leave.clicked() {
            return Some(Action::Unload);
        }
        let title = if area.left() - x > 215. {
            format!("CSV   ·   {}", tr!("Screener export"))
        } else {
            "CSV".to_string()
        };
        ma::label(
            ui,
            head.with_min_x(x).with_max_x(area.left() - 5.),
            &title,
            false,
            fg,
            17.,
            kit::SEMIBOLD,
        );
        let row = strip(ui, 43.).shrink2(vec2(15., 6.));
        let field = row.with_max_x(row.left() + (row.width() * 0.55).min(252.));
        let id = ui.scope_id().with("symbol-search");
        let old = self.query.clone();
        kit::search_field(
            &mut child(ui, field),
            id,
            &mut self.query,
            tr!("Symbol"),
            field.width(),
        );
        if old != self.query {
            self.refresh();
        }
        let tally = format!("{} / {}", self.rows.len(), self.table.len());
        ma::label(
            ui,
            row.with_min_x(field.right() + 8.),
            &tally,
            true,
            gray,
            12.,
            kit::MEDIUM,
        );
        let frame = ui.available_rect_before_wrap();
        let foot = frame
            .with_min_y((frame.bottom() - 38.).max(frame.top()))
            .shrink2(vec2(16., 0.));
        let msg = format!("{}   ·   {}", tr!("Chart"), feed.display_name());
        ma::label(
            ui,
            foot.with_max_x(foot.right() - 120.),
            &msg,
            false,
            gray,
            12.,
            kit::MEDIUM,
        );
        if !self.rows.is_empty() {
            let label = if self
                .copied
                .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
            {
                tr!("Copied")
            } else {
                tr!("Copy tickers")
            };
            let r = at(foot.right() - 120., foot.center().y, 120., 30.);
            let copy = hit(ui, r, "copy", label);
            hover(ui, &copy);
            ma::label(ui, r, label, true, gray, 12.5, kit::MEDIUM);
            if copy.clicked() {
                ui.ctx().copy_text(
                    self.rows
                        .iter()
                        .map(|&i| self.table.symbol(i))
                        .collect::<Vec<_>>()
                        .join(", "),
                );
                self.copied = Some(Instant::now());
                ui.ctx().request_repaint_after(Duration::from_secs(2));
            }
        }
        let body = frame.with_max_y(foot.top());
        if body.height() < 34. {
            return None;
        }
        let ui = &mut child(ui, body);
        let old = self.order;
        let rows = grid::Rows {
            shown: &self.rows,
            current: &mut self.current,
            click_opens: spot.click_opens(),
            follow: data.follow,
            keys: !data.quiet,
        };
        let answer = grid::show(ui, &self.table, rows, &mut self.order, feed);
        if old != self.order {
            self.refresh();
        }
        answer
    }
}
