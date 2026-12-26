//! A watchlist and its stock details can be folded independently. Opening
//! the details follows the current chart even if the list has no such row.
use super::*;
use crate::ui::{kit, workspace::screener::ma};
use degenview_market_core::screener::{ALL_MAS, MovingAverages};
use egui::{Color32, Ui, pos2, vec2};

pub(super) fn supported(id: &InstrumentId) -> bool {
    crate::model::screener::SOURCES.contains(&id.source) && id.source.is_us_stock(&id.symbol)
}

#[derive(Default)]
pub(crate) struct Detail {
    pub list_folded: bool,
    market: Option<InstrumentId>,
    folded: bool,
    pub request: Option<InstrumentId>,
    pub data: Option<Result<MovingAverages, String>>,
    pub selected: Option<u16>,
    pub retry: bool,
}

fn fold(ui: &Ui, r: Rect, key: &str, name: &str, open: bool) -> bool {
    let response = ui
        .interact(r, ui.scope_id().with(key), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let response = crate::ui::accessibility::label(response, name);
    let fg = if open || response.hovered() {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(r, 3.0, theme::ink(13));
    }
    let icon = if open {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(r.left() + 12.0, r.center().y), Vec2::splat(12.0)),
        icon,
        fg,
    );
    let text = kit::galley(
        ui,
        name,
        12.5,
        kit::SEMIBOLD,
        fg,
        (r.width() - 27.0).max(4.0),
    );
    ui.painter().galley(
        pos2(r.left() + 23.0, r.center().y - text.size().y / 2.0),
        text,
        fg,
    );
    response.clicked()
}

pub(super) fn sections(ui: &mut Ui, state: &mut Detail, details: &mut bool) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let inner = row.shrink2(vec2(5.0, 1.0));
    if fold(
        ui,
        inner.with_max_x(row.center().x - 2.0),
        "watch-fold",
        tr!("Watchlist"),
        !state.list_folded,
    ) {
        state.list_folded = !state.list_folded;
        if state.list_folded {
            *details = true;
        }
    }
    if fold(
        ui,
        inner.with_min_x(row.center().x + 2.0),
        "detail-fold",
        tr!("Details"),
        *details,
    ) {
        *details = !*details;
        if !*details {
            state.list_folded = false;
        }
    }
}
impl Detail {
    pub(super) fn select(&mut self, id: &InstrumentId) {
        if self.market.as_ref() != Some(id) {
            self.market = Some(id.clone());
            self.data = None;
            self.retry = false;
        }
    }
    pub(super) fn show(&mut self, ui: &mut Ui, id: &InstrumentId) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 35.0), Sense::hover());
        ui.painter()
            .hline(r.x_range(), r.top(), Stroke::new(1.0, theme::ink(26)));
        let name = tr!("MA distance");
        if fold(
            ui,
            r.shrink2(vec2(4.0, 2.0)).with_max_x(r.right() - 44.0),
            "ma-fold",
            name,
            !self.folded,
        ) {
            self.folded = !self.folded;
        }
        if self.folded {
            return;
        }
        self.request = Some(id.clone());
        let refresh = r.with_min_x(r.right() - 34.0).shrink(4.0);
        let button = crate::ui::accessibility::label(
            ui.interact(refresh, ui.scope_id().with("ma-refresh"), Sense::click()),
            tr!("Refresh"),
        )
        .on_hover_text(tr!("Refresh"))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
        icons::paint(
            ui.painter(),
            refresh.shrink(6.0),
            Icon::Cycle,
            if button.hovered() {
                theme::text_primary()
            } else {
                theme::text_secondary()
            },
        );
        if button.clicked() {
            self.retry = true;
            self.data = None;
        }
        match &self.data {
            None => {
                ui.label(kit::text(
                    tr!("Loading…"),
                    12.0,
                    kit::REGULAR,
                    theme::text_secondary(),
                ));
            }
            Some(Err(reason)) => {
                ui.add(egui::Label::new(kit::text(reason, 12.0, kit::REGULAR, kit::ORANGE)).wrap());
            }
            Some(Ok(levels)) => {
                render(ui, levels, self.selected.unwrap_or(ALL_MAS));
            }
        }
        ui.add_space(8.0);
    }
}

fn render(ui: &mut Ui, levels: &MovingAverages, selected: u16) {
    let fg = theme::text_primary();
    let gray = theme::text_secondary();
    let closest = levels.closest(selected, false);
    let (year, month, day) = degenview_market_core::calendar::civil_from_days(levels.day);
    let line = |ui: &mut Ui, h: f32| {
        ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover())
            .0
            .shrink2(vec2(10.0, 0.0))
    };
    let r = line(ui, 20.0);
    let stamp = format!(
        "{year}-{month:02}-{day:02}  ·  ${}",
        ma::money(levels.close)
    );
    ma::label(ui, r, &stamp, false, gray, 11.0, kit::MEDIUM);
    if let Some(d) = closest {
        let r = line(ui, 28.0);
        let right = format!("{}   {}", ma::name(d.index), ma::gap(d, false));
        let width = kit::galley(ui, &right, 12.0, kit::SEMIBOLD, fg, f32::INFINITY)
            .size()
            .x;
        ma::label(
            ui,
            r.with_max_x(r.right() - width - 6.0),
            tr!("Closest MA"),
            false,
            fg,
            12.0,
            kit::MEDIUM,
        );
        ma::label(ui, r, &right, true, ma::ink(d.dollars), 12.0, kit::SEMIBOLD);
    }
    let headings = line(ui, 22.0);
    let span = (headings.width() - 44.0) / 3.0;
    let cell = |r: Rect, i: usize| -> Rect {
        if i == 0 {
            return r.with_max_x(r.left() + 44.0);
        }
        let left = r.left() + 44.0 + span * (i - 1) as f32;
        r.with_min_x(left)
            .with_max_x(left + span)
            .shrink2(vec2(2.0, 0.0))
    };
    for (i, text) in ["SMA", tr!("Price"), "Δ USD", "Δ %"]
        .into_iter()
        .enumerate()
    {
        ma::label(ui, cell(headings, i), text, i != 0, gray, 11.0, kit::MEDIUM);
    }
    for i in 0..12 {
        let row = line(ui, 22.0);
        let best = closest.is_some_and(|d| d.index == i);
        if best {
            ui.painter()
                .rect_filled(row.expand2(vec2(4.0, 0.0)), 3.0, theme::ink(16));
        }
        if i % 4 == 0 {
            ui.painter()
                .hline(row.x_range(), row.top(), Stroke::new(1.0, theme::ink(25)));
        }
        ma::label(
            ui,
            cell(row, 0),
            &ma::name(i),
            false,
            ma::color(i),
            11.5,
            kit::SEMIBOLD,
        );
        let d = levels.distance(i);
        for j in 1..4 {
            let (text, color) = match d {
                Some(v) if j == 1 => (ma::money(v.level), fg),
                Some(v) => (ma::gap(v, j == 2), ma::ink(v.dollars)),
                None => ("—".to_owned(), gray),
            };
            let r = cell(row, j);
            let galley = kit::galley_fitted(
                ui,
                &text,
                12.0,
                if best { kit::SEMIBOLD } else { kit::REGULAR },
                color,
                r.width(),
            );
            ui.painter().with_clip_rect(r).galley(
                pos2(
                    r.right() - galley.size().x,
                    r.center().y - galley.size().y / 2.0,
                ),
                galley,
                Color32::WHITE,
            );
        }
    }
    if levels.levels.iter().any(Option::is_none) {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(kit::text(
                        tr!("A dash means there is not enough history for that average."),
                        11.5,
                        kit::REGULAR,
                        gray,
                    ))
                    .wrap(),
                );
            });
    }
}
