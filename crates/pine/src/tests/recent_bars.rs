//! A corrected recent bar run again from an anchor (`Session::resume_history`) against the same
//! feed run again from the start: two controllers see every snapshot of a random live feed, one
//! keeping an anchor and one not, and must agree to the bit on all they hand out.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::live_feeds::{
    Provider, Rig, World, desk, from_env, kinds, random_scripts, shipped, taken, told,
};
use crate::compiler::NoLibraries;
use crate::compiler::program::SymbolInfo;
use crate::fixtures::limits;
use crate::runtime::execution::ExecutionController;
use crate::runtime::support::{SecurityDataProvider, SecurityKey};
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::{Kline, Timeframe};

#[derive(Default)]
struct Tally {
    /// How the script failed first, if it did.
    failure: Option<String>,
    updates: usize,
    replays: usize,
    resumed: usize,
}

/// `overlooked`: a series both runs take for one nothing reads, so that they start over when it is
/// (`reclaim::kept_series`).
fn compare(
    name: &str,
    source: &str,
    seed: u64,
    steps: usize,
    overlooked: Option<&str>,
    tally: &mut Tally,
) {
    let mut rig = Rig::new(seed);
    let build = |rig: &Rig, keeps: bool| {
        let (mut controller, asked) = rig.controller(name, source);
        if let Some(series) = overlooked {
            controller.session_mut().reclaim.forget(series);
        }
        if keeps {
            controller = controller.with_recent_bars_kept();
        }
        (controller, asked)
    };
    let (mut kept, kept_asked) = build(&rig, true);
    let (mut plain, plain_asked) = build(&rig, false);
    for step in 0..steps {
        if step > 0 {
            rig.step();
        }
        let resumed = kept.resumed();
        let (kept_told, kept_rebuilt) = told(&mut kept, &rig.feed);
        let (plain_told, plain_rebuilt) = told(&mut plain, &rig.feed);
        if kept_told != plain_told {
            let at = kept_told
                .bytes()
                .zip(plain_told.bytes())
                .position(|(a, b)| a != b)
                .unwrap_or(0);
            let near = |text: &str| {
                String::from_utf8_lossy(
                    &text.as_bytes()[at.saturating_sub(300)..text.len().min(at + 60)],
                )
                .into_owned()
            };
            let fresh = told(&mut build(&rig, false).0, &rig.feed).0;
            panic!(
                "{name}, seed {seed}, step {step}, without {overlooked:?}, {} bars, {:?}\nfrom the \
                 anchor: {}, fresh is kept: {}, fresh is plain: {}\nkept  {}\nplain {}\nkept asked \
                 {:?}\nplain asked {:?}",
                rig.feed.bars.len(),
                rig.feed.market,
                kept.resumed() > resumed,
                fresh == kept_told,
                fresh == plain_told,
                near(&kept_told),
                near(&plain_told),
                kept_asked.lock().unwrap(),
                plain_asked.lock().unwrap(),
            );
        }
        assert_eq!(
            kept_rebuilt, plain_rebuilt,
            "{name}, seed {seed}, step {step}"
        );
        let (kept_asked, plain_asked) = (taken(&kept_asked), taken(&plain_asked));
        // A run that starts over asks again, and finds out at another bar that it has to.
        if overlooked.is_none() {
            assert_eq!(
                kept_asked, plain_asked,
                "{name}, seed {seed}, step {step}: what the provider was asked"
            );
        }
        if tally.failure.is_none()
            && let Some(error) = kept.error()
        {
            tally.failure = Some(format!("{}: {}", error.code, error.message));
        }
        tally.updates += 1;
        tally.replays += usize::from(plain_rebuilt);
    }
    tally.resumed += kept.resumed();
}

/// `PINE_FEED_SEEDS` runs more feeds than the suite does.
fn compare_all(
    scripts: &[(String, String)],
    seeds: std::ops::Range<u64>,
    steps: usize,
) -> BTreeMap<String, Tally> {
    let seeds = seeds.start..from_env("PINE_FEED_SEEDS", seeds.end);
    let mut tallies = BTreeMap::new();
    for (name, source) in scripts {
        let tally: &mut Tally = tallies.entry(name.clone()).or_default();
        for seed in seeds.clone() {
            compare(name, source, seed, steps, None, tally);
        }
        println!(
            "{name:<38} {:>5} updates {:>5} replays {:>5} resumed {}",
            tally.updates,
            tally.replays,
            tally.resumed,
            tally.failure.as_deref().unwrap_or_default()
        );
    }
    tallies
}

#[test]
fn the_desk_studies_come_to_the_same_from_an_anchor() {
    for (name, tally) in compare_all(&desk(), 0..16, 40) {
        // Not all: older bars change too, history is paged in and the view moves.
        assert!(
            tally.resumed * 3 > tally.replays,
            "{name}: {} of {} replays",
            tally.resumed,
            tally.replays
        );
    }
}

#[test]
fn the_shipped_scripts_come_to_the_same_from_an_anchor() {
    compare_all(&shipped(), 0..2, 40);
}

#[test]
fn scripts_written_at_random_come_to_the_same_from_an_anchor() {
    let tallies = compare_all(&random_scripts(from_env("PINE_FEED_SCRIPTS", 12)), 0..1, 40);
    assert!(tallies.values().filter(|tally| tally.resumed > 0).count() * 2 > tallies.len());
}

/// Four minutes of a chart with a longer history: the clock closes each bar, its last volume comes
/// 300 ms later, and then the next bar opens. After each correction the chart must show what the
/// same bars do in a script just added.
#[test]
fn the_shipped_scripts_show_what_a_fresh_run_does_after_each_late_close() {
    let symbol = SymbolInfo {
        ticker: "TEST".to_owned(),
        ticker_id: "BINANCE:TEST".to_owned(),
        ..SymbolInfo::default()
    };
    let all: Vec<Kline> = crate::fixtures::bars(306, crate::fixtures::MINUTE_MS);
    for (name, source) in shipped() {
        let world = Arc::new(Mutex::new(World {
            grid: Grid::Utc,
            now: 0,
            edition: 0,
            slides: false,
            fails: false,
            stutters: 0,
            age: None,
        }));
        let build = || {
            let provider = Provider {
                world: Arc::clone(&world),
                asked: Arc::default(),
                stuttered: Mutex::default(),
            };
            let mut controller = ExecutionController::new(
                &source,
                HashMap::new(),
                symbol.clone(),
                None,
                limits(),
                &NoLibraries,
                Some(Box::new(provider)),
                None,
            )
            .unwrap()
            .with_timeframe(Timeframe::MINUTE_1);
            controller.session_mut().seed_random(42);
            controller
        };
        let mut chart = build().with_recent_bars_kept();
        let mut seen = all[..300].to_vec();
        chart.update(&seen, None, seen[299].close_time - 5_000);
        for next in &all[300..304] {
            let close = seen.last().unwrap().close_time;
            chart.update(&seen, None, close + 50);
            seen.last_mut().unwrap().volume += 1.0;
            world.lock().unwrap().now = close + 300;
            let late = chart.update(&seen, None, close + 300);
            let fresh = build().update(&seen, None, close + 300);
            assert!(late.rebuilt);
            assert!(
                format!("{:?}{:?}", late.output, late.error)
                    == format!("{:?}{:?}", fresh.output, fresh.error),
                "{name}"
            );
            seen.push(next.clone());
            chart.update(&seen, None, close + 1_000);
        }
        assert_eq!(chart.resumed(), 4, "{name} ran its whole history");
    }
}

/// The kinds a corrected bar is run again with the whole history for, and those where that is for
/// the chart to say, as what forbids an anchor may not have run before it. The rest use it.
const WHOLE: &[&str] = &["logs", "the end of the chart", "the clock"];
const EITHER: &[&str] = &[
    "a request that looks ahead",
    "a request that knows its last candle",
    "a request of a few candles",
    "the same, looking ahead",
    "nested requests",
    "intrabars",
];

#[test]
fn every_kind_of_script_comes_to_the_same_from_an_anchor() {
    for (name, tally) in compare_all(&kinds(), 0..8, 40) {
        let Tally {
            resumed, replays, ..
        } = tally;
        let expected = if WHOLE.contains(&name.as_str()) {
            resumed == 0
        } else {
            EITHER.contains(&name.as_str()) || resumed * 3 > replays
        };
        assert!(expected, "{name}: {resumed} of {replays}");
    }
}

/// A series the run was wrong not to keep can show at the first bar, on a live one or as a
/// corrected bar is run again: it starts over then, and comes to the same.
#[test]
fn a_run_that_misses_a_series_comes_to_the_same_from_an_anchor() {
    let mut tally = Tally::default();
    for (name, source) in kinds() {
        let mut series = Rig::new(0)
            .controller(&name, &source)
            .0
            .session_mut()
            .reclaim
            .read_back();
        series.truncate(4);
        for (index, series) in series.iter().enumerate() {
            let first = index as u64 * 5;
            for seed in first..first + from_env("PINE_FEED_SEEDS", 1) {
                compare(&name, &source, seed, 30, Some(series), &mut tally);
            }
        }
    }
    assert!(tally.resumed > 0);
}

/// A worker drops its run whenever newer bars wait, also while a corrected bar is being run again.
#[test]
fn a_correction_cancelled_on_the_way_leaves_nothing_behind() {
    /// Cancels the run it answers, once told to.
    struct Cancels {
        stop: Arc<AtomicBool>,
        armed: Arc<AtomicBool>,
    }
    impl SecurityDataProvider for Cancels {
        fn candles(&self, _: &SecurityKey) -> Option<Vec<Kline>> {
            if self.armed.swap(false, Ordering::Relaxed) {
                self.stop.store(true, Ordering::Relaxed);
            }
            Some(crate::fixtures::bars(20, 86_400_000))
        }
    }
    let source = "//@version=6
indicator(\"T\")
var seen = array.new<float>()
array.push(seen, volume)
plot(array.sum(seen))
plot(ta.ema(close, 9))
plot(request.security(\"BINANCE:OTHER\", \"D\", ta.sma(close, 3)))";
    let (stop, armed) = (Arc::new(AtomicBool::new(false)), Arc::default());
    let build = |armed: &Arc<AtomicBool>| {
        ExecutionController::new(
            source,
            HashMap::new(),
            SymbolInfo::default(),
            None,
            limits(),
            &NoLibraries,
            Some(Box::new(Cancels {
                stop: Arc::clone(&stop),
                armed: Arc::clone(armed),
            })),
            Some(Arc::clone(&stop)),
        )
        .unwrap()
        .with_timeframe(Timeframe::MINUTE_1)
    };
    let mut chart = build(&armed).with_recent_bars_kept();
    let mut bars = crate::fixtures::bars(60, crate::fixtures::MINUTE_MS);
    let now = bars[59].close_time + 100;
    chart.update(&bars, None, now);
    for cancelled in [false, true, false] {
        bars[59].volume += 1.0;
        armed.store(cancelled, Ordering::Relaxed);
        let update = chart.update(&bars, None, now);
        assert_eq!(stop.swap(false, Ordering::Relaxed), cancelled);
        if !cancelled {
            let fresh = build(&Arc::default()).update(&bars, None, now);
            assert_eq!(
                format!("{:?}", update.output),
                format!("{:?}", fresh.output)
            );
        }
    }
    assert_eq!(
        chart.resumed(),
        1,
        "the state of a cancelled run is not taken up"
    );
}

/// A source that gives nothing at first and its candles on a later bar of the same load: a corrected
/// bar has every bar read them, as a load from the start does.
#[test]
fn a_series_that_came_late_is_read_from_the_first_bar_on_at_a_correction() {
    const DAY_MS: i64 = 86_400_000;
    /// Gives nothing the first time it is asked.
    struct Late(AtomicBool);
    impl SecurityDataProvider for Late {
        fn candles(&self, _: &SecurityKey) -> Option<Vec<Kline>> {
            if !self.0.swap(true, Ordering::Relaxed) {
                return None;
            }
            // Days from before the chart.
            let mut days = crate::fixtures::bars(20, DAY_MS);
            for day in &mut days {
                day.open_time -= 20 * DAY_MS;
                day.close_time -= 20 * DAY_MS;
            }
            Some(days)
        }
    }
    let other =
        "a = request.security(\"BINANCE:OTHER\", \"D\", close, ignore_invalid_symbol = true)
plot(ta.cum(na(a) ? 1 : 0))";
    let own = "a = request.security(syminfo.tickerid, \"D\", ta.sma(close, 3))
b = request.security(syminfo.tickerid, \"D\", ta.sma(close, 5))
plot(ta.cum(na(a) ? 1 : 0))
plot(b)";
    for (name, body) in [("another symbol", other), ("the chart's own", own)] {
        let build = || {
            let mut controller = ExecutionController::new(
                &format!("//@version=6\nindicator(\"T\")\n{body}"),
                HashMap::new(),
                SymbolInfo::default(),
                None,
                limits(),
                &NoLibraries,
                Some(Box::new(Late(AtomicBool::new(false)))),
                None,
            )
            .unwrap()
            .with_timeframe(Timeframe::MINUTE_1);
            controller.retry_requests_at_once();
            controller
        };
        let mut kept = build().with_recent_bars_kept();
        let mut plain = build();
        let mut bars = crate::fixtures::bars(60, crate::fixtures::MINUTE_MS);
        let now = bars[59].close_time + 100;
        let missed = |update: &crate::runtime::execution::ExecutionUpdate| {
            update.output.plots[0].values.iter().next_back().flatten()
        };
        let first = kept.update(&bars, None, now);
        plain.update(&bars, None, now);
        assert!(missed(&first) > Some(0.0), "{name}: nothing came late");
        for resumed in [0, 1] {
            bars[59].volume += 1.0;
            let update = kept.update(&bars, None, now);
            let whole = plain.update(&bars, None, now);
            assert_eq!(missed(&update), Some(0.0), "{name}");
            assert_eq!(
                format!("{:?}", update.output),
                format!("{:?}", whole.output),
                "{name}"
            );
            assert_eq!(kept.resumed(), resumed, "{name}");
        }
    }
}
