//! Watchlist and portfolio rankings share their layout and instrument targeting.
//! A saved scan is a local snapshot. The number of rows has no bearing on demand.
use super::super::Quote;
use super::markets::{band, caption, figure, market_row};
use super::*;
use crate::model::bottom_bar::Change;
use strip::{direction, ink, quote_change, quote_price, spark};

const ROW: f32 = 30.;

struct Columns {
    last: f32,
    delta: f32,
}

impl Columns {
    fn header(ui: &mut Ui, money: bool) -> Self {
        ui.spacing_mut().item_spacing.y = 0.;
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.), Sense::hover());
        let w = r.width();
        let delta = w - (w * if money { 0.29 } else { 0.25 }).max(59.);
        let last = delta - (w * 0.26).max(56.);
        let neutral = theme::text_secondary();
        let label = if money { tr!("Day P&L") } else { "%" };
        caption(ui, band(r, 0., last, 0., 20.), tr!("Symbol"), neutral);
        if last > 114. {
            caption(ui, band(r, last - 35., last, 0., 20.), tr!("1D"), neutral);
        }
        caption(ui, band(r, last + 4., delta, 0., 20.), tr!("Last"), neutral);
        caption(ui, band(r, delta + 4., w, 0., 20.), label, neutral);
        Self { last, delta }
    }

    fn row(
        &self,
        ui: &Ui,
        r: Rect,
        q: &Quote,
        symbol: &str,
        change: &str,
        trail: &[f64],
    ) -> Option<Action> {
        if !ui.is_rect_visible(r) {
            return None;
        }
        let selected = market_row(ui, r, q, symbol);
        let color = ink(direction(q.percent.or(q.change).unwrap_or(0.)));
        let mut left = 0.;
        if self.last > 76. {
            strip::mark(
                ui,
                Rect::from_center_size(r.min + vec2(9., ROW / 2.), vec2(17., 17.)),
                &q.instrument,
            );
            left = 22.;
        }
        let mut right = self.last;
        if self.last > 102. && !trail.is_empty() {
            right -= (self.last * 0.35).min(84.);
            spark(
                ui,
                band(r, right + 3., self.last - 3., 8., 22.),
                trail,
                color,
            );
        }
        caption(
            ui,
            band(r, left, right, 0., ROW),
            symbol,
            theme::text_primary(),
        );
        figure(
            ui,
            band(r, self.last, self.delta - 3., 0., ROW),
            &quote_price(q),
            theme::text_primary(),
            true,
        );
        figure(
            ui,
            band(r, self.delta + 2., r.width(), 0., ROW),
            change,
            color,
            true,
        );
        if r.height() > ROW {
            caption(
                ui,
                band(r, 0., r.width(), ROW - 2., r.height()),
                &q.status(),
                kit::Tone::Warning.text(),
            );
        }
        selected.then(|| Action::OpenChart(q.instrument.clone()))
    }
}

fn allocate(ui: &mut Ui, q: &Quote) -> Rect {
    let height = if q.live() { ROW } else { ROW + 15. };
    ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover())
        .0
}

pub(super) fn watchlist(ui: &mut Ui, list: &[Quote], scan: bool) -> Option<Action> {
    let cols = Columns::header(ui, false);
    // Large, fixed-height snapshots have one slot for the entire ranking.
    // Only visible observations become widgets. The source and time are above.
    let mut rows = 0..list.len();
    let body = scan.then(|| {
        let (r, _) = ui.allocate_exact_size(
            vec2(ui.available_width(), list.len() as f32 * ROW),
            Sense::hover(),
        );
        let visible = ui.clip_rect().intersect(r);
        rows.start = (((visible.top() - r.top()) / ROW).floor() as usize).min(list.len());
        rows.end = (((visible.bottom() - r.top()) / ROW).ceil() as usize).min(list.len());
        r
    });
    let mut action = None;
    for n in rows {
        let q = &list[n];
        let r = if let Some(body) = body {
            Rect::from_min_size(body.min + vec2(0., n as f32 * ROW), vec2(body.width(), ROW))
        } else {
            allocate(ui, q)
        };
        if ui.is_rect_visible(r) {
            let i = &q.instrument;
            let symbol = i.source.display_symbol(&i.symbol);
            let pct = quote_change(q, Change::Percent);
            action = cols.row(ui, r, q, &symbol, &pct, &q.spark).or(action);
        }
    }
    action
}

pub(super) fn holdings(ui: &mut Ui, b: &Block, data: &Snapshot) -> Option<Action> {
    let p = data.portfolio.as_ref()?;
    let mut action = None;
    if data.private {
        ui.label(&p.value);
    } else {
        let money = b.change == Change::Price;
        let mut ranked = p.ranked(Some(b)).peekable();
        if ranked.peek().is_none() {
            ui.label(tr!("No data"));
        } else {
            let cols = Columns::header(ui, money);
            for mover in ranked {
                let q = &mover.quote;
                let rect = allocate(ui, q);
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let change = if money {
                    format!("{:+.2}", mover.amount)
                } else {
                    format!("{:+.2}%", mover.percent)
                };
                let trail = data
                    .catalog
                    .get(&q.instrument.key())
                    .filter(|live| live.as_of == q.as_of && live.last == q.last)
                    .map_or(&q.spark, |v| &v.spark);
                action = cols
                    .row(ui, rect, q, &mover.symbol, &change, trail)
                    .or(action);
            }
        }
    }
    ui.add_space(5.);
    ui.horizontal_wrapped(|ui| {
        if popovers::link(ui, tr!("Portfolio")) {
            action = Some(Action::Portfolio);
        }
        if !data.private {
            ui.label(kit::text(
                &p.currency,
                kit::size::SUBHEADLINE,
                kit::REGULAR,
                theme::text_secondary(),
            ));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(kit::text(
                    &p.day,
                    kit::size::CALLOUT,
                    kit::MEDIUM,
                    ink(p.direction),
                ));
            });
        }
    });
    action
}
