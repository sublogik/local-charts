//! Get the editable plot rows for built-in study settings before a chart is open.
//! Only code shipped in this catalog runs. The feed is a deterministic local sample
//! and never falls through to a user's broker, keychain or account.
use crate::model::pine::instance::PineInstance;
use crate::model::study_templates::known_source;
use crate::store::scripts::registry::LibraryRegistry;
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::market::session::{self, SessionMode};
use local_charts_market_core::{DataSource, Kline, Timeframe};
use local_charts_pine::compiler::{
    compile,
    program::{SymbolInfo, VisualOutput},
};
use local_charts_pine::outputs::style_overrides::{StyleRow, style_rows};
use local_charts_pine::runtime::session::Session;
use local_charts_pine::runtime::support::{SecurityDataProvider, SecurityKey};
use local_charts_pine::syntax::token::Limits;
use local_charts_pine::time::bucket::timeframe_of;

fn candles(tf: Timeframe) -> Vec<Kline> {
    let end = local_charts_market_core::calendar::days_from_civil(2024, 6, 1) * 86_400_000;
    let offset = if tf == Timeframe::MONTH_1 { 400 } else { 290 };
    let mut at = Grid::UsEquities.bucket_start_ms(tf, end - tf.nominal_ms() * offset);
    let mut series = vec![];
    while at < end {
        let next = Grid::UsEquities.next_bucket_start_ms(tf, at);
        if tf != Timeframe::DAY_1 || session::is_trading_day(at / 86_400_000) {
            let i = series.len() as f64;
            let open = 100.0 + i * 0.04 + (i * 0.14).sin() * 3.0;
            let close = open + (i * 0.43).cos();
            series.push(Kline {
                open_time: at,
                close_time: next - 1,
                open,
                close,
                high: open.max(close) + 1.0,
                low: open.min(close) - 0.8,
                volume: 1000.0 + 300.0 * (i * 0.35).cos(),
            });
        }
        at = next;
    }
    series
}

struct Sample;
impl SecurityDataProvider for Sample {
    fn grid(&self, _: &str) -> Grid {
        Grid::UsEquities
    }
    fn candles(&self, key: &SecurityKey) -> Option<Vec<Kline>> {
        let tf = timeframe_of(key.interval)?;
        matches!(
            tf,
            Timeframe::DAY_1 | Timeframe::WEEK_1 | Timeframe::MONTH_1
        )
        .then(|| candles(tf))
    }
}

fn run(instance: &PineInstance, bars: &[Kline]) -> Option<VisualOutput> {
    if !known_source(&instance.source) {
        return None;
    }
    let program = compile(&instance.source, Limits::default(), &LibraryRegistry);
    if !program.is_valid() {
        return None;
    }
    let symbol = SymbolInfo::of_market(DataSource::Ibkr, "SAMPLE", SessionMode::Regular);
    let mut session = Session::new(
        program,
        instance.input_values(),
        Limits::default(),
        None,
        symbol,
        Some(Box::new(Sample)),
        None,
    );
    session.configured_timeframe = Some(Timeframe::DAY_1);
    session.load_history(bars, None, None).ok()?;
    Some(session.output())
}

pub(super) fn rows(instance: &PineInstance) -> Vec<StyleRow> {
    run(instance, &candles(Timeframe::DAY_1)).map_or_else(Vec::new, |out| style_rows(&out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::study_templates::library;
    #[test]
    fn each_shipped_study_has_offline_style_controls() {
        let mut failures = vec![];
        for item in library() {
            if rows(&item.instance()).is_empty() {
                failures.push(item.code)
            }
        }
        assert!(failures.is_empty(), "{failures:?}");
        let custom = PineInstance::new(1, None, "Custom", "indicator(\"Other\")\nplot(close)");
        assert!(rows(&custom).is_empty());
    }
    #[test]
    fn independent_calculations_agree_with_the_starter_plots() {
        let bars = candles(Timeframe::DAY_1);
        let n = bars.len();
        let plot = |key: &str| {
            let item = library().into_iter().find(|s| s.code == key).unwrap();
            let out = run(&item.instance(), &bars).unwrap();
            out.plots
                .iter()
                .map(|p| {
                    p.values
                        .iter()
                        .next_back()
                        .flatten()
                        .unwrap_or_else(|| panic!("no {key} value"))
                })
                .collect::<Vec<_>>()
        };
        let close = |end: usize, len: usize| {
            bars[end - len..end].iter().map(|b| b.close).sum::<f64>() / len as f64
        };
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-6, "{a} vs {b}");
        let osc = |i| close(i, 3) - close(i, 10);
        let raschke = plot("lbr");
        near(raschke[0], osc(n));
        near(raschke[1], (n - 15..=n).map(osc).sum::<f64>() / 16.0);
        let channel = plot("channel");
        let prior = &bars[n - 21..n - 1];
        near(
            channel[0],
            prior
                .iter()
                .map(|b| b.high)
                .fold(f64::NEG_INFINITY, f64::max),
        );
        near(
            channel[2],
            prior.iter().map(|b| b.low).fold(f64::INFINITY, f64::min),
        );
        let bands = plot("bands");
        let mid = close(n, 20);
        let sigma = (bars[n - 20..]
            .iter()
            .map(|b| (b.close - mid).powi(2))
            .sum::<f64>()
            / 20.0)
            .sqrt();
        near(bands[0], mid + 2.0 * sigma);
        near(bands[1], mid);
        near(bands[2], mid - 2.0 * sigma);
        near(
            plot("percent-b")[0],
            (bars[n - 1].close - bands[2]) / (4.0 * sigma),
        );
        for (key, periods) in [
            ("swing", &[10, 20, 50][..]),
            ("trend", &[50, 150, 200]),
            ("growth", &[50, 200]),
        ] {
            let lines = plot(key);
            for (&len, value) in periods.iter().zip(lines) {
                near(value, close(n, len))
            }
        }
        let jan = local_charts_market_core::calendar::days_from_civil(2024, 1, 1) * 86_400_000;
        let (pv, v) = bars
            .iter()
            .filter(|b| b.open_time >= jan)
            .fold((0.0, 0.0), |(pv, v), b| {
                (
                    pv + b.volume * (b.high + b.low + b.close) / 3.0,
                    v + b.volume,
                )
            });
        near(plot("avwap")[0], pv / v);
        let ema = |data: &[f64], len: usize| {
            let mut avg = data[0];
            data.iter()
                .map(|&value| {
                    avg += 2.0 * (value - avg) / (len + 1) as f64;
                    avg
                })
                .collect::<Vec<_>>()
        };
        let closes = bars.iter().map(|b| b.close).collect::<Vec<_>>();
        near(plot("impulse")[0], ema(&closes, 13)[n - 1]);
        let macd = plot("macd");
        let diff = ema(&closes, 12)
            .into_iter()
            .zip(ema(&closes, 26))
            .map(|(a, b)| a - b)
            .collect::<Vec<_>>();
        near(macd[1], diff[n - 1]);
        near(macd[2], ema(&diff, 9)[n - 1]);
        near(macd[0], macd[1] - macd[2]);
    }
}
