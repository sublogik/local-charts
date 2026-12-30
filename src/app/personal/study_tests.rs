//! Execute the study text the desk installs and compare the outputs to arithmetic
//! means of the closes on their own calendars. No network requests are needed.
use super::ib_desk;
use crate::model::chart::session_choice;
use crate::store::scripts::registry::LibraryRegistry;
use local_charts_market_core::calendar::days_from_civil;
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::market::session::{self, SessionMode};
use local_charts_market_core::{DataSource, Kline, Timeframe};
use local_charts_pine::compiler::{compile, program::SymbolInfo};
use local_charts_pine::outputs::PlotStyle;
use local_charts_pine::runtime::session::Session;
use local_charts_pine::runtime::support::{SecurityDataProvider, SecurityKey};
use local_charts_pine::syntax::token::Limits;
use local_charts_pine::time::bucket::timeframe_of;
use std::collections::HashMap;
use std::sync::Arc;

fn candle(time: i64, end: i64, price: f64) -> Kline {
    Kline {
        open_time: time,
        close_time: end - 1,
        open: price,
        high: price + 1.0,
        low: price - 1.0,
        close: price,
        volume: 150.0,
    }
}

fn history(tf: Timeframe) -> Vec<Kline> {
    // 31 May 2024 was the last trading day of a day, week and month. Use
    // the following Monday morning on intraday panes to avoid a forming bar.
    if tf.is_intraday() {
        let open = session::open_ms(days_from_civil(2024, 6, 3));
        return (0..(360 * 60_000 / tf.nominal_ms()))
            .map(|index| {
                let begin = open + index * tf.nominal_ms();
                candle(begin, begin + tf.nominal_ms(), 80.0 + index as f64 * 0.125)
            })
            .collect();
    }
    // The desk can legitimately aggregate days into weeks and months, or fetch
    // a full period directly. Both paths need the *same* underlying daily tape.
    // Build the oracle from the last trading date of each period, independently
    // of the runtime's folding/alignment logic.
    let day = 86_400_000;
    let mut time = days_from_civil(2001, 1, 1) * day;
    let end = days_from_civil(2024, 6, 1) * day;
    let mut rows = Vec::new();
    while time < end {
        let next = Grid::UsEquities.next_bucket_start_ms(tf, time);
        assert!(next > time);
        let first = time / day;
        let until = next.min(end) / day;
        if let Some(last) = (first..until)
            .rev()
            .find(|&date| session::is_trading_day(date))
        {
            // The variation makes it easy to catch a shifted, skipped or repeated candle.
            let close = 50.0 + (last % 613) as f64 * 0.25 + (last % 17) as f64;
            rows.push(candle(time, next, close));
        }
        time = next;
    }
    rows.split_off(rows.len() - 260)
}
type Prices = Arc<HashMap<Timeframe, Vec<Kline>>>;
struct DeskFeed(Prices);

impl SecurityDataProvider for DeskFeed {
    fn candles(&self, key: &SecurityKey) -> Option<Vec<Kline>> {
        assert_eq!(session_choice::split(&key.symbol).0, "IBKR:NVDA");
        self.0.get(&timeframe_of(key.interval)?).cloned()
    }
    fn grid(&self, symbol: &str) -> Grid {
        session_choice::split(symbol).1.grid()
    }
}

#[test]
fn all_twelve_fixed_averages_follow_their_own_closes_on_every_view() {
    let intervals = [Timeframe::DAY_1, Timeframe::WEEK_1, Timeframe::MONTH_1];
    let prices = Arc::new(
        intervals
            .map(|tf| (tf, history(tf)))
            .into_iter()
            .collect::<HashMap<_, _>>(),
    );
    for view in [
        Timeframe::MINUTE_1,
        Timeframe::MINUTE_15,
        Timeframe::DAY_1,
        Timeframe::WEEK_1,
        Timeframe::MONTH_1,
    ] {
        let chart = ib_desk::chart(1, "NVDA".into(), view, 260);
        let tape = history(view);
        let bars = &tape[tape.len().saturating_sub(104)..];
        let hours = if view.is_intraday() {
            SessionMode::Hours24
        } else {
            SessionMode::Regular
        };
        let mut symbol = SymbolInfo::of_market(DataSource::Ibkr, "NVDA", hours);
        symbol.ticker_id = session_choice::encode(&symbol.ticker_id, hours);
        for (study, fixed) in chart
            .pine_instances
            .iter()
            .filter(|s| s.name.starts_with("SMA "))
            .zip(intervals)
        {
            let program = compile(&study.source, Limits::default(), &LibraryRegistry);
            let mut run = Session::new(
                program,
                HashMap::new(),
                Limits::default(),
                None,
                symbol.clone(),
                Some(Box::new(DeskFeed(prices.clone()))),
                None,
            );
            // The real worker sets the interval. Inferring from adjacent stamps
            // would interpret each Monday as a multi-day bar after a weekend.
            run.configured_timeframe = Some(view);
            assert!(run.load_history(bars, None, None).is_ok(), "{view} {fixed}");
            let result = run.output();
            assert_eq!(result.plots.len(), 4);
            for (plot, count) in result.plots.iter().zip([20, 50, 100, 200]) {
                let value = plot
                    .values
                    .iter()
                    .next_back()
                    .flatten()
                    .unwrap_or_else(|| panic!("missing {count} {fixed} on {view}"));
                let expected = prices[&fixed]
                    .iter()
                    .rev()
                    .take(count)
                    .map(|c| c.close)
                    .sum::<f64>()
                    / count as f64;
                assert!(
                    (value - expected).abs() < 1e-7,
                    "{count} {fixed} on {view}: {value} vs {expected}"
                );
                let style = if fixed.nominal_ms() > view.nominal_ms() {
                    PlotStyle::Stepline
                } else {
                    PlotStyle::Line
                };
                assert_eq!(plot.style, style, "{fixed} on {view}");
            }
        }
    }
}

#[test]
#[ignore = "requires a signed-in paper IB Gateway with US stock history on localhost port 4002"]
fn populated_fixed_averages_through_the_real_chart_provider() {
    use crate::host::pine::KlineSecurityDataProvider;
    use crate::service::ibkr;
    use local_charts_market::venue::candles::CandleRequest;
    use local_charts_market_core::VenueSymbol;

    // Process-local, never stored. This test is run on its own, outside the normal suite.
    ibkr::apply(ibkr::Connection {
        host: "127.0.0.1".to_owned(),
        port: Some(4002),
        reserved_lines: 0,
    });
    let mut total = 0;
    for (view, count) in [
        (Timeframe::MINUTE_1, 520),
        (Timeframe::MINUTE_15, 275),
        (Timeframe::WEEK_1, 104),
        (Timeframe::DAY_1, 104),
        (Timeframe::MONTH_1, 104),
    ] {
        let hours = if view.is_intraday() {
            SessionMode::Hours24
        } else {
            SessionMode::Regular
        };
        let stock = VenueSymbol::new(DataSource::Ibkr, "NVDA").in_session(hours);
        let bars = crate::service::fetch_candles(&CandleRequest::latest(&stock, view, count))
            .expect("Gateway chart history");
        assert_eq!(bars.len(), count);
        let mut symbol = SymbolInfo::of_market(DataSource::Ibkr, "NVDA", hours);
        symbol.ticker_id = session_choice::encode(&symbol.ticker_id, hours);
        let chart = ib_desk::chart(1, "NVDA".into(), view, count as i64);
        for study in chart
            .pine_instances
            .iter()
            .filter(|s| s.name.starts_with("SMA "))
        {
            let program = compile(&study.source, Limits::default(), &LibraryRegistry);
            let mut run = Session::new(
                program,
                HashMap::new(),
                Limits::default(),
                None,
                symbol.clone(),
                Some(Box::new(KlineSecurityDataProvider::default())),
                None,
            );
            run.configured_timeframe = Some(view);
            assert!(
                run.load_history(&bars, None, None).is_ok(),
                "{view} {}",
                study.name
            );
            let result = run.output();
            assert_eq!(result.plots.len(), 4);
            for (plot, length) in result.plots.iter().zip([20, 50, 100, 200]) {
                let latest = plot.values.iter().next_back().flatten();
                assert!(
                    latest.is_some_and(|p| p.is_finite() && p > 0.0),
                    "missing {length} {} on {view}",
                    study.name
                );
                total += 1;
            }
        }
        eprintln!("{view} · 12 averages checked");
    }
    assert_eq!(total, 60);
    eprintln!("Local Charts requests {:?}", ibkr::activity());
}

#[test]
fn session_vwap_resets_at_eight_eastern_and_emas_track_the_active_bars() {
    use crate::host::pine::run_script_checked;
    let chart = ib_desk::chart(1, "NVDA".into(), Timeframe::MINUTE_1, 260);
    let symbol = SymbolInfo::of_market(DataSource::Ibkr, "NVDA", SessionMode::Hours24);
    for day in [days_from_civil(2024, 6, 3), days_from_civil(2024, 12, 3)] {
        let night = session::midnight_ms(day + 1) - 4 * 3_600_000;
        let bars: Vec<_> = (0..85)
            .map(|i| {
                let at = night + (i - 2) * 60_000;
                candle(at, at + 60_000, 90.0 + (i * i) as f64 * 0.01)
            })
            .collect();
        let study = |name: &str| {
            let src = &chart
                .pine_instances
                .iter()
                .find(|s| s.name == name)
                .unwrap()
                .source;
            let (out, err) = run_script_checked(src, &bars, &symbol, &HashMap::new());
            assert!(err.is_none(), "{name}");
            out
        };
        let vwap = study("Session VWAP");
        let prices = &vwap.plots[0].values.to_vec();
        assert!((prices[2].unwrap() - bars[2].close).abs() < 1e-9);
        assert!((prices[3].unwrap() - (bars[2].close + bars[3].close) / 2.0).abs() < 1e-9);
        let ema = study("EMA 8 12 21");
        assert_eq!(ema.plots.len(), 3);
        for (plot, length) in ema.plots.iter().zip([8.0, 12.0, 21.0]) {
            let alpha = 2.0 / (length + 1.0);
            for (index, pair) in plot.values.to_vec().windows(2).enumerate().skip(22) {
                let expected = bars[index + 1].close * alpha + pair[0].unwrap() * (1.0 - alpha);
                assert!((pair[1].unwrap() - expected).abs() < 1e-8);
            }
        }
    }
}
