//! The same pane boundaries at both sizes. The library stores chart settings,
//! not quotes. Only draw a price or a chart when the host has matching bars.

use super::{Input, label};
use crate::i18n::tr;
use crate::model::{ChartAppearance, ChartType, LayoutPane, LayoutPreview, PriceFormat};
use crate::ui::chart::card::PriceScale;
use crate::ui::chart::series::{self, SeriesFrame};
use crate::ui::kit::{self, REGULAR, SEMIBOLD, size};
use crate::ui::theme;
use eframe::egui::{self, Color32, Rect, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use local_charts_market_core::Kline;

fn bounds(area: Rect, pane: &LayoutPane) -> Rect {
    let x = |t| egui::lerp(area.x_range(), t);
    let y = |t| egui::lerp(area.y_range(), t);
    Rect::from_min_max(
        pos2(x(pane.x.0), y(pane.y.0)),
        pos2(x(pane.x.1), y(pane.y.1)),
    )
}

pub(super) fn outline(ui: &Ui, area: Rect, row: &LayoutPreview) {
    let stroke = Stroke::new(1., theme::text_secondary());
    ui.painter()
        .rect_stroke(area, 3., stroke, StrokeKind::Inside);
    for pane in row.panes.iter() {
        let cell = bounds(area, pane);
        if pane.x.0 > 0. {
            ui.painter().vline(cell.left(), cell.y_range(), stroke);
        }
        if pane.y.0 > 0. {
            ui.painter().hline(cell.x_range(), cell.top(), stroke);
        }
    }
}

pub(super) fn show(ui: &mut Ui, area: Rect, row: &LayoutPreview, input: &Input<'_>) {
    if area.height() < 20. {
        return;
    }
    let strip = if area.height() < 92. {
        0.
    } else {
        (area.height() * 0.17).clamp(40., 62.)
    };
    let grid = Rect::from_min_max(area.min, area.max - vec2(0., strip));
    ui.painter().rect_filled(grid, 2., theme::border());
    if row.panes.is_empty() {
        centered(ui, grid, tr!("Empty"));
        return;
    }

    let panes: Vec<_> = row
        .panes
        .iter()
        .map(|pane| Tile::new(pane, (input.candles)(pane)))
        .collect();
    for tile in &panes {
        let cell = bounds(grid, tile.pane).shrink(1.);
        if cell.is_positive() {
            tile.paint(ui, cell);
        }
    }
    if strip == 0. {
        return;
    }
    // Even a densely split grid keeps a readable label for every pane.
    let labels = Rect::from_min_max(grid.left_bottom(), area.max);
    let width = (labels.width() / panes.len() as f32).max(140.);
    let mut body = ui.new_child(egui::UiBuilder::new().max_rect(labels));
    kit::scroll::keep_bars_visible(&mut body);
    egui::ScrollArea::horizontal()
        .id_salt(("symbols", row.id))
        .auto_shrink([false, false])
        .show(&mut body, |ui| {
            let (_, strip) =
                ui.allocate_space(vec2(width * panes.len() as f32, ui.available_height()));
            for (i, tile) in panes.iter().enumerate() {
                let rect = Rect::from_min_size(
                    strip.min + vec2(i as f32 * width, 0.),
                    vec2(width, strip.height()),
                );
                tile.caption(ui, rect.shrink2(vec2(5., 0.)), false);
            }
        });
}

fn centered(ui: &Ui, rect: Rect, text: &str) {
    let color = theme::text_secondary();
    let g = kit::galley(
        ui,
        text,
        size::CALLOUT,
        REGULAR,
        color,
        (rect.width() - 8.).max(1.),
    );
    ui.painter_at(rect)
        .galley(rect.center() - g.size() / 2., g, color);
}

struct Tile<'a> {
    pane: &'a LayoutPane,
    bars: &'a [Kline],
    title: String,
    interval: String,
}

impl<'a> Tile<'a> {
    fn new(pane: &'a LayoutPane, bars: &'a [Kline]) -> Self {
        let title = pane.title();
        let interval = pane
            .market()
            .map(|chart| chart.timeframe.label())
            .unwrap_or_default();
        Self {
            pane,
            bars,
            title,
            interval,
        }
    }

    fn paint(&self, ui: &mut Ui, cell: Rect) {
        ui.painter().rect_filled(cell, 0., theme::chart_surface());
        if cell.width() < 28. || cell.height() < 18. {
            return;
        }
        let header = Rect::from_min_size(cell.min, vec2(cell.width(), cell.height().min(30.)));
        self.caption(ui, header.shrink2(vec2(6., 0.)), true);
        let plot = Rect::from_min_max(header.left_bottom(), cell.max);
        if plot.height() < 16. {
            return;
        }
        let Some(market) = self.pane.market() else {
            return;
        };
        if self.bars.is_empty() {
            centered(ui, plot, tr!("No data"));
        } else {
            chart(ui, plot, self.bars, market.source.is_line_chart());
        }
    }

    fn value(&self, price: bool) -> Option<(String, Color32)> {
        let market = self.pane.market()?;
        let last = self.bars.last()?;
        let color = if last.close >= last.open {
            theme::up()
        } else {
            theme::down()
        };
        if price {
            let format = PriceFormat::quoted(market.source, &market.symbol);
            return Some((format.format(last.close), color));
        }
        let [.., prior, last] = self.bars else {
            return None;
        };
        let change =
            kit::sparkline::change_text(&[prior.close as f32, last.close as f32], market.source)?;
        let color = if last.close >= prior.close {
            theme::up()
        } else {
            theme::down()
        };
        Some((change.percent.or(change.amount)?, color))
    }

    fn caption(&self, ui: &mut Ui, rect: Rect, price: bool) {
        let mut area = rect;
        let font = if price {
            size::SUBHEADLINE
        } else {
            size::CALLOUT
        };
        if area.width() >= 95. && self.pane.market().is_some() {
            let diameter = if price { 17. } else { 21. };
            let mark = Rect::from_center_size(
                pos2(area.left() + diameter / 2., area.center().y),
                Vec2::splat(diameter),
            );
            kit::monogram_with(ui, mark, &self.title, 0.44, Some(SEMIBOLD));
            area.min.x = mark.right() + 6.;
        }
        let interval = kit::galley(
            ui,
            &self.interval,
            font,
            REGULAR,
            theme::text_secondary(),
            f32::INFINITY,
        );
        let interval_width = interval.size().x + 10.;
        if let Some((value, color)) = self.value(price) {
            let g = kit::galley(ui, &value, font + 0.5, REGULAR, color, f32::INFINITY);
            if area.width() >= g.size().x + interval_width + 55. {
                area.max.x -= g.size().x + if price { 0. } else { 14. };
                ui.painter_at(rect).galley(
                    pos2(area.right(), rect.center().y - g.size().y / 2.),
                    g,
                    color,
                );
                area.max.x -= 8.;
            }
        }
        let show_interval = area.width() > interval_width + 24.;
        if show_interval {
            area.max.x -= interval_width;
        }
        let used = label(
            ui,
            area,
            &self.title,
            size::CALLOUT + 0.5,
            SEMIBOLD,
            theme::text_primary(),
        );
        if show_interval {
            ui.painter_at(rect).galley(
                pos2(
                    area.left() + used + 10.,
                    rect.center().y - interval.size().y / 2.,
                ),
                interval,
                theme::text_secondary(),
            );
        }
    }
}

/// A bounded window of the exact bars in memory, with the chart's own painter.
fn chart(ui: &Ui, rect: Rect, bars: &[Kline], line: bool) {
    let painter = ui.painter_at(rect);
    let bars = &bars[bars
        .len()
        .saturating_sub((rect.width() / 3.).clamp(2., 140.) as usize)..];
    let (mut low, mut high, mut volume) = (f64::MAX, f64::MIN, 0.0_f64);
    for bar in bars {
        low = low.min(bar.low);
        high = high.max(bar.high);
        volume = volume.max(bar.volume);
    }
    if !low.is_finite() || !high.is_finite() || high < low {
        return;
    }
    let grid = Stroke::new(1., theme::grid());
    for i in 1..(rect.width() / 42.) as usize {
        painter.vline(rect.left() + i as f32 * 42., rect.y_range(), grid);
    }
    for i in 1..(rect.height() / 32.) as usize {
        painter.hline(rect.x_range(), rect.top() + i as f32 * 32., grid);
    }
    let mut plot = rect.shrink(4.);
    let slot = plot.width() / bars.len() as f32;
    let x = |i: usize| rect.left() + 4. + slot * (i as f32 + 0.5);
    if volume > 0. && volume.is_finite() && plot.height() >= 60. {
        let height = (plot.height() * 0.16).min(26.);
        for (i, bar) in bars.iter().enumerate() {
            let color = if bar.close >= bar.open {
                theme::up()
            } else {
                theme::down()
            };
            let y = plot.bottom() - height * (bar.volume / volume).clamp(0., 1.) as f32;
            painter.vline(
                x(i),
                y..=plot.bottom(),
                Stroke::new(slot * 0.65, theme::with_alpha(color, 0.45)),
            );
        }
        plot.max.y -= height + 3.;
    }
    let pad = ((high - low) * 0.06)
        .max(high.abs() * 1e-6)
        .max(f64::EPSILON);
    let scale = PriceScale::linear(low - pad, high + pad, plot.top(), plot.height());
    let appearance = ChartAppearance::default();
    series::paint(&SeriesFrame {
        painter: &painter,
        plot,
        bars,
        synthetic: None,
        box_size: None,
        previous_close: None,
        slot_width: slot,
        width_for: &|_| slot,
        x_for: &x,
        scale: &scale,
        palette: theme::candle_palette(&appearance),
        style: &appearance.style,
        chart_type: if line {
            ChartType::Line
        } else {
            ChartType::Candles
        },
        recolor: None,
        price_format: appearance.price_format(),
    });
}
