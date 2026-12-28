//! Optional price levels are annotations only. They never change the price of a
//! bar, trigger a study or open a quote stream from the painter.
use super::frame::FrameData;
use super::overlays::{AxisLabel, AxisTag};
use super::*;
use crate::i18n::tr_c;
use crate::model::chart::kind::LineDash;
use crate::model::labels;
use local_charts_market_core::market::session;

#[derive(Clone, Copy)]
pub(super) struct Level {
    pub price: f64,
    pub label: bool,
    line: bool,
    name: &'static str,
    ink: Color32,
    delayed: bool,
}

/// A daily reference needs an actual completed session. Never substitute the prior
/// minute, a weekly/monthly close or an extended candle spanning the closing bell. A day that
/// holds the extended hours closes at 20:00, which is no regular close either.
pub(super) fn previous_bar_close(
    candles: &[Kline],
    timeframe: Timeframe,
    grid: Grid,
    us_stock: bool,
) -> Option<f64> {
    let last = candles.last()?;
    if grid == Grid::UsExtendedDays {
        return None;
    }
    if timeframe == Timeframe::DAY_1 && !us_stock {
        return candles
            .get(candles.len().checked_sub(2)?)
            .map(|bar| bar.close);
    }
    if !us_stock || !(timeframe == Timeframe::DAY_1 || timeframe.is_intraday()) {
        return None;
    }
    let day = if timeframe.is_intraday() {
        grid.session_day(last.open_time)
    } else {
        session::bar_day(last.open_time)
    };
    let end = session::traded_until(session::open_ms(day) - 1);
    let index = candles.partition_point(|bar| bar.open_time < end);
    let bar = candles.get(index.checked_sub(1)?)?;
    let matches = if timeframe == Timeframe::DAY_1 {
        session::bar_day(bar.open_time) == session::local_day(end)
    } else {
        let bar_end = bar.close_time.saturating_add(1);
        session::is_trading(bar.open_time)
            && (bar_end == end || (grid == Grid::UsEquities && bar_end > end))
    };
    matches.then_some(bar.close)
}

impl ChartCard {
    /// Use the same extremes as the plotted series. A line has only its
    /// selected source, while a candle includes its wicks.
    fn visible_extremes(&self, shown: &[Kline], chart_type: ChartType) -> Option<(f64, f64)> {
        let (low, high) = self.value_range(shown, chart_type);
        (low <= high).then_some((high, low))
    }

    pub(super) fn price_levels(
        &self,
        data: &FrameData<'_>,
        shown: &[Kline],
        style: &CanvasStyle,
    ) -> [Option<Level>; 6] {
        let mut levels = [None; 6];
        if (style.extended_price_label || style.extended_price_line)
            && let Some(ext) = data.extended
        {
            levels[0] = Some(Level {
                price: ext.price,
                name: labels::extended_tag(ext.session),
                ink: theme::extended_session(ext.session),
                label: style.extended_price_label,
                line: style.extended_price_line,
                delayed: data.delay.is_some(),
            });
        }
        if (style.bid_ask_label || style.bid_ask_line)
            && let Some(snapshot) = data.broker_levels
        {
            let side = |price, name, ink| Level {
                price,
                name,
                ink,
                label: style.bid_ask_label,
                line: style.bid_ask_line,
                delayed: snapshot.delivery.kind.is_delayed(),
            };
            levels[1] = snapshot
                .bid
                .map(|value| side(value, tr!("Bid"), theme::up()));
            levels[2] = snapshot
                .ask
                .map(|value| side(value, tr_c!("order book", "Ask"), theme::down()));
        }
        if style.previous_close_label || style.previous_close_line {
            let previous = if data.source == DataSource::Ibkr {
                data.broker_levels
                    .and_then(|snapshot| snapshot.previous_close)
            } else {
                data.extended
                    .and_then(|ext| match ext.session {
                        local_charts_market_core::market::quote::ExtendedSession::Post => {
                            ext.previous_close
                        }
                        _ => Some(ext.regular_close),
                    })
                    .or_else(|| {
                        previous_bar_close(
                            data.candles,
                            self.timeframe?,
                            self.grid(data.symbol, data.source),
                            data.source.is_us_stock(data.symbol),
                        )
                    })
            };
            levels[3] = previous.map(|price| Level {
                price,
                name: tr!("Previous close"),
                ink: style.text_color,
                label: style.previous_close_label,
                line: style.previous_close_line,
                delayed: data
                    .broker_levels
                    .is_some_and(|snapshot| snapshot.delivery.kind.is_delayed()),
            });
        }
        if (style.high_low_label || style.high_low_line)
            && let Some((high, low)) = self.visible_extremes(shown, data.chart_type)
        {
            let colors = self.bar_colors(data.chart_type);
            let edge = |price, name, ink| Level {
                price,
                name,
                ink,
                label: style.high_low_label,
                line: style.high_low_line,
                delayed: false,
            };
            levels[4] = Some(edge(high, tr!("High"), colors.up));
            levels[5] = Some(edge(low, tr!("Low"), colors.down));
        }
        levels
    }

    pub(super) fn draw_levels(
        &self,
        painter: &egui::Painter,
        plot: Rect,
        scale: &PriceScale,
        levels: [Option<Level>; 6],
        room: usize,
    ) -> Vec<AxisTag<AxisLabel>> {
        let mut tags = Vec::new();
        for level in levels.into_iter().flatten() {
            if !level.price.is_finite() {
                continue;
            }
            let y = scale.y(level.price);
            if !plot.y_range().contains(y) || (level.delayed && tags.len() >= room) {
                continue;
            }
            if level.line {
                canvas::horizontal(
                    painter,
                    (plot.left(), plot.right()),
                    y,
                    canvas::LineStyle {
                        stroke: Stroke::new(1.0, level.ink.gamma_multiply(0.65)),
                        dash: LineDash::Dotted,
                    },
                );
            }
            if level.label && tags.len() < room {
                tags.push((
                    y,
                    level.ink,
                    AxisLabel::Named {
                        price: Some(scale.tag_label(self.price_format(), level.price)),
                        name: level.name.to_owned(),
                        delayed: level.delayed,
                    },
                ));
            } else if level.line && level.delayed {
                // A line without its price must still disclose a delayed source.
                tags.push((
                    y,
                    theme::ORANGE,
                    AxisLabel::Price(labels::delay_badge().to_owned()),
                ));
            }
        }
        tags
    }
}

#[cfg(test)]
mod tests {
    use super::super::canvas_tests::Harness;
    use super::*;
    use crate::model::ChartCanvas;
    use local_charts_market_core::market::quote::{ExtendedSession, MarketDataKind, QuoteDelivery};

    fn bar(open_time: i64, price: f64) -> Kline {
        Kline {
            open_time,
            close_time: open_time + 59_999,
            open: price,
            high: price + 1.0,
            low: price - 1.0,
            close: price,
            volume: 1.0,
        }
    }

    #[test]
    fn visible_extremes_exclude_hidden_bars_and_invalid_values() {
        let bars = [
            bar(0, 300.0),
            bar(1, 5.0),
            bar(2, f64::NAN),
            bar(3, 8.0),
            bar(4, 1.0),
        ];
        let card = ChartCard::default();
        let visible_extremes = |shown: &[Kline]| card.visible_extremes(shown, ChartType::Candles);
        assert_eq!(visible_extremes(&bars[1..4]), Some((9.0, 4.0)));
        assert!(visible_extremes(&[]).is_none());
        assert!(visible_extremes(&bars[2..3]).is_none());
    }

    #[test]
    fn previous_close_selects_the_prior_regular_session_across_a_weekend() {
        let friday = 20_770;
        let bell = session::close_ms(friday);
        let monday = session::open_ms(friday + 3);
        let mut bars = [
            bar(bell - 60_000, 101.0),
            bar(bell + 60_000, 103.0),
            bar(monday, 110.0),
            bar(monday + 60_000, 112.0),
        ];
        let previous =
            |bars: &[Kline]| previous_bar_close(bars, Timeframe::MINUTE_1, Grid::UsExtended, true);
        assert_eq!(previous(&bars), Some(101.0));
        assert_eq!(previous(&bars[1..]), None);
        bars[0].close_time += 60_000;
        assert_eq!(previous(&bars), None, "a mixed regular/after-hours candle");
        let daily = [
            bar(session::midnight_ms(friday), 101.0),
            bar(session::midnight_ms(friday + 3), 112.0),
        ];
        assert_eq!(
            previous_bar_close(&daily, Timeframe::DAY_1, Grid::UsEquities, true),
            Some(101.0)
        );
        assert_eq!(
            previous_bar_close(&daily, Timeframe::WEEK_1, Grid::UsEquities, true),
            None
        );
        assert_eq!(
            previous_bar_close(&daily, Timeframe::DAY_1, Grid::UsExtendedDays, true),
            None,
            "a close at 20:00"
        );
    }

    /// The broker's close has no date, so by itself it never says what a day that holds the
    /// extended hours has changed by.
    #[test]
    fn an_extended_days_change_is_counted_only_from_a_dated_close() {
        let mut canvas = ChartCanvas::default();
        canvas.status_line.day_change = true;
        let mut rig = Harness::new(canvas);
        rig.source = DataSource::Ibkr;
        rig.symbol = "AAPL";
        rig.card.set_timeframe(Timeframe::DAY_1);
        rig.card.set_session(SessionMode::ExtendedDays);
        let monday = 20_801;
        rig.candles = vec![
            bar((monday - 3) * 86_400_000, 100.0),
            bar(monday * 86_400_000, 110.0),
        ];
        rig.card.set_broker_levels(BrokerLevels::new(
            None,
            None,
            Some(88.0),
            QuoteDelivery {
                kind: MarketDataKind::Realtime,
                received_at_ms: session::close_ms(monday) + 60_000,
            },
        ));
        let reads = |rig: &mut Harness, percent: &str| {
            let (drawn, _) = rig.draw();
            drawn
                .texts
                .iter()
                .any(|(_, text, _)| text.contains(percent))
        };
        assert!(!reads(&mut rig, "25.00%"), "88 can be today's own close");
        rig.card.set_day_reference(Some((monday, 88.0)));
        assert!(
            !reads(&mut rig, "25.00%"),
            "Friday never traded at 88: a split has restated one of the two"
        );
        rig.candles[0].low = 87.0;
        assert!(reads(&mut rig, "25.00%"));
        // Friday is not on the chart to hold the close against.
        let friday = rig.candles.remove(0);
        assert!(!reads(&mut rig, "25.00%"));
        rig.candles.insert(0, friday);
        // The next day's candle, or a reference of an earlier one, spans two sessions.
        rig.card.set_day_reference(Some((monday - 3, 88.0)));
        assert!(!reads(&mut rig, "25.00%"));
    }

    #[test]
    fn optional_tags_keep_their_identity_and_disclose_delayed_sides() {
        let mut rig = Harness::new(ChartCanvas {
            bid_ask_label: true,
            previous_close_label: true,
            high_low_label: true,
            ..ChartCanvas::default()
        });
        rig.source = DataSource::Ibkr;
        rig.symbol = "AAPL";
        let price = rig.candles.last().unwrap().close;
        rig.card.set_broker_levels(BrokerLevels::new(
            Some(price),
            Some(price),
            Some(price),
            QuoteDelivery {
                kind: MarketDataKind::Delayed,
                received_at_ms: 1_794_580_200_000,
            },
        ));
        let (drawn, _) = rig.draw();
        for label in ["Bid", "Ask", "Previous close", "High", "Low", "D"] {
            assert!(
                drawn.texts.iter().any(|(_, text, _)| text == label),
                "{label}"
            );
        }
        let canvas = &mut rig.card.appearance_mut().canvas;
        canvas.bid_ask_label = false;
        canvas.bid_ask_line = true;
        canvas.previous_close_label = false;
        canvas.high_low_label = false;
        let (drawn, _) = rig.draw();
        assert!(
            drawn
                .texts
                .iter()
                .all(|(_, text, _)| text != "Bid" && text != "Ask")
        );
        assert!(drawn.texts.iter().any(|(_, text, _)| text == "D"));
        rig.card.set_series_cutoff(Some(1));
        assert!(rig.card.shown_broker_levels().is_none());
    }

    #[test]
    fn the_extended_tag_and_line_are_independent_of_the_last_price() {
        let mut rig = Harness::new(ChartCanvas::default());
        let price = rig.candles.last().unwrap().close;
        rig.card.set_extended_quote(Some(ExtendedQuote {
            session: ExtendedSession::Post,
            price,
            timestamp_ms: 0,
            regular_close: price,
            previous_close: None,
            regular_close_ms: 0,
        }));
        for (line, label) in [(false, true), (true, false), (false, false)] {
            let canvas = &mut rig.card.appearance_mut().canvas;
            canvas.extended_price_label = label;
            canvas.extended_price_line = line;
            assert_eq!(rig.card.shown_extended_quote().is_some(), line || label);
            let (drawn, _) = rig.draw();
            assert_eq!(drawn.texts.iter().any(|(_, text, _)| text == "Post"), label);
        }
    }
}
