use super::Mode;
use crate::i18n::tr;
use crate::ui::{kit, theme};
use eframe::egui::{self, Align2, Color32, Galley, Rect, Ui, pos2, vec2};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Field {
    Name,
    End,
    Last,
    Change,
    Sides,
    Volume,
    Interest,
    Trend,
    Watch,
    Trade,
}

#[derive(Clone, Copy)]
pub(super) struct Column {
    pub field: Field,
    pub left: f32,
    pub width: f32,
}

impl Column {
    pub fn rect(self, row: Rect) -> Rect {
        Rect::from_min_size(
            row.min + vec2(self.left, 0.0),
            vec2(self.width, row.height()),
        )
    }

    pub fn room(self) -> f32 {
        (self.width - 8.0).max(1.0)
    }
}

#[derive(Default)]
pub(super) struct Columns {
    pub cells: Vec<Column>,
    pub width: f32,
    pub height: f32,
    pub overview: bool,
}

impl Columns {
    pub fn new(ui: &Ui, width: f32, mode: Mode, qualified: bool) -> Self {
        use Field::*;
        let small = width < 416.0;
        let spread = mode == Mode::Spreads;
        let mut cols = Vec::new();
        let mut fields = Vec::new();
        let mut add = |key, min, grow| {
            fields.push(key);
            cols.push(kit::table::col("", min, grow, key != Name));
        };
        // Reserve room for the translated headings and badges at caption
        // size. Drop lower-priority columns before shrinking a price or
        // obscuring a contract. All of them remain in the inspector.
        let measure = |text: &str| {
            kit::galley(
                ui,
                text,
                10.0,
                kit::REGULAR,
                theme::text_secondary(),
                f32::INFINITY,
            )
            .size()
            .x
            .ceil()
                + 10.0
        };
        if spread {
            let name = measure(tr!("Near − far")).max(if qualified {
                222.0
            } else if small {
                134.0
            } else {
                174.0
            });
            let sides = measure(tr!("Bid / Ask")).max(106.0);
            let last = measure(tr!("Last")).max(64.0);
            add(Name, name, 1.0);
            if width >= name + last + sides + 100.0 {
                add(End, 100.0, 1.0);
            }
            add(Last, last, 0.6);
            if width >= name + last + sides {
                add(Sides, sides, 1.0);
            }
        } else {
            let name = (measure(tr!("Contract")) + 12.0)
                .max(measure(tr!("Charts only")))
                .max(measure(tr!("Next month")))
                .max(if qualified {
                    138.0
                } else if small {
                    84.0
                } else {
                    90.0
                });
            let end = measure(tr!("LTD")).max(53.0);
            let last = measure(tr!("Last")).max(64.0);
            let change = measure(tr!("Chg %")).max(60.0);
            let volume = measure(tr!("Vol")).max(47.0);
            let interest = measure(tr!("OI")).max(47.0);
            let sides = measure(tr!("Bid / Ask")).max(107.0);
            let trade = (measure(tr!("Trade")) * 1.1 + 6.0).max(50.0);
            let mut remaining = width - name - end - last;
            let mut reserve = |n: f32| {
                if remaining < n {
                    return false;
                }
                remaining -= n;
                true
            };
            // Once a slot can show the row actions they must stay
            // available, even as wider quote fields fit beside them.
            let show_watch = !small && reserve(25.0);
            let show_trade = show_watch && reserve(trade);
            let show_change = reserve(change);
            let show_volume = reserve(volume);
            let show_interest = !small && reserve(interest);
            let show_sides = reserve(sides);
            let show_trend = width >= 756.0 && reserve(76.0);
            add(Name, name, 1.4);
            add(End, end, 0.9);
            add(Last, last, 1.0);
            if show_change {
                add(Change, change, 0.5);
            }
            if show_sides {
                add(Sides, sides, 1.0);
            }
            if show_volume {
                add(Volume, volume, 0.6);
            }
            if show_interest {
                add(Interest, interest, 0.6);
            }
            if show_trend {
                add(Trend, 76.0, 1.3);
            }
            if show_watch {
                add(Watch, 25.0, 0.0);
            }
            if show_trade {
                add(Trade, trade, 0.0);
            }
        }
        let cells = kit::table::column_spans(&cols, width)
            .into_iter()
            .zip(fields)
            .map(|((left, width), field)| Column { field, left, width })
            .collect();
        Self {
            cells,
            width,
            height: if small {
                28.0
            } else if width < 760.0 {
                32.0
            } else {
                36.0
            },
            overview: mode == Mode::Overview,
        }
    }

    pub fn header(&self, ui: &mut Ui, descending: bool, mode: Mode) -> bool {
        let rect = band(ui, if self.width < 416.0 { 24.0 } else { 26.0 });
        ui.painter().rect_filled(rect, 0.0, theme::chrome());
        let mut clicked = false;
        for &col in &self.cells {
            let target = col.rect(rect);
            let text = match col.field {
                Field::Name if mode == Mode::Spreads => tr!("Near − far"),
                Field::Name => tr!("Contract"),
                Field::End if col.width >= 116.0 => tr!("Last trading day"),
                Field::End => tr!("LTD"),
                Field::Last => tr!("Last"),
                Field::Change => tr!("Chg %"),
                Field::Sides => tr!("Bid / Ask"),
                Field::Volume if col.width >= 70.0 => tr!("Volume"),
                Field::Volume => tr!("Vol"),
                Field::Interest if col.width >= 91.0 => tr!("Open interest"),
                Field::Interest => tr!("OI"),
                Field::Trend => tr!("Trend"),
                Field::Watch | Field::Trade => continue,
            };
            let sort = col.field == Field::Name && !self.overview;
            let align = if col.field == Field::Name {
                Align2::LEFT_CENTER
            } else {
                Align2::RIGHT_CENTER
            };
            let mut room = target.shrink2(vec2(4.0, 0.0));
            if sort {
                room.max.x -= 12.0;
            }
            let g = fit(ui, text, 11.0, theme::text_secondary(), room.width());
            let r = align.align_size_within_rect(g.size(), room);
            ui.painter().galley(r.min, g, theme::text_secondary());
            let id = ui.scope_id().with(("header", col.field as u8));
            if sort {
                let button = ui
                    .interact(target, id, egui::Sense::click())
                    .on_hover_text(tr!("Sort by delivery month"));
                clicked = button.clicked();
                let x = r.right() + 7.0;
                let y = r.center().y;
                let d = if descending { 1.5 } else { -1.5 };
                for dx in [-3.0, 3.0] {
                    ui.painter().line_segment(
                        [pos2(x + dx, y - d), pos2(x, y + d)],
                        egui::Stroke::new(1.0, theme::text_secondary()),
                    );
                }
            } else if let Some(help) = match col.field {
                Field::End => Some(tr!("Last trading day")),
                Field::Interest => Some(tr!("Open interest")),
                Field::Change => Some(tr!(
                    "Change from settlement. An asterisk means the previous close was used."
                )),
                Field::Trend => Some(tr!("Up to 32 recent trade prices or daily closes")),
                _ => None,
            } {
                ui.interact(target, id, egui::Sense::hover())
                    .on_hover_text(help);
            }
        }
        rule(ui, rect);
        clicked
    }
}

pub(super) fn band(ui: &mut Ui, height: f32) -> Rect {
    ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover())
        .0
}

pub(super) fn rule(ui: &Ui, rect: Rect) {
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        egui::Stroke::new(0.5, theme::border()),
    );
}

pub(super) fn fit(ui: &Ui, text: &str, size: f32, tint: Color32, width: f32) -> Arc<Galley> {
    let wide = kit::galley(ui, text, size, kit::REGULAR, tint, f32::INFINITY);
    if wide.size().x <= width {
        return wide;
    }
    let size = (size * width / wide.size().x).max(10.0);
    kit::galley(ui, text, size, kit::REGULAR, tint, width.max(1.0))
}
