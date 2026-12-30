//! The chart values line: one row under the header naming the bar under the crosshair, or else
//! the last one, as TradingView's status line does. Measured on its charts: 24px rows of 13px
//! text, 4px in from the plot's edge, over a half-transparent patch of the chart's background.

use super::crosshair::CrosshairBars;
use super::*;
use local_charts_market_core::market::session;

pub(super) const LINE_HEIGHT: f32 = 24.0;
const TEXT_SIZE: f32 = 13.0;
/// How far the row starts from the plot's left edge: where the header's text does.
const LEFT: f32 = 8.0;
const ITEM_GAP: f32 = 8.0;
const PATCH_PAD: f32 = 4.0;

/// How many leading items of these widths fit in `max_width`. The line never wraps.
pub(super) fn fitting(widths: &[f32], gap: f32, max_width: f32) -> usize {
    widths
        .iter()
        .scan(-gap, |end, width| {
            *end += gap + width;
            Some(*end)
        })
        .take_while(|end| *end <= max_width)
        .count()
}

/// The trading day before `day`, both in days since the epoch.
fn session_before(day: i64) -> i64 {
    let mut before = day - 1;
    while !session::is_trading_day(before) {
        before -= 1;
    }
    before
}

/// Whether the candle of `candles` stamped `open_time`, which holds a regular session, traded at that
/// session's `close`. An auction's print can be a hair outside a bar's range; a split is not.
fn regular_close_traded(candles: &[Kline], open_time: i64, close: f64) -> bool {
    const SLACK: f64 = 0.005;
    candles
        .iter()
        .rfind(|candle| candle.open_time <= open_time)
        .is_some_and(|candle| {
            candle.open_time == open_time
                && close >= candle.low * (1.0 - SLACK)
                && close <= candle.high * (1.0 + SLACK)
        })
}

impl ChartCard {
    /// Reserve a status row for independently selected fields, even with OHLC off.
    /// The volume study already carries its own value while its legend is visible.
    pub(super) fn has_values_line(
        &self,
        data: &frame::FrameData<'_>,
        layout: &frame::FrameLayout<'_>,
    ) -> bool {
        let status = self.appearance.canvas.status_line;
        let volume_in_legend = data.indicators.show_volume
            && !data.indicators.hide_volume
            && crate::model::BuiltIn::Volume.shows(data.indicators, self.timeframe)
            && status.values
            && !self.legend_collapsed
            && !data.line;
        layout.main_visible
            && !data.bars.is_empty()
            && (layout.style.ohlc_readout
                || status.day_change
                || (self.appearance.canvas.volume_readout()
                    && self.has_volume(data.source)
                    && !volume_in_legend))
    }

    /// The latest market candle, even when the pointer is reading an older bar.
    /// Only use a full previous trading-day close from the candles themselves, or on days that hold
    /// the extended hours the regular close the broker named before that day's bell.
    /// The broker's close is kept while its history can be restated for a split, so it counts only
    /// where the chart's own candle of that session traded at it. This never uses today's feed on a
    /// replay.
    pub(super) fn latest_day_change(
        &self,
        data: &frame::FrameData<'_>,
        grid: Grid,
    ) -> Option<BarChange> {
        if !self.appearance.canvas.status_line.day_change
            || self.series_cutoff.is_some()
            || data.source.is_prediction_market()
        {
            return None;
        }
        let last = data.candles.last()?;
        let previous = if self.session == SessionMode::ExtendedDays {
            // Its candles close at 20:00. The regular close is the broker's own, of one day.
            let bucket = |day: i64| {
                let timeframe = self.timeframe.unwrap_or(Timeframe::DAY_1);
                grid.bucket_start_ms(timeframe, day * Timeframe::DAY_1.nominal_ms())
            };
            self.day_reference
                .filter(|(day, close)| {
                    bucket(*day) == last.open_time
                        && regular_close_traded(data.candles, bucket(session_before(*day)), *close)
                })
                .map(|(_, close)| close)
        } else {
            super::levels::previous_bar_close(
                data.candles,
                self.timeframe?,
                grid,
                data.source.is_us_stock(data.symbol),
            )
        }?;
        let color = self
            .bar_colors(data.chart_type)
            .segment(previous, last.close);
        BarChange::new(last, Some(previous), color)
    }

    /// Paints the line for the bar `bar` names (its index among `info`'s, the bar and the close
    /// before it) at the top of `area`, the plot under the header. Returns where it ends, or
    /// `area`'s top when there is no room for it.
    pub(super) fn paint_values_line(
        &self,
        painter: &egui::Painter,
        area: Rect,
        style: &CanvasStyle,
        info: &CrosshairBars,
        (index, candle, previous_close): (usize, &Kline, Option<f64>),
        (show_volume, daily): (bool, Option<BarChange>),
    ) -> f32 {
        if area.height() < LINE_HEIGHT {
            return area.top();
        }
        let color = self.bar_colors(info.chart_type).of(candle, previous_close);
        let font = FontId::proportional(TEXT_SIZE);
        let galleys: Vec<_> = self
            .line_items(info, index, candle, show_volume)
            .into_iter()
            .map(|(label, value)| (label, value, color))
            .chain(self.appearance.canvas.status_line.day_change.then(|| {
                let (value, ink) = daily.map_or_else(
                    || {
                        (
                            crate::model::watchlist::quote::MISSING.to_owned(),
                            style.text_color,
                        )
                    },
                    |change| (change.text(Some(self.price_format())), change.color),
                );
                (Timeframe::DAY_1.label(), value, ink)
            }))
            .map(|(label, value, color)| {
                let mut job = egui::text::LayoutJob::default();
                job.append(
                    &format!("{label} "),
                    0.0,
                    egui::TextFormat::simple(font.clone(), style.text_color),
                );
                job.append(&value, 0.0, egui::TextFormat::simple(font.clone(), color));
                painter.layout_job(job)
            })
            .collect();
        let widths: Vec<f32> = galleys.iter().map(|galley| galley.size().x).collect();
        let count = fitting(&widths, ITEM_GAP, area.width() - 2.0 * LEFT);
        if count == 0 {
            return area.top();
        }
        let width = widths[..count].iter().sum::<f32>() + ITEM_GAP * count.saturating_sub(1) as f32;
        let row = Rect::from_min_size(
            Pos2::new(area.left() + LEFT, area.top()),
            Vec2::new(width, LINE_HEIGHT),
        );
        painter.rect_filled(
            row.expand2(Vec2::new(PATCH_PAD, 0.0)),
            4.0,
            style.fill.foot().gamma_multiply(0.5),
        );
        let mut x = row.left();
        for (galley, width) in galleys.into_iter().zip(widths).take(count) {
            let y = row.center().y - galley.size().y / 2.0;
            painter.galley(Pos2::new(x, y), galley, color);
            x += width + ITEM_GAP;
        }
        row.bottom()
    }
}

#[cfg(test)]
mod tests {
    use super::fitting;

    #[test]
    fn the_line_keeps_the_leading_items_that_fit() {
        let widths = [40.0, 40.0, 40.0];
        assert_eq!(fitting(&widths, 8.0, 136.0), 3);
        assert_eq!(fitting(&widths, 8.0, 135.0), 2);
        assert_eq!(fitting(&widths, 8.0, 40.0), 1);
        assert_eq!(fitting(&widths, 8.0, 39.0), 0);
        assert_eq!(fitting(&[], 8.0, 100.0), 0);
    }
}
