//! Changes made in one open Chart Settings sheet. An ordinary edit changes
//! only its own fields. Applying a complete template is a separate operation.
use super::canvas::{ChartCanvas, ChartMargins, LineAppearance, StatusItem};
use super::events::EventMarkers;
use super::kind::{BarSettings, CandleSettings, ChartStyle, ChartType, LineSettings, SizeRule};
use crate::model::{BuiltIn, ChartAppearance, IndicatorConfig};
use local_charts_calendar::concern;
use local_charts_market_core::DataSource;

/// Keep the controls typed. In particular a color is one value, including an
/// explicit return to theme colors, and a missing saved default is still a value.
macro_rules! changed {
    ($dst:ident, $old:ident, $new:ident; $($name:ident $(.$field:ident)*),+ $(,)?) => {
        $(if $old.$name$(.$field)* != $new.$name$(.$field)* {
            $dst.$name$(.$field)* = $new.$name$(.$field)*;
        })+
    };
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Preferences {
    pub appearance: ChartAppearance,
    pub indicators: IndicatorConfig,
}

impl Preferences {
    /// Merge a change into the destination's own look. The destination supplies
    /// its market capabilities, which can differ even between two timeframes.
    pub fn edit(
        &mut self,
        before: &Self,
        after: &Self,
        source: DataSource,
        symbol: &str,
        volume: bool,
    ) {
        let (dst, old, new) = (&mut self.appearance, &before.appearance, &after.appearance);
        changed!(dst, old, new; bullish, bearish, axis_decimals, axis_small_prices);
        if old.canvas != new.canvas {
            apply_canvas(&mut dst.canvas, &old.canvas, &new.canvas, source, symbol);
        }
        if old.style != new.style
            && new.style.for_values == dst.style.for_values
            && new.style.chart_type.supported_by(source, volume)
        {
            changed!(dst, old, new; style.chart_type);
            // Do not rewrite a different chart type's dormant settings.
            if dst.style.chart_type == new.style.chart_type {
                apply_style(&mut dst.style, &old.style, &new.style);
            }
        }
        if before.indicators != after.indicators && source.takes_indicators() {
            let (dst, old, new) = (&mut self.indicators, &before.indicators, &after.indicators);
            for kind in BuiltIn::ALL {
                let add = kind.applied(new);
                if kind.applied(old) != add
                    && kind.applied(dst) != add
                    && (!add || volume || kind.supports_line_charts())
                {
                    // A new application clears an old hidden flag. An already applied
                    // copy keeps its own eye state and its own inputs.
                    kind.set_applied(dst, add);
                }
            }
            changed!(dst, old, new; ema_period, bands.period, bands.multiplier, trend.period, trend.multiplier);
            if volume {
                changed!(dst, old, new; volume_up, volume_down,
                    volume_by_previous_close);
                dst.profile.apply_changes(old.profile, new.profile);
            }
        }
    }
}

impl ChartCanvas {
    /// The scale, status line and events now have pages of their own.
    pub(crate) fn canvas_defaults(self) -> Self {
        let base = Self::default();
        Self {
            background: base.background,
            vertical_grid: base.vertical_grid,
            horizontal_grid: base.horizontal_grid,
            pane_separator: base.pane_separator,
            crosshair: base.crosshair,
            watermark: base.watermark,
            buttons: base.buttons,
            margins: base.margins,
            ..self
        }
    }

    pub(crate) fn reset_axis_marks(&mut self, labels: bool) {
        use crate::model::chart::canvas::axis::AxisOption;
        let base = Self::default();
        let options = if labels {
            self.last_price_label = base.last_price_label;
            self.bar_countdown = base.bar_countdown;
            self.position_display = base.position_display;
            AxisOption::LABELS.as_slice()
        } else {
            self.last_price_line = base.last_price_line;
            AxisOption::LINES.as_slice()
        };
        for option in options {
            *option.edit(self) = option.value(&base);
        }
    }
}

fn line(dst: &mut LineAppearance, old: &LineAppearance, new: &LineAppearance) {
    changed!(dst, old, new; visible, color, dash, width);
}

fn apply_canvas(
    dst: &mut ChartCanvas,
    old: &ChartCanvas,
    new: &ChartCanvas,
    source: DataSource,
    symbol: &str,
) {
    changed!(dst, old, new; background.mode, background.solid, background.top,
        background.bottom, watermark.mode, watermark.color, scales.text_color,
        scales.text_size, scales.line_color, buttons.navigation, buttons.pane,
        scale_left, bar_countdown, last_price_label, last_price_line,
        bid_ask_label, bid_ask_line, previous_close_label, previous_close_line,
        high_low_label, high_low_line, extended_price_label, extended_price_line, alert_lines,
        position_display, position_entry_guide,
        symbol_price_name, indicator_price_names, indicator_price_values,
        spread_price_labels, axis_plus, scale_chart_only, always_free_pan, margins.right);
    line(
        &mut dst.vertical_grid,
        &old.vertical_grid,
        &new.vertical_grid,
    );
    line(
        &mut dst.horizontal_grid,
        &old.horizontal_grid,
        &new.horizontal_grid,
    );
    line(
        &mut dst.pane_separator,
        &old.pane_separator,
        &new.pane_separator,
    );
    line(&mut dst.crosshair, &old.crosshair, &new.crosshair);
    // A new margin may hit the combined limit on another chart. Give way on
    // the edited side first so an unrelated margin stays put.
    match (
        old.margins.top != new.margins.top,
        old.margins.bottom != new.margins.bottom,
    ) {
        (true, true) => {
            dst.margins = ChartMargins {
                right: dst.margins.right,
                ..new.margins
            }
        }
        (true, false) => {
            dst.margins.top = new
                .margins
                .top
                .min(ChartMargins::MAX_COMBINED.saturating_sub(dst.margins.bottom))
        }
        (false, true) => {
            dst.margins.bottom = new
                .margins
                .bottom
                .min(ChartMargins::MAX_COMBINED.saturating_sub(dst.margins.top))
        }
        _ => {}
    }
    if source != DataSource::CoinMarketCap {
        changed!(dst, old, new; status_line.title_format);
        for item in StatusItem::ALL {
            if old.shows(item) != new.shows(item) && dst.shows(item) != new.shows(item) {
                dst.toggle(item);
            }
        }
    }
    if old.events != new.events {
        apply_events(&mut dst.events, &old.events, &new.events, source, symbol);
    }
}

fn apply_events(
    dst: &mut EventMarkers,
    old: &EventMarkers,
    new: &EventMarkers,
    source: DataSource,
    symbol: &str,
) {
    if source.is_us_stock(symbol) {
        changed!(dst, old, new; earnings, dividends, splits);
    }
    if let Some(offer) = concern::offered(source, symbol) {
        // Stocks and currency markets expose the same economic-event switch
        // but store it separately. Apply the user's choice to the active one.
        if old.economic != new.economic {
            *dst.economic_switch(offer) = new.economic;
        } else if old.economic_on_stocks != new.economic_on_stocks {
            *dst.economic_switch(offer) = new.economic_on_stocks;
        }
        changed!(dst, old, new; economic_only_future);
        line(
            &mut dst.economic_breaks,
            &old.economic_breaks,
            &new.economic_breaks,
        );
    }
}

fn candles(dst: &mut CandleSettings, old: &CandleSettings, new: &CandleSettings) {
    changed!(dst, old, new; body, border, wick, up_body, down_body, up_border,
        down_border, up_wick, down_wick, color_by_previous_close);
}

fn bars(dst: &mut BarSettings, old: &BarSettings, new: &BarSettings) {
    changed!(dst, old, new; thin, ticks, up, down, color_by_previous_close, labels);
}

fn plot_line(dst: &mut LineSettings, old: &LineSettings, new: &LineSettings) {
    changed!(dst, old, new; source, color, width, dash, marker_size);
}

fn size(dst: &mut SizeRule, old: &SizeRule, new: &SizeRule) {
    changed!(dst, old, new; method, amount, atr_length, percent);
}

fn apply_style(dst: &mut ChartStyle, old: &ChartStyle, new: &ChartStyle) {
    use ChartType::*;
    match new.chart_type {
        Candles => candles(&mut dst.candles, &old.candles, &new.candles),
        HollowCandles => candles(&mut dst.hollow, &old.hollow, &new.hollow),
        HeikinAshi => candles(&mut dst.heikin_ashi, &old.heikin_ashi, &new.heikin_ashi),
        VolumeCandles => candles(
            &mut dst.volume_candles,
            &old.volume_candles,
            &new.volume_candles,
        ),
        Bars => bars(&mut dst.bars, &old.bars, &new.bars),
        HighLowBars => bars(&mut dst.high_low, &old.high_low, &new.high_low),
        Line => plot_line(&mut dst.line, &old.line, &new.line),
        LineWithMarkers => plot_line(&mut dst.line_markers, &old.line_markers, &new.line_markers),
        StepLine => plot_line(&mut dst.step_line, &old.step_line, &new.step_line),
        Area => {
            changed!(dst, old, new; area.source, area.line, area.width, area.top, area.bottom);
        }
        HlcArea => {
            changed!(dst, old, new; hlc_area.high_line, hlc_area.low_line, hlc_area.close_line,
                hlc_area.high_fill, hlc_area.low_fill, hlc_area.width);
        }
        Baseline => {
            changed!(dst, old, new; baseline.source, baseline.level_percent, baseline.top_line,
                baseline.bottom_line, baseline.top_fill, baseline.bottom_fill, baseline.width);
        }
        Columns => {
            changed!(dst, old, new; columns.source, columns.up, columns.down, columns.color_by_previous_close);
        }
        Renko => {
            changed!(dst, old, new; renko.source, renko.wicks);
            size(&mut dst.renko.size, &old.renko.size, &new.renko.size);
            candles(&mut dst.renko.candle, &old.renko.candle, &new.renko.candle);
        }
        Kagi => {
            changed!(dst, old, new; kagi.source, kagi.up, kagi.down, kagi.width);
            size(&mut dst.kagi.size, &old.kagi.size, &new.kagi.size);
        }
        LineBreak => {
            changed!(dst, old, new; line_break.lines);
            candles(
                &mut dst.line_break.candle,
                &old.line_break.candle,
                &new.line_break.candle,
            );
        }
        PointAndFigure => {
            changed!(dst, old, new; point_figure.reversal, point_figure.source, point_figure.up,
                point_figure.down, point_figure.outlines);
            size(
                &mut dst.point_figure.size,
                &old.point_figure.size,
                &new.point_figure.size,
            );
        }
        Range => {
            changed!(dst, old, new; range.look);
            size(&mut dst.range.size, &old.range.size, &new.range.size);
            candles(&mut dst.range.candle, &old.range.candle, &new.range.candle);
            bars(&mut dst.range.bars, &old.range.bars, &new.range.bars);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preferences() -> Preferences {
        Preferences {
            appearance: ChartAppearance::default(),
            indicators: IndicatorConfig::default(),
        }
    }

    #[test]
    fn individual_controls_preserve_other_settings_in_the_same_group() {
        let mut before = preferences();
        before.appearance.style.candles.up_wick = Some([9, 8, 7, 255]);
        before.appearance.canvas.status_line.market_session = false;
        let mut after = before.clone();
        after.appearance.style.candles.up_wick = None;
        after.appearance.canvas.status_line.market_session = true;
        after.appearance.canvas.status_line.title_format =
            crate::model::chart::canvas::TitleFormat::SymbolAndName;
        after.appearance.canvas.horizontal_grid.visible =
            !before.appearance.canvas.horizontal_grid.visible;
        after.appearance.canvas.margins.top = 45;
        after.indicators.ema_period = 34;
        after.indicators.profile.rows = 64;

        let mut target = before.clone();
        target.appearance.style.candles.down_wick = Some([4, 5, 6, 255]);
        target.appearance.style.other_type = Some(ChartType::Baseline);
        target.appearance.axis_decimals = Some(4);
        target.appearance.canvas.status_line.bar_change = false;
        target.appearance.canvas.horizontal_grid.color = Some([1, 2, 3, 255]);
        target.appearance.canvas.margins.bottom = 43;
        target.indicators.profile.width = 50;
        target.indicators.show_bollinger = true;
        target.indicators.hide_bollinger = true;
        let mut wanted = target.clone();
        wanted.appearance.style.candles.up_wick = None;
        wanted.appearance.canvas.status_line.market_session = true;
        wanted.appearance.canvas.status_line.title_format =
            crate::model::chart::canvas::TitleFormat::SymbolAndName;
        wanted.appearance.canvas.horizontal_grid.visible =
            after.appearance.canvas.horizontal_grid.visible;
        wanted.appearance.canvas.margins.top = 37;
        wanted.indicators.ema_period = 34;
        wanted.indicators.profile.rows = 64;
        target.edit(&before, &after, DataSource::Binance, "BTCUSDT", true);
        assert_eq!(target, wanted);
    }

    #[test]
    fn mixed_markets_only_adopt_supported_controls() {
        let before = preferences();
        let mut after = before.clone();
        after.appearance.style.chart_type = ChartType::VolumeCandles;
        after.indicators.show_volume = true;
        after.indicators.visible_volume_profile = true;
        after.indicators.show_ema = true;
        after.appearance.canvas.scale_left = true;
        let mut target = preferences();
        target.appearance.style.chart_type = ChartType::Line;
        target.indicators.hide_ema = true;
        target.indicators.hide_volume_profile = true;
        let mut wanted = target.clone();
        wanted.appearance.canvas.scale_left = true;
        wanted.indicators.show_ema = true;
        wanted.indicators.hide_ema = false;
        target.edit(&before, &after, DataSource::Binance, "BTCUSDT", false);
        assert_eq!(target, wanted, "no volume at the target interval");
        target.edit(&before, &after, DataSource::Binance, "BTCUSDT", true);
        assert_eq!(target.appearance.style.chart_type, ChartType::VolumeCandles);
        assert!(target.indicators.show_volume && target.indicators.visible_volume_profile);
        assert!(!target.indicators.hide_volume_profile);
        target.indicators.hide_ema = true;
        target.edit(&before, &after, DataSource::Binance, "BTCUSDT", true);
        assert!(
            target.indicators.hide_ema,
            "existing study keeps its eye state"
        );

        let mut gauge = preferences();
        gauge.edit(&before, &after, DataSource::CoinMarketCap, "BTC", false);
        assert_eq!(gauge.indicators, before.indicators);
        assert_eq!(gauge.appearance.style, before.appearance.style);
        assert!(gauge.appearance.canvas.scale_left);
    }

    #[test]
    fn an_edit_does_not_restyle_another_charts_inactive_type() {
        let before = preferences();
        let mut after = before.clone();
        after.appearance.style.candles.up_body = Some([8, 6, 4, 255]);
        let mut target = before.clone();
        target.appearance.style.chart_type = ChartType::Renko;
        target.appearance.style.candles.up_body = Some([255, 0, 0, 255]);
        let expected = target.clone();
        target.edit(&before, &after, DataSource::Alpaca, "AAPL", true);
        assert_eq!(target, expected);
    }

    #[test]
    fn event_switch_uses_the_destinations_market_and_canvas_reset_leaves_other_pages_alone() {
        let before = preferences();
        let mut after = before.clone();
        after.appearance.canvas.events.earnings = false;
        after.appearance.canvas.events.economic_on_stocks = true;
        let mut target = preferences();
        target.appearance.canvas.events.economic = false;
        target.edit(&before, &after, DataSource::Binance, "BTCUSDT", true);
        assert!(target.appearance.canvas.events.earnings);
        assert!(target.appearance.canvas.events.economic);
        assert!(!target.appearance.canvas.events.economic_on_stocks);

        let mut stock = preferences();
        stock.edit(&before, &after, DataSource::Alpaca, "AAPL", true);
        assert!(!stock.appearance.canvas.events.earnings);
        let canvas = &mut stock.appearance.canvas;
        canvas.status_line.market_session = false;
        canvas.ohlc_readout = false;
        canvas.scale_left = true;
        canvas.axis_plus = !canvas.axis_plus;
        let expected = *canvas;
        canvas.extended_price_label = !expected.extended_price_label;
        canvas.last_price_line = !expected.last_price_line;
        let before_reset = *canvas;
        canvas.vertical_grid.visible = !canvas.vertical_grid.visible;
        *canvas = canvas.canvas_defaults();
        assert_eq!(*canvas, before_reset);
        canvas.reset_axis_marks(true);
        assert_eq!(canvas.last_price_line, before_reset.last_price_line);
        canvas.reset_axis_marks(false);
        assert_eq!(*canvas, expected);
    }
}
