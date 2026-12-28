//! Chart controls and data shared by the compact report and Pine Studio.
//! These read the completed run only. Equity is sampled at each bar close.
//! Realized P&L changes at a trade close and never includes the open position.
use super::report::{PineReportFormat as Format, tint};
use crate::i18n::tr;
use crate::ui::{kit, theme};
use eframe::egui::{RichText, Ui};
use local_charts_pine::strategy::StrategyReport;

const POINT_LIMIT: usize = 400;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Metric {
    #[default]
    Equity,
    Closed,
    Drawdown,
}

impl Metric {
    fn title(self) -> &'static str {
        match self {
            Self::Equity => tr!("Equity"),
            Self::Closed => tr!("Cumulative P&L"),
            Self::Drawdown => tr!("Drawdown"),
        }
    }

    fn available(self, report: &StrategyReport) -> bool {
        match self {
            Self::Closed => !report.trades.is_empty(),
            Self::Equity | Self::Drawdown => !report.equity.is_empty(),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Choice {
    metric: Metric,
    percent: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Point {
    pub step: usize,
    pub value: f64,
}

pub(crate) struct Curve {
    choice: Choice,
    pub baseline: f64,
    pub low: f64,
    pub high: f64,
    pub points: Vec<Point>,
    pub last: Point,
}

impl Curve {
    pub fn reading(&self, value: f64) -> String {
        if self.choice.percent {
            Format::percent(value / 100.0, true)
        } else if self.choice.metric == Metric::Equity {
            Format::money(value)
        } else {
            Format::signed_money(value)
        }
    }

    pub fn step_label(&self, report: &StrategyReport, step: usize) -> String {
        match (self.choice.metric, step) {
            (_, 0) => tr!("Start").to_owned(),
            (Metric::Closed, _) => tr!("Trade {trade}", trade = report.trades[step - 1].id),
            _ => tr!("Bar {bar}", bar = step - 1),
        }
    }

    /// Read a point actually drawn. Do not invent an intermediate bar's result.
    pub fn nearest(&self, step: usize) -> Point {
        self.points
            .iter()
            .min_by_key(|point| point.step.abs_diff(step))
            .copied()
            .unwrap_or(self.last)
    }
}

pub(crate) fn available(report: &StrategyReport) -> bool {
    !report.equity.is_empty() || !report.trades.is_empty()
}

/// The current report owns the control state. A missing series is never offered.
/// A script without an equity history can still report its closed trades.
pub(crate) fn controls(ui: &mut Ui, report: &StrategyReport) -> Option<Curve> {
    let id = ui.scope_id().with("performance-curve");
    let mut choice: Choice = ui.data(|data| data.get_temp(id)).unwrap_or_default();
    let options = [Metric::Equity, Metric::Closed, Metric::Drawdown]
        .into_iter()
        .filter(|metric| metric.available(report))
        .map(|metric| kit::Segment::new(metric, metric.title()))
        .collect::<Vec<_>>();
    if !choice.metric.available(report) {
        choice.metric = options.first()?.value;
    }
    let currency = report.settings.account_currency(tr!("Amount"));
    if options.len() > 1 {
        if kit::segments_width(ui, &options) <= ui.available_width() {
            if let Some(next) = kit::segments(ui, id.with("series"), &options, choice.metric, true)
            {
                choice.metric = next;
            }
        } else {
            let labels: Vec<_> = options
                .iter()
                .map(|option| option.label.to_owned())
                .collect();
            let selected = options
                .iter()
                .position(|option| option.value == choice.metric)?;
            let width = ui.available_width();
            if let Some(next) = kit::menu_picker(ui, width, &labels, selected, true) {
                choice.metric = options[next].value;
            }
        }
    } else {
        ui.label(RichText::new(choice.metric.title()).color(theme::text_secondary()));
    }
    if !report.settings.initial_capital.is_finite() || report.settings.initial_capital <= 0.0 {
        choice.percent = false;
    }
    let curve = ui
        .horizontal_wrapped(|ui| {
            if report.settings.initial_capital.is_finite() && report.settings.initial_capital > 0.0
            {
                kit::segmented(
                    ui,
                    id.with("unit"),
                    &[(false, currency), (true, "%")],
                    &mut choice.percent,
                );
            } else {
                ui.label(currency);
            }
            let curve = series(report, choice);
            if let Some(curve) = &curve {
                ui.label(
                    RichText::new(curve.reading(curve.last.value))
                        .strong()
                        .color(tint(
                            curve.last.value - curve.baseline,
                            theme::text_primary(),
                        )),
                );
            } else {
                ui.label(tr!("No data available"));
            }
            curve
        })
        .inner;
    ui.data_mut(|data| data.insert_temp(id, choice));
    curve
}

fn series(report: &StrategyReport, choice: Choice) -> Option<Curve> {
    let capital = report.settings.initial_capital;
    if !capital.is_finite()
        || (choice.percent && capital <= 0.0)
        || !choice.metric.available(report)
    {
        return None;
    }
    let baseline = if choice.metric == Metric::Equity && !choice.percent {
        capital
    } else {
        0.0
    };
    let count = if choice.metric == Metric::Closed {
        report.trades.len()
    } else {
        report.equity.len()
    };
    let mut peak = capital;
    let mut total = 0.;
    let mut low = baseline;
    let mut high = baseline;
    let mut points = Vec::with_capacity((count + 1).min(POINT_LIMIT));
    points.push(Point {
        step: 0,
        value: baseline,
    });
    // Compute the running peak and cumulative net profit before sampling. A brief
    // loss or peak must survive even when many bars share one pixel column.
    let buckets = (POINT_LIMIT - 2) / 2;
    let bucket_size = if count < POINT_LIMIT {
        1
    } else {
        (count - 1).div_ceil(buckets)
    };
    let mut extremes: Option<(Point, Point)> = None;
    let mut last = points[0];
    for step in 1..=count {
        let (amount, reference) = match choice.metric {
            Metric::Equity => {
                let value = report.equity[step - 1];
                (
                    if choice.percent {
                        value - capital
                    } else {
                        value
                    },
                    capital,
                )
            }
            Metric::Closed => {
                total += report.trades[step - 1].profit;
                (total, capital)
            }
            Metric::Drawdown => {
                let value = report.equity[step - 1];
                peak = peak.max(value);
                (value - peak, peak)
            }
        };
        let value = if choice.percent {
            amount / reference * 100.0
        } else {
            amount
        };
        if !value.is_finite() {
            return None;
        }
        low = low.min(value);
        high = high.max(value);
        last = Point { step, value };
        if step == count {
            points.push(last);
            break;
        }
        let (min, max) = extremes.get_or_insert((last, last));
        if value < min.value {
            *min = last;
        }
        if value >= max.value {
            *max = last;
        }
        if step % bucket_size == 0 || step == count - 1 {
            let (a, b) = if min.step <= max.step {
                (*min, *max)
            } else {
                (*max, *min)
            };
            points.push(a);
            if a.step != b.step {
                points.push(b);
            }
            extremes = None;
        }
    }
    (high - low).is_finite().then_some(Curve {
        choice,
        baseline,
        low,
        high,
        points,
        last,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_pine::strategy::{StrategySettings, Trade};

    fn sample() -> StrategyReport {
        StrategyReport {
            settings: StrategySettings {
                initial_capital: 100.,
                ..Default::default()
            },
            trades: [10., -4.]
                .into_iter()
                .enumerate()
                .map(|(id, profit)| Trade {
                    id: id + 1,
                    profit,
                    ..Default::default()
                })
                .collect(),
            open_trades: Vec::new(),
            equity: vec![125., 100., 108.],
            open_profit: 2.,
            chart: crate::model::ChartKind::Renko,
        }
    }
    fn curve(report: &StrategyReport, metric: Metric, percent: bool) -> Curve {
        series(report, Choice { metric, percent }).unwrap()
    }
    #[test]
    fn realized_returns_and_peak_drawdown_use_different_denominators() {
        let mut report = sample();
        let realized = curve(&report, Metric::Closed, false);
        assert_eq!(
            realized.last,
            Point {
                step: 2,
                value: report.net_profit()
            }
        );
        assert_eq!(realized.points[1].value, 10.);
        assert_eq!(curve(&report, Metric::Equity, false).last.value, 108.);
        assert_eq!(curve(&report, Metric::Equity, true).last.value, 8.);
        assert_eq!(curve(&report, Metric::Closed, true).last.value, 6.);
        assert_eq!(curve(&report, Metric::Drawdown, false).low, -25.);
        assert_eq!(curve(&report, Metric::Drawdown, true).low, -20.);
        report.equity = vec![75., -10.];
        assert!((curve(&report, Metric::Drawdown, true).low + 110.).abs() < 1e-8);
        report.equity.clear();
        assert!(!Metric::Equity.available(&report));
        assert!(!Metric::Drawdown.available(&report));
        assert_eq!(curve(&report, Metric::Closed, false).last.value, 6.);
    }

    #[test]
    fn bounded_sampling_keeps_endpoints_and_a_one_bar_peak_and_loss() {
        let mut report = sample();
        report.equity = vec![100.; 99_000];
        report.equity[152] = 500.;
        report.equity[153] = 20.;
        let equity = curve(&report, Metric::Equity, false);
        let drawdown = curve(&report, Metric::Drawdown, true);
        for data in [&equity, &drawdown] {
            assert!(data.points.len() <= POINT_LIMIT);
            assert!(
                data.points
                    .windows(2)
                    .all(|pair| pair[0].step < pair[1].step)
            );
            assert_eq!(data.points[0].step, 0);
            assert_eq!(data.last.step, report.equity.len());
            assert_eq!(data.points.last(), Some(&data.last));
        }
        assert_eq!(equity.nearest(153).value, 500.);
        assert_eq!(equity.nearest(154).value, 20.);
        assert_eq!(drawdown.nearest(154).value, -96.);
    }
}
