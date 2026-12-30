//! Every script runs twice, dropping the series nothing reads back and keeping them all, over a
//! loaded history, live ticks and bars that close: all it gives must be the same at every step.
//! A read of a dropped series fails the test by itself (`Reclaimer::miss`).
//!
//! `tests/data/kept-series` holds a script for each way to read back. Its pattern for a request is
//! a variable that comes from another symbol, read by a call that skips some bars: only then does
//! the request need the variable's history instead of working it out again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::{Kline, Timeframe};

use crate::compiler::program::{InputValue, SymbolInfo};
use crate::compiler::{self, LibraryResolver};
use crate::fixtures::{bars, limits, symbol};
use crate::runtime::execution::{ExecutionController, ExecutionUpdate};
use crate::runtime::support::{SecurityDataProvider, SecurityKey};
use crate::tests::security::forming::{MONDAY, Source, market, part_of};

const HOUR_MS: i64 = 3_600_000;
const BARS: usize = 230;
const LIVE: usize = 6;

type Inputs = HashMap<String, InputValue>;

struct Libraries;

impl LibraryResolver for Libraries {
    fn source_for_library(&self, name: &str) -> Option<String> {
        let source = if name.contains("Outer") {
            "library(\"Outer\")\n\
             import user/Inner/1 as inner\n\
             export const float K = 2.0\n\
             export type Box\n    float v = close[1]\n    float w = ta.vwap\n\
             export method back(float s, simple int n) => s[n]\n\
             export viaInner(float s) => inner.lag(s, 2) + inner.lag(s, 1)\n\
             export deep(float s) =>\n    old = s * K\n    held = old[3]\n    nz(held) + high[2]\n\
             export req(simple string tf) =>\n    float inside = hl2\n    \
             x = request.security(syminfo.tickerid, tf, ta.sma(inside, 2))\n    x\n\
             export mk() => Box.new()\n"
        } else {
            "library(\"Inner\")\n\
             export lag(float s, int n) => s[n]\n\
             export vol() => volume[1] + ta.obv + ta.tr[1]\n"
        };
        Some(format!("//@version=6\n{source}"))
    }
}

/// Every symbol as a walk at the interval asked for, its prices those of no other.
struct Walk;

impl SecurityDataProvider for Walk {
    fn candles(&self, key: &SecurityKey) -> Option<Vec<Kline>> {
        let interval = (key.interval * 1000.0) as i64;
        let scale = 1.0 + key.symbol.bytes().map(f64::from).sum::<f64>() / 1000.0;
        (interval > 0).then(|| {
            let mut candles = bars((BARS as i64 * HOUR_MS / interval + 2) as usize, interval);
            for candle in &mut candles {
                candle.open *= scale;
                candle.high *= scale;
                candle.low *= scale;
                candle.close *= scale;
            }
            candles
        })
    }
}

#[derive(Clone, Copy)]
enum Keep<'a> {
    Everything,
    WhatIsRead,
    /// As `WhatIsRead`, had the analysis overlooked this series.
    AllBut(&'a str),
}

fn controller(source: &str, inputs: &Inputs, provider: bool, keep: Keep) -> ExecutionController {
    let mut controller = ExecutionController::new(
        source,
        inputs.clone(),
        SymbolInfo {
            min_tick: Some(0.01),
            ..symbol()
        },
        None,
        limits(),
        &Libraries,
        provider.then(|| Box::new(Walk) as _),
        None,
    )
    .unwrap_or_else(|error| panic!("{error:?}\n{source}"))
    .with_logs();
    match keep {
        Keep::Everything => controller.session_mut().reclaim.keep_everything(),
        Keep::WhatIsRead => {}
        Keep::AllBut(name) => controller.session_mut().reclaim.forget(name),
    }
    controller
}

/// All `source` gives, update by update: a history with its newest bar forming, then bars that
/// tick three times and close as the next one opens.
fn run(source: &str, inputs: &Inputs, provider: bool, keep: Keep) -> Vec<String> {
    let data = bars(BARS, HOUR_MS);
    let mut controller = controller(source, inputs, provider, keep);
    let mut seen = Vec::new();
    let mut update = |bars: &[Kline], tick: i64| {
        let now = bars[bars.len() - 1].open_time + 60_000 * (tick + 1);
        let update: ExecutionUpdate = controller.update(bars, None, now);
        seen.push(without_clock(&format!("{update:?}")));
    };
    for newest in BARS - LIVE..=BARS {
        if newest == BARS {
            update(&data, 60);
            break;
        }
        let mut shown = data[..=newest].to_vec();
        for tick in 0..3 {
            let bar = &mut shown[newest];
            *bar = data[newest].clone();
            bar.close *= 0.99 + tick as f64 * 0.01;
            bar.high *= 1.05;
            bar.low *= 0.95;
            bar.volume *= tick as f64 / 2.0;
            if tick == 2 {
                *bar = data[newest].clone();
            }
            update(&shown, tick);
        }
    }
    seen
}

/// An alert's message carries the time of day it was made at.
fn without_clock(text: &str) -> String {
    let mut parts = text.split("now_ms: ");
    let mut kept = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        kept.push_str(part.trim_start_matches(|c: char| c.is_ascii_digit()));
    }
    kept
}

fn assert_same(name: &str, kept: &[String], lean: &[String]) {
    assert_eq!(kept.len(), lean.len());
    for (step, (kept, lean)) in kept.iter().zip(lean).enumerate() {
        if kept != lean {
            let at = kept
                .bytes()
                .zip(lean.bytes())
                .position(|(a, b)| a != b)
                .unwrap_or(0);
            let around = |text: &str| {
                let bytes = &text.as_bytes()[at.saturating_sub(200)..(at + 80).min(text.len())];
                String::from_utf8_lossy(bytes).into_owned()
            };
            panic!("{name}, update {step}:\n{}\n{}", around(kept), around(lean));
        }
    }
}

fn scripts_in(directory: &Path, found: &mut Vec<(String, String)>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(directory)
        .unwrap_or_else(|error| panic!("{}: {error}", directory.display()))
        .map(|entry| entry.expect("an entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            scripts_in(&path, found);
        } else if path
            .extension()
            .is_some_and(|extension| extension == "pine")
        {
            let source = std::fs::read_to_string(&path).expect("a script");
            let name = path.file_name().expect("a name").to_string_lossy();
            found.push((name.into_owned(), source.replace("PERIOD", "W")));
        }
    }
}

fn readers() -> Vec<(String, String)> {
    let mut found = Vec::new();
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/tests/data/kept-series");
    scripts_in(&data, &mut found);
    assert!(found.len() >= 38, "{}", found.len());
    found
}

/// The inputs of `source`, moved off their defaults; every source input set to `series`.
fn changed(source: &str, series: &str) -> Inputs {
    let program = compiler::compile(source, limits(), &Libraries);
    let inputs = program.input_schema.inputs.iter();
    inputs
        .filter_map(|input| {
            let value = match &input.default_value {
                InputValue::Int(value) => InputValue::Int(value + 3),
                InputValue::Bool(value) => InputValue::Bool(!value),
                InputValue::Source(_) => InputValue::Source(series.to_owned()),
                _ => return None,
            };
            Some((input.id.clone(), value))
        })
        .collect()
}

/// Each `part` of `of` runs as a test of its own, side by side.
fn readers_run_the_same(part: usize, of: usize) {
    for (name, source) in readers().into_iter().skip(part).step_by(of) {
        for provider in [true, false] {
            let kept = run(&source, &Inputs::new(), provider, Keep::Everything);
            let lean = run(&source, &Inputs::new(), provider, Keep::WhatIsRead);
            assert_same(&name, &kept, &lean);
        }
    }
}

#[test]
fn every_way_to_read_back_finds_its_series_1() {
    readers_run_the_same(0, 3);
}

#[test]
fn every_way_to_read_back_finds_its_series_2() {
    readers_run_the_same(1, 3);
}

#[test]
fn every_way_to_read_back_finds_its_series_3() {
    readers_run_the_same(2, 3);
}

#[test]
fn the_scripts_the_app_ships_run_the_same() {
    let mut found = Vec::new();
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
    scripts_in(&app, &mut found);
    assert!(found.len() >= 45, "{}", found.len());
    for (name, source) in found {
        let kept = run(&source, &Inputs::new(), true, Keep::Everything);
        let lean = run(&source, &Inputs::new(), true, Keep::WhatIsRead);
        assert_same(&name, &kept, &lean);
    }
}

/// A source input can be set to a series the program does not name: a builtin, or a variable whose
/// name only the stored inputs hold.
#[test]
fn a_source_input_finds_the_series_it_is_set_to() {
    let mut tried = 0;
    for (name, source) in readers() {
        for series in ["volume", "hlcc4", "foreign", "ta.vwap", "ta.obv"] {
            let inputs = changed(&source, series);
            let has_source = inputs
                .values()
                .any(|input| matches!(input, InputValue::Source(_)));
            if !has_source || (series == "foreign" && !source.contains("float foreign")) {
                continue;
            }
            tried += 1;
            let kept = run(&source, &inputs, true, Keep::Everything);
            let lean = run(&source, &inputs, true, Keep::WhatIsRead);
            assert_same(&format!("{name} on {series}"), &kept, &lean);
        }
    }
    assert!(tried >= 15, "{tried}");
}

#[test]
fn a_session_reset_to_other_inputs_finds_their_series() {
    let data = bars(BARS, HOUR_MS);
    for (name, source) in readers() {
        for series in ["volume", "ta.obv"] {
            let inputs = changed(&source, series);
            if inputs.is_empty() {
                continue;
            }
            let given = |keep| {
                let mut controller = controller(&source, &Inputs::new(), true, keep);
                let session = controller.session_mut();
                let mut seen = Vec::new();
                for inputs in [None, Some(inputs.clone())] {
                    session.reset(inputs);
                    let error = session.load_history(&data, None, None).err();
                    seen.push(format!(
                        "{error:?}{:?}{:?}",
                        session.output(),
                        session.logs.take()
                    ));
                }
                seen
            };
            assert_same(&name, &given(Keep::Everything), &given(Keep::WhatIsRead));
        }
    }
}

/// The safety net: whichever series the analysis overlooked, the run starts over and gives what it
/// would have given, its alerts and logs once.
fn an_overlooked_series_changes_nothing(part: usize, of: usize) {
    for (name, source) in readers().into_iter().skip(part).step_by(of) {
        // A forming bar's `varip` values begin anew.
        if source.contains("varip") {
            continue;
        }
        let kept = run(&source, &Inputs::new(), true, Keep::Everything);
        let mut session = controller(&source, &Inputs::new(), true, Keep::WhatIsRead);
        for series in session.session_mut().reclaim.read_back() {
            let lean = run(&source, &Inputs::new(), true, Keep::AllBut(&series));
            assert_same(&format!("{name} without {series}"), &kept, &lean);
        }
    }
}

#[test]
fn an_overlooked_series_changes_nothing_1() {
    an_overlooked_series_changes_nothing(0, 4);
}

#[test]
fn an_overlooked_series_changes_nothing_2() {
    an_overlooked_series_changes_nothing(1, 4);
}

#[test]
fn an_overlooked_series_changes_nothing_3() {
    an_overlooked_series_changes_nothing(2, 4);
}

#[test]
fn an_overlooked_series_changes_nothing_4() {
    an_overlooked_series_changes_nothing(3, 4);
}

/// A series first read on a live tick: the bars before it run again, silently, and what the bar
/// alerted once is not alerted again.
#[test]
fn a_series_overlooked_until_a_live_tick_repeats_no_alert() {
    let source = "//@version=6\nindicator(\"T\")\n\
        kept = close * 2\n\
        if bar_index > 100\n    alert(\"once\", alert.freq_once_per_bar)\n    log.info(\"bar {0}\", bar_index)\n\
        late = close > 1000000 ? kept[2] : 0.0\n\
        plot(late)";
    let given = |keep| {
        let mut data = bars(120, HOUR_MS);
        let mut controller = controller(source, &Inputs::new(), false, keep);
        let mut alerts = Vec::new();
        let mut seen = Vec::new();
        for (tick, close) in [(0, 1.0), (1, 2.0), (2, 2_000_000.0), (3, 3_000_000.0)] {
            let newest = data.len() - 1;
            data[newest].close = close;
            let now = data[newest].open_time + 60_000 * (tick + 1);
            let update = controller.update(&data, None, now);
            alerts.push(update.alerts.len());
            seen.push(without_clock(&format!("{update:?}")));
        }
        (alerts, seen)
    };
    let (alerts, kept) = given(Keep::Everything);
    let (_, lean) = given(Keep::AllBut("kept"));
    assert_eq!(
        &alerts[1..],
        [1, 0, 0],
        "once on the bar's first delivered tick"
    );
    assert_same("late", &kept, &lean);
}

/// Bars that closed unseen are caught up as history. When one of them reads the overlooked series,
/// the bars before it run again as history that goes on: none of them is the chart's last.
#[test]
fn a_series_overlooked_until_a_silent_catch_up_marks_no_earlier_bar_as_the_last() {
    for last in ["barstate.islast", "bar_index == last_bar_index"] {
        let source = format!(
            "//@version=6\nindicator(\"T\", overlay=true)\nkept = close * 2\n\
             if {last}\n    label.new(bar_index, close, str.tostring(bar_index))\n\
             float late = bar_index >= 144 ? kept[2] : 0.0\nplot(late)"
        );
        let labelled = |keep| {
            let data = bars(147, HOUR_MS);
            let mut controller = controller(&source, &Inputs::new(), false, keep);
            for shown in [&data[..141], &data[..]] {
                let now = shown[shown.len() - 1].open_time + 60_000;
                controller.update(shown, None, now);
            }
            let session = controller.session_mut();
            let labels = session.output().labels;
            labels.iter().map(|label| label.x).collect::<Vec<_>>()
        };
        let kept = labelled(Keep::Everything);
        let lean = labelled(Keep::AllBut("kept"));
        assert_eq!((kept.first(), kept.last()), (Some(&140), Some(&146)));
        assert_eq!(lean.last(), Some(&146), "{last}");
        assert!(lean.iter().all(|bar| *bar >= 144), "{last}: {lean:?}");
    }
}

/// What the change is for: a variable nothing reads back costs nothing per bar.
#[test]
fn a_series_nothing_reads_back_is_not_kept() {
    let source = "//@version=6\nindicator(\"T\")\n\
        plain = close * 2\nread = plain + 1\nplot(read[1] + plain)";
    let mut controller = controller(source, &Inputs::new(), false, Keep::WhatIsRead);
    controller.update(&bars(50, HOUR_MS), None, i64::MAX / 2);
    let histories = &controller.session_mut().working.histories;
    let mut names: Vec<&str> = histories.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(names, ["close", "read", "time"]);
}

/// How the chart of an [`open_period`] run is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shown {
    Live,
    /// Live, by a source that gives nothing until some bars after the load.
    LateSource,
    /// Live, where some bars come at once after a pause.
    CaughtUp,
    /// A bar replay's steps, in a market that went on.
    Replay,
}

/// All `source` gives on a chart that begins inside a week and a month whose candles are the data
/// source's: update by update, with the alerts and logs apart.
fn open_period(
    source: &str,
    chart: (Grid, Timeframe),
    shown: Shown,
    keep: Keep,
) -> Vec<ExecutionUpdate> {
    const HOUR: i64 = HOUR_MS;
    let (grid, timeframe) = chart;
    // Without the source a week holds no months: the script would stop there.
    let nested = |line: &&str| shown != Shown::LateSource || line.matches("request.").count() < 2;
    let source = &source.lines().filter(nested).collect::<Vec<_>>().join("\n");
    let all = market(grid);
    let provider = Source {
        bars: Arc::default(),
        grid,
        whole: true,
        answers: Arc::new(AtomicBool::new(shown != Shown::LateSource)),
        age: Arc::default(),
    };
    let mut controller = ExecutionController::new(
        source,
        Inputs::new(),
        SymbolInfo {
            grid,
            min_tick: Some(0.01),
            ..symbol()
        },
        None,
        limits(),
        &Libraries,
        Some(Box::new(provider.clone())),
        None,
    )
    .unwrap_or_else(|error| panic!("{error:?}\n{source}"))
    .with_timeframe(timeframe)
    .with_logs();
    controller.retry_requests_at_once();
    controller.set_replayed(shown == Shown::Replay);
    match keep {
        Keep::Everything => controller.session_mut().reclaim.keep_everything(),
        Keep::WhatIsRead => {}
        Keep::AllBut(name) => controller.session_mut().reclaim.forget(name),
    }
    // From the Thursday of the third week on, to the middle of the fifth.
    let after = |days: i64| all.partition_point(|bar| bar.open_time < MONDAY + days * 24 * HOUR);
    let from = MONDAY + 17 * 24 * HOUR;
    let load = after(24) + 3;
    let bars_of = |known: &[Kline]| {
        let shown = known.iter().filter(|bar| bar.open_time >= from).cloned();
        grid.fold(&shown.collect::<Vec<_>>(), timeframe, false)
    };
    let mut seen = Vec::new();
    let steps: Vec<(usize, f64)> = match shown {
        Shown::CaughtUp => [0, 1, 26, 27, 52, 90].map(|at| (load + at, 0.5)).into(),
        _ => (0..4)
            .chain(20..28)
            .chain(66..70)
            .flat_map(|at| [(load + at, 0.3), (load + at, 1.0)])
            .collect(),
    };
    // A stock market has fewer bars in the days made up here.
    let steps = steps.into_iter().filter(|(at, _)| *at < all.len());
    for (step, (at, part)) in steps.enumerate() {
        let mut known = all[..at].to_vec();
        known.push(part_of(&all[at], part));
        let (bars, now) = if shown == Shown::Replay {
            *provider.bars.lock().unwrap() = all.clone();
            (bars_of(&all[..=at]), all[all.len() - 1].close_time + 1)
        } else {
            *provider.bars.lock().unwrap() = known.clone();
            let now = all[at].open_time + (HOUR as f64 * part) as i64;
            (bars_of(&known), now)
        };
        provider
            .answers
            .store(shown != Shown::LateSource || step >= 5, Relaxed);
        seen.push(controller.update(&bars, None, now));
    }
    seen
}

const OPEN_PERIOD_CHARTS: [(Grid, Timeframe); 4] = [
    (Grid::Utc, Timeframe::HOUR_1),
    (Grid::UsExtended, Timeframe::HOUR_1),
    (Grid::UsExtendedDays, Timeframe::DAY_1),
    (Grid::UsEquities, Timeframe::DAY_1),
];

const SHOWN: [Shown; 4] = [
    Shown::Live,
    Shown::LateSource,
    Shown::CaughtUp,
    Shown::Replay,
];

/// The scripts of `readers` that request another series, and one that asks for the periods a chart
/// begins inside of in every way: skipping bars, looking ahead, nested, with alerts and logs.
fn requesters() -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = readers()
        .into_iter()
        .filter(|(_, source)| source.contains("request."))
        .collect();
    let mut source = String::from(
        "//@version=6\nindicator(\"T\")\ndoubled = close * 2\nranged = high - low + volume\n\
         back = ta.sma(doubled, 3)\nvar float total = 0.0\ntotal += volume\n\
         f(x) =>\n    held = x + ranged\n    held + nz(held[1])\n",
    );
    for period in ["1D", "1W", "1M"] {
        for (at, options) in ["", ", lookahead = barmerge.lookahead_on"]
            .iter()
            .enumerate()
        {
            let id = format!("{}{at}", &period[1..]);
            source += &format!(
                "a{id} = request.security(syminfo.tickerid, \"{period}\", open + f(back) + total{options})\n\
                 float b{id} = na\nif bar_index % 3 == 1\n    b{id} := request.security(syminfo.tickerid, \
                 \"{period}\", volume + ranged + total + close[1]{options})\n\
                 plot(a{id})\nplot(b{id})\nplot(a{id}[2])\n"
            );
        }
    }
    source += "plot(request.security(syminfo.tickerid, \"1W\", request.security(syminfo.tickerid, \"1M\", ranged + doubled)))\n\
               alert(\"bar \" + str.tostring(aW1), alert.freq_once_per_bar)\n\
               if barstate.isconfirmed\n    alert(\"closed \" + str.tostring(aW0), alert.freq_once_per_bar_close)\n\
               log.info(\"{0} {1}\", bar_index, aW1)\n";
    found.push(("open periods".to_owned(), source));
    found
}

fn an_open_periods_candle_finds_every_series_it_reads_back(part: usize, of: usize) {
    let mut cases = Vec::new();
    for script in requesters() {
        for chart in OPEN_PERIOD_CHARTS {
            cases.extend(SHOWN.map(|shown| (script.clone(), chart, shown)));
        }
    }
    for ((name, source), chart, shown) in cases.into_iter().skip(part).step_by(of) {
        let kept = open_period(&source, chart, shown, Keep::Everything);
        let lean = open_period(&source, chart, shown, Keep::WhatIsRead);
        let whole = |updates: Vec<ExecutionUpdate>| -> Vec<String> {
            let texts = updates.iter().map(|update| format!("{update:?}"));
            texts.map(|text| without_clock(&text)).collect()
        };
        let name = format!("{name} {chart:?} {shown:?}");
        assert_same(&name, &whole(kept), &whole(lean));
    }
}

#[test]
fn an_open_periods_candle_finds_every_series_it_reads_back_1() {
    an_open_periods_candle_finds_every_series_it_reads_back(0, 5);
}

#[test]
fn an_open_periods_candle_finds_every_series_it_reads_back_2() {
    an_open_periods_candle_finds_every_series_it_reads_back(1, 5);
}

#[test]
fn an_open_periods_candle_finds_every_series_it_reads_back_3() {
    an_open_periods_candle_finds_every_series_it_reads_back(2, 5);
}

#[test]
fn an_open_periods_candle_finds_every_series_it_reads_back_4() {
    an_open_periods_candle_finds_every_series_it_reads_back(3, 5);
}

#[test]
fn an_open_periods_candle_finds_every_series_it_reads_back_5() {
    an_open_periods_candle_finds_every_series_it_reads_back(4, 5);
}

/// What each update says of its newest bar, its alerts and its logs. The bars before may differ after
/// a restart, as after any load: what was live is history then.
fn newest(updates: Vec<ExecutionUpdate>) -> Vec<String> {
    let said = updates.iter().map(|update| {
        assert!(update.error.is_none(), "{:?}", update.error);
        let plots = update.output.plots.iter();
        let values: Vec<_> = plots
            .map(|plot| {
                plot.values
                    .iter()
                    .next_back()
                    .flatten()
                    .map(|value| (value * 1e6).round())
            })
            .collect();
        let logs = update.logs.events.iter();
        let logs: Vec<_> = logs.map(|log| (log.bar_index, &log.message)).collect();
        let alerts: Vec<_> = update.alerts.iter().map(|alert| &alert.message).collect();
        format!("{values:?}\n{alerts:?}\n{} {logs:?}", update.logs.reset)
    });
    said.collect()
}

/// The bars from which the overlooked series is read: in the load, on the bars that come after it one
/// by one or several at once, before and after the month ends that the chart began in.
const AFTER: [i64; 18] = [
    3, 6, 7, 8, 9, 11, 60, 84, 90, 97, 110, 130, 172, 180, 191, 198, 215, 240,
];

/// The run that starts over for an overlooked series, on charts whose requests read the source's
/// candle of an open period, and together with the one for a source that answers late.
fn a_restart_reads_an_open_period_as_the_run_did(part: usize, of: usize) {
    let (name, source) = requesters().pop().expect("the open periods");
    let mut cases = Vec::new();
    for chart in OPEN_PERIOD_CHARTS {
        for shown in SHOWN {
            cases.extend(AFTER.map(|after| (chart, shown, after)));
        }
    }
    for (chart, shown, after) in cases.into_iter().skip(part).step_by(of) {
        let source = format!("{source}plot(bar_index >= {after} ? late[2] : 0.0)\n").replacen(
            "doubled = ",
            "late = open * 3\ndoubled = ",
            1,
        );
        // What a request gave on an earlier bar is one of the things that differ, and a
        // source is read again, which a run that goes on does after a while.
        let lines = source
            .lines()
            .filter(|line| !line.ends_with("[2])") && line.matches("request.").count() < 2);
        let source = lines.collect::<Vec<_>>().join("\n");
        let kept = open_period(&source, chart, shown, Keep::Everything);
        let lean = open_period(&source, chart, shown, Keep::AllBut("late"));
        let name = format!("{name} {chart:?} {shown:?} {after}");
        assert_same(&name, &newest(kept), &newest(lean));
    }
}

#[test]
fn a_restart_reads_an_open_period_as_the_run_did_1() {
    a_restart_reads_an_open_period_as_the_run_did(0, 5);
}

#[test]
fn a_restart_reads_an_open_period_as_the_run_did_2() {
    a_restart_reads_an_open_period_as_the_run_did(1, 5);
}

#[test]
fn a_restart_reads_an_open_period_as_the_run_did_3() {
    a_restart_reads_an_open_period_as_the_run_did(2, 5);
}

#[test]
fn a_restart_reads_an_open_period_as_the_run_did_4() {
    a_restart_reads_an_open_period_as_the_run_did(3, 5);
}

#[test]
fn a_restart_reads_an_open_period_as_the_run_did_5() {
    a_restart_reads_an_open_period_as_the_run_did(4, 5);
}

/// Two reasons to start over in one update, a source that answers at last and a series overlooked:
/// each bar alerts once, on its first tick, and what the reader of the logs holds has every bar once.
#[test]
fn starting_over_twice_in_an_update_alerts_and_logs_each_bar_once() {
    let (_, source) = requesters().pop().expect("the open periods");
    let source = source.replacen("doubled = ", "late = open * 3\ndoubled = ", 1);
    for chart in OPEN_PERIOD_CHARTS {
        // The source answers from the sixth update on, a tick of a bar that alerted before.
        let load = open_period(&source, chart, Shown::LateSource, Keep::Everything);
        let index = |update: &ExecutionUpdate| update.output.plots[0].values.len() as i64 - 1;
        let after = index(&load[5]);
        let source = format!("{source}plot(bar_index >= {after} ? late[2] : 0.0)\n");
        for keep in [Keep::Everything, Keep::AllBut("late")] {
            let updates = open_period(&source, chart, Shown::LateSource, keep);
            let mut alerted = Vec::new();
            let mut held = Vec::new();
            for (step, update) in updates.iter().enumerate() {
                // What a load says is not delivered.
                let delivered = update.alerts.iter().filter(|_| !update.rebuilt);
                let said = delivered.filter(|a| a.message.starts_with("bar"));
                alerted.extend(said.map(|alert| alert.bar as i64));
                if update.logs.reset {
                    held.clear();
                }
                held.extend(
                    update
                        .logs
                        .events
                        .iter()
                        .map(|log| (log.bar_index, log.confirmed)),
                );
                let closed = held.iter().filter(|(_, confirmed)| *confirmed);
                let mut closed: Vec<_> = closed.map(|(bar, _)| *bar).collect();
                let all = closed.len();
                closed.sort_unstable();
                closed.dedup();
                assert_eq!(closed.len(), all, "{chart:?} {step}");
            }
            let mut once = alerted.clone();
            once.dedup();
            assert_eq!(once, alerted, "{chart:?}");
            assert!(alerted.contains(&after), "{chart:?}: {alerted:?}");
        }
    }
}
