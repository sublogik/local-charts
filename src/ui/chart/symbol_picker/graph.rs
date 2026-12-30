//! Preview and row charts use actual bar times. Break the line at missing intervals,
//! and keep the vertical scale common when comparing percentage moves.

use super::cells::{Figures, band, label, paint, right};
use super::day::STEP;
use crate::i18n::tr;
use crate::model::watchlist::quote::{ChangeBasis, market_price_text};
use crate::ui::{kit, theme};
use eframe::egui::{Align, Color32, Mesh, Pos2, Rect, Shape, Stroke, Ui, pos2, vec2};
use local_charts_market_core::Kline;

pub(super) struct Line<'a> {
    pub(super) bars: &'a [Kline],
    pub(super) previous: Option<f64>,
    pub(super) color: Color32,
    pub(super) dashed: bool,
}

impl Line<'_> {
    fn value(&self, price: f64) -> f64 {
        self.previous
            .map_or(price, |base| (price / base - 1.) * 100.)
    }
}

pub(super) fn previous(figures: &Figures) -> Option<f64> {
    let (basis, price) = reference(figures)?;
    (basis == ChangeBasis::PreviousClose).then_some(price)
}

/// A trade from another session is not a reference for these bars. The last close can
/// precede a current quote by one incomplete bar while the next history read is due.
pub(super) fn reference(figures: &Figures) -> Option<(ChangeBasis, f64)> {
    let q = figures.quote.as_ref()?;
    let bars = figures.bars.as_deref()?;
    let at = super::quotes::shown_at(q)?;
    if !figures.status.is_current()
        || q.previous_close_only
        || at < bars.first()?.open_time
        || at > bars.last()?.close_time.saturating_add(STEP)
    {
        return None;
    }
    let shown = q.shown();
    let value = shown.last? - shown.change?;
    let basis = if q.extended.is_some() {
        ChangeBasis::PreviousClose
    } else {
        q.change_basis?
    };
    (value.is_finite() && value > 0.).then_some((basis, value))
}

struct Scale {
    start: i64,
    end: i64,
    low: f64,
    high: f64,
    area: Rect,
}

impl Scale {
    fn of(area: Rect, lines: &[Line<'_>]) -> Option<Self> {
        let mut low = f64::INFINITY;
        let mut high = f64::NEG_INFINITY;
        let mut start = i64::MAX;
        let mut end = i64::MIN;
        for line in lines {
            for bar in line.bars {
                start = start.min(bar.open_time);
                end = end.max(bar.close_time);
                for value in [line.value(bar.open), line.value(bar.close)] {
                    if !value.is_finite() {
                        return None;
                    }
                    low = low.min(value);
                    high = high.max(value);
                }
            }
        }
        if start >= end || !(high - low).is_finite() || !area.is_positive() {
            return None;
        }
        Some(Self {
            start,
            end,
            low,
            high,
            area,
        })
    }

    fn x(&self, t: i64) -> f32 {
        self.area.left()
            + self.area.width() * (t - self.start) as f32 / (self.end - self.start) as f32
    }

    fn y(&self, y: f64) -> f32 {
        if self.high == self.low {
            return self.area.center().y;
        }
        self.area.bottom() - self.area.height() * ((y - self.low) / (self.high - self.low)) as f32
    }

    fn reference(&self, ui: &Ui, value: f64) {
        if value < self.low || value > self.high {
            return;
        }
        let y = self.y(value);
        ui.painter().extend(Shape::dashed_line(
            &[pos2(self.area.left(), y), pos2(self.area.right(), y)],
            Stroke::new(1., theme::ink(55)),
            2.5,
            3.,
        ));
    }

    fn draw(&self, ui: &Ui, line: &Line<'_>, fill: bool, wide: bool) {
        let painter = ui.painter();
        let color = line.color;
        let stroke = Stroke::new(if wide { 1.65 } else { 1.25 }, color);
        let mut path = Vec::with_capacity(line.bars.len() + 1);
        let render = |path: Vec<Pos2>| {
            if path.is_empty() {
                return;
            }
            if fill {
                let mut mesh = Mesh::default();
                for (i, &p) in path.iter().enumerate() {
                    let shade = theme::with_alpha_byte(color, 19);
                    mesh.colored_vertex(p, shade);
                    mesh.colored_vertex(pos2(p.x, self.area.bottom()), shade);
                    if i > 0 {
                        let n = (2 * i) as u32;
                        mesh.add_triangle(n - 2, n - 1, n);
                        mesh.add_triangle(n, n - 1, n + 1);
                    }
                }
                painter.add(Shape::mesh(mesh));
            }
            if line.dashed {
                painter.extend(Shape::dashed_line(&path, stroke, 4., 2.5));
            } else {
                painter.add(Shape::line(path, stroke));
            }
        };
        let mut last: Option<i64> = None;
        for bar in line.bars {
            if last.is_some_and(|t| bar.open_time.saturating_sub(t) > STEP) {
                render(std::mem::take(&mut path));
            }
            if path.is_empty() {
                path.push(pos2(self.x(bar.open_time), self.y(line.value(bar.open))));
            }
            path.push(pos2(self.x(bar.close_time), self.y(line.value(bar.close))));
            last = Some(bar.open_time);
        }
        if wide && let Some(p) = path.last() {
            painter.circle_filled(*p, 2.8, color);
        }
        render(path);
    }

    fn grid(&self, ui: &Ui) {
        let ticks = (self.area.width() / 110.).clamp(2., 5.) as i64;
        let steps = 1 + (self.end - self.start - 1) / STEP;
        for i in 0..ticks.min(steps) {
            let time = self.start + (steps * i / ticks.min(steps)) * STEP;
            let x = self.x(time);
            ui.painter()
                .vline(x, self.area.y_range(), Stroke::new(1., theme::ink(18)));
            let at = Rect::from_min_size(pos2(x, self.area.bottom() + 7.), vec2(65., 18.));
            let text = kit::time_text::clock_time(time, 0);
            paint(
                ui,
                at,
                &text,
                11.,
                kit::REGULAR,
                theme::text_secondary(),
                Align::Min,
            );
        }
    }
}

pub(super) fn spark(ui: &Ui, area: Rect, f: &Figures) {
    let line = Line {
        bars: f.bars.as_deref().unwrap_or_default(),
        previous: None,
        color: f.color,
        dashed: false,
    };
    if let Some(scale) = Scale::of(area, std::slice::from_ref(&line)) {
        if let Some(reference) = previous(f) {
            scale.reference(ui, reference);
        }
        scale.draw(ui, &line, true, false);
    }
}

pub(super) fn plot(ui: &Ui, area: Rect, lines: &[Line<'_>], market: Option<&Figures>) {
    let mut canvas = area.shrink2(vec2(3., 3.));
    canvas.max.y -= 24.;
    if market.is_some() {
        canvas.max.x -= 67.;
    }
    let Some(scale) = Scale::of(canvas, lines) else {
        label(ui, area, tr!("No chart for this market"));
        return;
    };
    scale.grid(ui);
    right(ui, band(area, area.height() - 18., area.height()), "UTC");
    if let Some(f) = market {
        if let Some(reference) = previous(f) {
            scale.reference(ui, reference);
        }
        let bars = lines[0].bars;
        let max = bars
            .iter()
            .map(|b| b.volume)
            .filter(|v| v.is_finite())
            .fold(0., f64::max);
        if max > 0. {
            for bar in bars
                .iter()
                .filter(|b| b.volume.is_finite() && b.volume > 0.)
            {
                let x = scale.x(bar.open_time);
                ui.painter().vline(
                    x,
                    canvas.bottom() - 18. * (bar.volume / max) as f32..=canvas.bottom(),
                    Stroke::new(2., theme::ink(42)),
                );
            }
        }
        let mut labels = area;
        labels.min.x = canvas.right() + 4.;
        let fmt = |v| market_price_text(f.id.source, &f.id.symbol, v);
        let last = bars.last().unwrap().close;
        let y = scale.y(last);
        let other = if y > canvas.center().y {
            scale.high
        } else {
            scale.low
        };
        if other != last {
            right(
                ui,
                Rect::from_center_size(
                    pos2(labels.center().x, scale.y(other)),
                    vec2(labels.width(), 16.),
                ),
                &fmt(other),
            );
        }
        paint(
            ui,
            Rect::from_center_size(pos2(labels.center().x, y), vec2(labels.width(), 16.)),
            &fmt(last),
            12.,
            kit::SEMIBOLD,
            f.color,
            Align::Max,
        );
    } else {
        scale.reference(ui, 0.);
    }
    for line in lines {
        scale.draw(ui, line, market.is_some(), true);
    }
}
