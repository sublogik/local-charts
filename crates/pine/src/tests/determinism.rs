//! The same script on the same bars says the same thing every time it runs.

use crate::compiler::program::{BarEvent, BarPhase, SymbolInfo, VisualOutput};
use crate::compiler::{self, NoLibraries};
use crate::runtime::session::Session;
use crate::syntax::token::Limits;
use local_charts_market_core::Kline;
use std::collections::HashMap;

const HOUR: i64 = 3_600_000;

/// Averages that cross every few bars, on history and on live ticks alike, with what a cross can
/// lead to: values, shapes, both kinds of alert and orders.
const CROSSES: &str = "//@version=6
strategy(\"T\", overlay = true, default_qty_type = strategy.percent_of_equity, default_qty_value = 50)
fast = ta.ema(close, input.int(3, \"Fast\"))
slow = ta.ema(close, input.int(7, \"Slow\"))
up = ta.crossover(fast, slow)
down = ta.crossunder(fast, slow)
if up
    strategy.entry(\"Long\", strategy.long)
    alert(\"up \" + str.tostring(close), alert.freq_all)
if down
    strategy.entry(\"Short\", strategy.short)
    alert(\"down\", alert.freq_once_per_bar_close)
plot(fast)
plot(strategy.equity)
plotshape(up, style = shape.triangleup)
alertcondition(up, \"Up\", \"{{ticker}} {{close}} {{time}}\")
alertcondition(down, \"Down\", \"crossed\")";

fn bars() -> Vec<Kline> {
    (0..160)
        .map(|index| {
            let close = 100.0 + 9.0 * (index as f64 / 3.0).sin() + (index % 5) as f64;
            Kline {
                open_time: index * HOUR,
                close_time: (index + 1) * HOUR - 1,
                open: close - 1.0,
                high: close + 2.0,
                low: close - 2.0,
                close,
                volume: 10.0,
            }
        })
        .collect()
}

/// The run's output after 120 bars of history and 40 live ones of three ticks each.
fn run(source: &str) -> VisualOutput {
    let program = compiler::compile(source, Limits::default(), &NoLibraries);
    assert!(program.diagnostics.is_empty(), "{:?}", program.diagnostics);
    let symbol = SymbolInfo {
        ticker: "ETHUSDT".to_owned(),
        ..SymbolInfo::default()
    };
    let limits = Limits::default();
    let mut session = Session::new(
        program,
        HashMap::new(),
        limits,
        Some(0.01),
        symbol,
        None,
        None,
    );
    let bars = bars();
    let (history, live) = bars.split_at(120);
    session.load_history(history, live.first(), None).unwrap();
    for bar in live {
        for (move_by, phase) in [
            (3.0, BarPhase::RealtimeTick { is_new: true }),
            (-3.0, BarPhase::RealtimeTick { is_new: false }),
            (0.0, BarPhase::RealtimeClose { is_new: false }),
        ] {
            let candle = Kline {
                close: bar.close + move_by,
                high: bar.high + 3.0,
                low: bar.low - 3.0,
                ..bar.clone()
            };
            session
                .execute(BarEvent { candle, phase }, true, None)
                .unwrap();
        }
    }
    session.output()
}

/// Everything a run says is the bars' doing, down to the ids and the order. The one thing that is
/// not is the clock a live `alertcondition()` keeps for a `{{timenow}}` in its message: when it fired.
#[test]
fn a_script_run_again_says_the_same() {
    let steady = |mut output: VisualOutput| {
        for alert in &mut output.alerts {
            if let Some(context) = &mut alert.context {
                assert!(alert.is_realtime);
                context.now_ms = 0;
            }
        }
        output
    };
    let first = steady(run(CROSSES));
    let live = first.alerts.iter().filter(|alert| alert.is_realtime);
    assert!(live.count() > 3, "crosses on live bars");
    assert!(
        first
            .strategy
            .as_ref()
            .is_some_and(|report| !report.trades.is_empty())
    );
    let written = format!("{first:?}");
    for _ in 0..25 {
        // The clock moves on between two runs.
        std::thread::sleep(std::time::Duration::from_millis(2));
        let again = steady(run(CROSSES));
        assert_eq!(again.alerts, first.alerts);
        assert_eq!(again.strategy, first.strategy);
        assert_eq!(format!("{again:?}"), written);
    }
}
