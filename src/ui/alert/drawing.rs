//! Freeze a drawing using the chart's own time mapping. A chart's price
//! pane, never a script's value axis, supplies the prices to be watched.
use crate::model::alert::watch::{Axis, Measure};
use crate::model::fib::style::FibStyle;
use crate::model::{Drawing, Tool, fib};
use crate::ui::drawing::render::TimeIndex;
use local_charts_alert_core::price::Line;
use local_charts_market_core::{Timeframe, market::session::SessionMode};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Level {
    pub measure: Measure,
    pub axis: Option<Axis>,
    /// A stable, positive reference for the condition. Evaluation always
    /// projects the line at the observation's own time.
    pub reference: f64,
    pub ratio: Option<f64>,
}

pub(in crate::ui) fn supports(drawing: &Drawing) -> bool {
    if drawing.pane().is_some() {
        return false;
    }
    match drawing.tool() {
        Some(
            Tool::TrendLine
            | Tool::Ray
            | Tool::ExtendedLine
            | Tool::InfoLine
            | Tool::ParallelChannel
            | Tool::FibChannel
            | Tool::FibRetracement
            | Tool::FibExtension,
        ) => {
            let points = drawing.anchors();
            points.len() >= 2
                && points.iter().all(|p| p.is_finite())
                && (matches!(
                    drawing.tool(),
                    Some(Tool::FibRetracement | Tool::FibExtension)
                ) || points[0].time_ms != points[1].time_ms)
        }
        _ => false,
    }
}

pub(in crate::ui) fn levels(
    drawing: &Drawing,
    times: &TimeIndex<'_>,
    interval: Timeframe,
    logarithmic: bool,
) -> Vec<Level> {
    if !supports(drawing) {
        return vec![];
    }
    let (Some(tool), Some(style)) = (drawing.tool(), drawing.style()) else {
        return vec![];
    };
    let points = drawing.anchors();
    let (a, b) = (points[0], points[1]);
    let fib = style.fib.or_else(|| FibStyle::for_tool(tool));
    if matches!(tool, Tool::FibRetracement | Tool::FibExtension) {
        let Some(settings) = fib else {
            return vec![];
        };
        let (start, end) = if settings.reverse {
            (b.price, a.price)
        } else {
            (a.price, b.price)
        };
        let log = settings.log_levels && logarithmic;
        return settings
            .levels
            .active()
            .filter_map(|row| {
                let ratio = f64::from(row.ratio);
                let level = if tool == Tool::FibRetracement {
                    fib::retracement_price(start, end, ratio, log)?
                } else {
                    fib::extension_price(start, end, points.get(2)?.price, ratio, log)?
                };
                Some(Level {
                    measure: Measure::Fibonacci { level, ratio },
                    axis: None,
                    reference: level,
                    ratio: Some(ratio),
                })
            })
            .collect();
    }
    let Some(last) = times.bars().last() else {
        return vec![];
    };
    let index = |time| times.index_of(time) - (times.len() - 1) as f64;
    let axis = Axis {
        origin_ms: last.open_time,
        interval,
        session: SessionMode::Regular,
        from: index(a.time_ms),
        to: index(b.time_ms),
        logarithmic,
        average_ms: times.average_if_unclocked(),
    };
    if axis.from == axis.to || logarithmic && points.iter().any(|p| p.price <= 0.) {
        return vec![];
    }
    let scaled = |p: f64| if logarithmic { p.ln() } else { p };
    let line = Line {
        start_ms: a.time_ms,
        end_ms: b.time_ms,
        start: scaled(a.price),
        end: scaled(b.price),
        offset: 0.,
    };
    let Some(third) = points.get(2) else {
        return vec![Level {
            measure: Measure::Trend(line),
            axis: Some(axis),
            reference: a.price,
            ratio: None,
        }];
    };
    let at = (index(third.time_ms) - axis.from) / (axis.to - axis.from);
    let Some(projected) = line.at_fraction(at) else {
        return vec![];
    };
    let offset = scaled(third.price) - projected;
    let ratios: Vec<f64> = if tool == Tool::FibChannel {
        fib.into_iter()
            .flat_map(|s| {
                s.levels
                    .active()
                    .map(|l| f64::from(l.ratio))
                    .collect::<Vec<_>>()
            })
            .collect()
    } else {
        let mut rows = vec![0., 1.];
        if style.middle_line.enabled {
            rows.push(0.5);
        }
        for row in style.channel_levels.iter().filter(|l| l.line.enabled) {
            let ratio = f64::from(row.ratio);
            if !rows.contains(&ratio) {
                rows.push(ratio);
            }
        }
        rows
    };
    ratios
        .into_iter()
        .filter_map(|ratio| {
            let line = Line {
                offset: offset * ratio,
                ..line
            };
            let value = line.at_fraction(0.)?;
            let reference = if logarithmic { value.exp() } else { value };
            reference.is_finite().then_some(Level {
                measure: Measure::Channel(line),
                axis: Some(axis),
                reference,
                ratio: Some(ratio),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        Anchor,
        alert::{AlertAsset, AlertCondition, PriceAlert},
    };
    use crate::ui::alert::editor::PriceAlertEditorState;
    use local_charts_market_core::{DataSource, InstrumentId, Kline, market::bucket::Calendar};

    const FRAME: Timeframe = Timeframe::MINUTE_1;

    fn anchor(time_ms: i64, price: f64) -> Anchor {
        Anchor { time_ms, price }
    }
    fn bar(open_time: i64) -> Kline {
        Kline {
            open_time,
            close_time: open_time + 59_999,
            open: 100.,
            high: 101.,
            low: 90.,
            close: 99.,
            volume: 50.,
        }
    }

    fn save(row: Level, asset: &AlertAsset, now: i64) -> PriceAlert {
        let mut state = PriceAlertEditorState::new(asset.clone(), None);
        state.select_drawing(vec![row]);
        let alert = state.draft.result(now).unwrap();
        assert!(matches!(alert.condition, AlertCondition::Crosses { .. }));
        serde_json::from_slice(&serde_json::to_vec(&alert).unwrap()).unwrap()
    }

    #[test]
    fn a_saved_trend_counts_slots_across_halts_and_the_weekend_even_after_an_interval_change() {
        let asset = AlertAsset::new(InstrumentId::new(DataSource::Ibkr, "AAPL"), "AAPL", "Apple");
        // Friday and Monday at the New York close/open. The chart also
        // missed a print between the first two anchors.
        let day = local_charts_market_core::calendar::days_from_civil(2026, 12, 18) * 86_400_000;
        let friday = day + 21 * 3_600_000 - 60_000;
        let monday = day + 3 * 86_400_000 + 14 * 3_600_000 + 30 * 60_000;
        let bars = [bar(friday - 120_000), bar(friday)];
        let calendar = Calendar {
            grid: asset.instrument.venue_symbol().grid(),
            timeframe: FRAME,
        };
        let times = TimeIndex::new(&bars, Some(calendar));
        let tool = Tool::TrendLine;
        let drawing = Drawing::build(
            tool,
            10,
            &[anchor(friday - 120_000, 90.), anchor(friday, 100.)],
            tool.default_style(),
        )
        .unwrap();
        let row = levels(&drawing, &times, FRAME, false).pop().unwrap();
        let mut alert = save(row, &asset, friday);
        alert.watch.timeframe = Timeframe::HOUR_1;
        assert_eq!(alert.level_at(friday), Some(100.));
        assert_eq!(alert.level_at(monday), Some(110.));
        assert_eq!(alert.level_at(monday + 60_000), Some(120.));
    }

    #[test]
    fn channel_edges_middle_and_logarithmic_offsets_use_the_third_point() {
        let asset = AlertAsset::new(InstrumentId::new(DataSource::Binance, "BTCUSDT"), "BTC", "");
        let bars = [bar(0), bar(60_000)];
        let times = TimeIndex::new(&bars, None);
        let tool = Tool::ParallelChannel;
        let points = [anchor(0, 100.), anchor(60_000, 200.), anchor(0, 150.)];
        let drawing = Drawing::build(tool, 9, &points, tool.default_style()).unwrap();
        let linear = levels(&drawing, &times, FRAME, false);
        let at = |r: f64| {
            save(
                linear.iter().find(|v| v.ratio == Some(r)).unwrap().clone(),
                &asset,
                60_000,
            )
            .level_at(120_000)
            .unwrap()
        };
        assert_eq!([at(0.), at(0.5), at(1.)], [300., 325., 350.]);
        let logarithmic = levels(&drawing, &times, FRAME, true);
        let upper = save(logarithmic[1].clone(), &asset, 60_000);
        assert!((upper.level_at(120_000).unwrap() - 600.).abs() < 1e-8);
        let vertical = Drawing::build(
            tool,
            10,
            &[anchor(0, 1.), anchor(0, 2.), anchor(60_000, 3.)],
            tool.default_style(),
        )
        .unwrap();
        assert!(!supports(&vertical));
    }

    #[test]
    fn reversed_fibonacci_uses_the_visible_levels_and_the_charts_log_switch() {
        let asset = AlertAsset::new(InstrumentId::new(DataSource::Binance, "BTCUSDT"), "BTC", "");
        let times = TimeIndex::new(&[], None);
        let tool = Tool::FibRetracement;
        let mut style = tool.default_style();
        let mut settings = FibStyle::for_tool(tool).unwrap();
        settings.reverse = true;
        settings.log_levels = true;
        for level in settings.levels.as_mut_slice() {
            level.enabled = level.ratio == 0.5 || level.ratio == 0.;
        }
        style.fib = Some(settings);
        let drawing =
            Drawing::build(tool, 8, &[anchor(0, 100.), anchor(60_000, 400.)], style).unwrap();
        let candidates = levels(&drawing, &times, FRAME, true);
        assert_eq!(candidates.len(), 2);
        for row in candidates {
            let expected = if row.ratio == Some(0.5) { 200. } else { 100. };
            let level = save(row, &asset, 60_000).level_at(600_000).unwrap();
            assert!((level - expected).abs() < 1e-8);
        }
    }
}
