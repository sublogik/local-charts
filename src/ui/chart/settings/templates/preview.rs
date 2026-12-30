//! Read-only samples from the chart that opened the sheet. The workspace has already applied
//! the chart's data adjustments and replay cutoff. No lookup, sample market or saved data here.

use super::super::style_preview;
use crate::i18n::tr;
use crate::model::ChartAppearance;
use crate::model::chart::synthetic::{Construction, build_with};
use crate::ui::chart::canvas::{self, CanvasStyle};
use crate::ui::kit;
use eframe::egui::{Align2, FontId, Rect, Sense, Stroke, Ui, pos2, vec2};
use local_charts_market_core::{Kline, Timeframe};

#[derive(Clone, Copy, Default)]
pub struct Preview<'a> {
    symbol: &'a str,
    interval: Option<Timeframe>,
    candles: &'a [Kline],
}

impl<'a> Preview<'a> {
    pub fn new(symbol: &'a str, interval: Timeframe, candles: &'a [Kline]) -> Self {
        Self {
            symbol,
            interval: Some(interval),
            candles: tail(candles, 96),
        }
    }

    pub(super) fn label(self) -> String {
        match self.interval {
            Some(interval) => format!(
                "{}  ·  {}   /   {}",
                self.symbol,
                interval.label(),
                tr!("Preview")
            ),
            None => tr!("Preview").to_owned(),
        }
    }

    pub(super) fn show(self, ui: &mut Ui, look: &ChartAppearance, height: f32) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        self.paint(ui, rect, look, false);
    }

    pub(super) fn paint(self, ui: &Ui, rect: Rect, look: &ChartAppearance, thumbnail: bool) {
        if !ui.is_rect_visible(rect) || !rect.is_positive() {
            return;
        }
        let painter = ui.painter_at(rect);
        let canvas = CanvasStyle::resolve(&look.canvas);
        canvas::paint_background(&painter, rect, canvas.fill);
        let source = self.candles;
        let construction = Construction::of(&look.style);
        let series = construction
            .filter(|c| affordable(*c, source))
            .map(|c| build_with(c, source, i64::MAX / 2));
        let constructed = series.as_ref().map(|series| series.klines());
        let bars = if construction.is_some() {
            constructed.as_deref().unwrap_or_default()
        } else {
            source
        };
        let bars = tail(bars, if thumbnail { 24 } else { 88 });
        let Some(last) = bars.last() else {
            if !thumbnail {
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    if source.is_empty() {
                        tr!("No bars on the chart yet")
                    } else {
                        tr!("No bars to show yet")
                    },
                    FontId::proportional(kit::size::BODY),
                    canvas.text_color,
                );
            }
            return;
        };
        let label = look.price_format().format(last.close);
        let tag = painter.layout_no_wrap(label, FontId::proportional(11.), canvas.text_color);
        let axes = !thumbnail && rect.width() > tag.size().x + 152. && rect.height() >= 98.;
        let mut plot = rect.shrink(if thumbnail { 2. } else { 8. });
        if axes {
            let width = tag.size().x + 18.;
            if canvas.scale_left {
                plot.min.x += width;
            } else {
                plot.max.x -= width;
            }
            plot.max.y -= 20.;
            let columns = (plot.width() / 100.).round().max(2.) as usize;
            for column in 0..=columns {
                let x = plot.left() + plot.width() * column as f32 / columns as f32;
                if let Some(grid) = canvas.vertical_grid {
                    canvas::vertical(&painter, x, (rect.top(), plot.bottom()), grid);
                }
            }
            if let Some(grid) = canvas.horizontal_grid {
                for line in 1..5 {
                    canvas::horizontal(
                        &painter,
                        (rect.left(), rect.right()),
                        plot.top() + plot.height() * line as f32 / 5.,
                        grid,
                    );
                }
            }
        }
        let Some(scale) =
            style_preview::paint_bars(ui, plot, look, look.style.chart_type, bars, series.as_ref())
        else {
            return;
        };
        if axes {
            let axis_x = if canvas.scale_left {
                rect.left() + 5.
            } else {
                plot.right() + 6.
            };
            let y = scale
                .y(last.close)
                .clamp(rect.top() + 11., plot.bottom() - 4.);
            let ink = canvas.text_color;
            let price = Rect::from_min_size(
                pos2(axis_x, y - tag.size().y / 2. - 4.),
                tag.size() + vec2(10., 8.),
            );
            painter.hline(plot.x_range(), y, Stroke::new(1., ink.gamma_multiply(0.4)));
            painter.rect_filled(price, 3., ink.gamma_multiply(0.15));
            painter.galley(price.min + vec2(5., 4.), tag, ink);
            painter.hline(
                rect.x_range(),
                plot.bottom() + 5.,
                Stroke::new(1., canvas.scale_line),
            );
            let first = bars[0].open_time;
            let from = tr!(
                "{time} UTC",
                time = crate::ui::kit::time_text::date_time_text(first, 0)
            );
            let to = tr!(
                "{time} UTC",
                time = crate::ui::kit::time_text::date_time_text(last.open_time, 0)
            );
            let left = painter.text(
                pos2(plot.left(), rect.bottom() - 4.),
                Align2::LEFT_BOTTOM,
                from,
                FontId::proportional(10.),
                ink,
            );
            let end = painter.layout_no_wrap(to, FontId::proportional(10.), ink);
            if first != last.open_time && left.right() + end.size().x + 8. < plot.right() {
                painter.galley(pos2(plot.right() - end.size().x, left.top()), end, ink);
            }
        }
    }
}

fn tail<T>(items: &[T], limit: usize) -> &[T] {
    &items[items.len().saturating_sub(limit)..]
}

/// A fixed box size saved for a very different instrument could produce millions of bricks
/// when browsing the list. Bound the total movement in boxes before entering a builder.
/// Never substitute a different size or show raw candles as a constructed series.
fn affordable(construction: Construction, bars: &[Kline]) -> bool {
    let size = match construction {
        Construction::Renko { size, .. }
        | Construction::Kagi { size, .. }
        | Construction::PointFigure { size, .. }
        | Construction::Range { size } => size,
        Construction::HeikinAshi | Construction::LineBreak { .. } => return !bars.is_empty(),
    };
    let Some(step) = size.resolve(bars) else {
        return false;
    };
    let mut travel = 0.;
    let mut previous = bars[0].open;
    for bar in bars {
        if step <= bar.high.abs().max(bar.low.abs()) * f64::EPSILON {
            return false;
        }
        travel += (previous - bar.open).abs() + 3. * (bar.high - bar.low);
        previous = bar.close;
    }
    travel / step <= 4096.
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::chart::kind::{SizeMethod, SizeRule};
    #[test]
    fn an_unrelated_markets_tiny_range_cannot_expand_a_thumbnail_into_unbounded_bars() {
        let bars = style_preview::sample_candles();
        let range = |amount| Construction::Range {
            size: SizeRule {
                method: SizeMethod::Traditional,
                amount,
                ..Default::default()
            },
        };
        assert!(!affordable(range(1e-15), &bars));
        assert!(!affordable(range(0.001), &bars));
        assert!(affordable(range(2.), &bars));
        assert!(!affordable(range(2.), &[]));
    }
}
