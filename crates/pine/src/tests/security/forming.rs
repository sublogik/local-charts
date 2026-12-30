//! `request.security` of a period that began before the chart's first bar and is still open: its
//! candle is the data source's, which the chart's newer bars extend, and never tells a bar replay
//! what came later.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::lookahead::HOUR;
use crate::compiler::NoLibraries;
use crate::compiler::program::SymbolInfo;
use crate::fixtures::symbol;
use crate::runtime::execution::{ExecutionController, ExecutionUpdate};
use crate::runtime::support::{ChartSpan, SecurityDataProvider, SecurityKey};
use crate::syntax::token::Limits;
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::{Kline, Timeframe};

const DAY: i64 = 24 * HOUR;
/// Monday 2026-12-07, 00:00 UTC.
pub(crate) const MONDAY: i64 = 20_794 * DAY;

/// Six weeks of hourly bars from [`MONDAY`], no two alike, on the hours `grid` trades. The extremes
/// of each week lie early in it, before the charts of these tests begin.
pub(crate) fn market(grid: Grid) -> Vec<Kline> {
    (0..6 * 7 * 24)
        .map(|hour| MONDAY + hour * HOUR)
        .filter(|open| grid.is_market_open(*open))
        .map(|open_time| {
            let hour = (open_time - MONDAY) / HOUR;
            let price = |hour: i64| 100.0 + (hour * 37 % 53) as f64 / 4.0;
            let (open, close) = (price(hour), price(hour + 1));
            let early = if hour % 168 == 30 { 40.0 } else { 0.0 };
            Kline {
                open_time,
                close_time: open_time + HOUR - 1,
                open,
                high: open.max(close) + 1.0 + early,
                low: open.min(close) - 1.0 - early,
                close,
                volume: 10.0 + (hour * 11 % 17) as f64,
            }
        })
        .collect()
}

/// `bar` as it stands `part` of the way through.
pub(crate) fn part_of(bar: &Kline, part: f64) -> Kline {
    let to = |price: f64| bar.open + (price - bar.open) * part;
    Kline {
        high: to(bar.high),
        low: to(bar.low),
        close: to(bar.close),
        volume: bar.volume * part,
        ..bar.clone()
    }
}

/// A data source that knows `bars` and folds them into what is asked for. `whole` is a venue's own
/// candle, which is whatever it is now wherever the chart ends; the other kind is folded only as far
/// as the chart goes.
#[derive(Clone)]
pub(crate) struct Source {
    pub(crate) bars: Arc<Mutex<Vec<Kline>>>,
    pub(crate) grid: Grid,
    pub(crate) whole: bool,
    /// Whether it answers at all.
    pub(crate) answers: Arc<AtomicBool>,
    /// How old its answers are, in ms; -1 when it cannot say.
    pub(crate) age: Arc<AtomicI64>,
}

impl SecurityDataProvider for Source {
    fn candles(&self, _key: &SecurityKey) -> Option<Vec<Kline>> {
        None
    }

    fn candles_over(&self, key: &SecurityKey, chart: ChartSpan) -> Option<Vec<Kline>> {
        if !self.answers.load(Relaxed) {
            return None;
        }
        let timeframe = crate::time::bucket::timeframe_of(key.interval)?;
        let mut bars = self.bars.lock().unwrap().clone();
        if !self.whole {
            bars.retain(|bar| bar.open_time < chart.end_ms);
        }
        let mut candles = self.grid.fold(&bars, timeframe, false);
        candles.retain(|candle| candle.open_time < chart.end_ms);
        Some(candles)
    }

    fn grid(&self, _symbol: &str) -> Grid {
        self.grid
    }

    fn answer_age(&self, _key: &SecurityKey) -> Option<Duration> {
        let age = self.age.load(Relaxed);
        u64::try_from(age).ok().map(Duration::from_millis)
    }
}

/// A chart of hourly bars with a longer candle requested on it, and the source it asks.
struct Rig {
    controller: ExecutionController,
    source: Source,
}

const FIELDS: [&str; 5] = ["open", "high", "low", "close", "volume"];

impl Rig {
    fn new(grid: Grid, whole: bool) -> Self {
        Self::of(grid, whole, "1W")
    }

    fn of(grid: Grid, whole: bool, period: &str) -> Self {
        Self::running(&Self::script(period), Timeframe::HOUR_1, grid, whole)
    }

    fn script(period: &str) -> String {
        let mut script = String::from("//@version=6\nindicator(\"T\")\n");
        for (back, options) in [
            ("", ""),
            ("", ", lookahead = barmerge.lookahead_on"),
            ("[1]", ""),
        ] {
            for field in FIELDS {
                script += &format!(
                    "plot(request.security(syminfo.tickerid, \"{period}\", {field}{back}{options}))\n"
                );
            }
        }
        script
    }

    fn running(script: &str, timeframe: Timeframe, grid: Grid, whole: bool) -> Self {
        let source = Source {
            bars: Arc::default(),
            grid,
            whole,
            answers: Arc::new(AtomicBool::new(true)),
            age: Arc::default(),
        };
        let controller = ExecutionController::new(
            script,
            HashMap::new(),
            SymbolInfo { grid, ..symbol() },
            None,
            Limits::default(),
            &NoLibraries,
            Some(Box::new(source.clone())),
            None,
        )
        .expect("valid script")
        .with_timeframe(timeframe);
        Self { controller, source }
    }

    /// The market as it stands at `now`, where the source knows `known` and the chart shows it from
    /// `from` up to `to`.
    fn show(&mut self, known: &[Kline], from: usize, to: usize, now: i64) -> Shown {
        *self.source.bars.lock().unwrap() = known.to_vec();
        Shown(self.controller.update(&known[from..to], None, now))
    }
}

struct Shown(ExecutionUpdate);

impl Shown {
    /// Open, high, low, close and volume of the week, on the bar `back` before the newest.
    fn week(&self, lookahead: bool, back: usize) -> [Option<f64>; 5] {
        self.read(usize::from(lookahead), back)
    }

    /// The same of the week before the one the newest bar reads.
    fn week_before(&self) -> [Option<f64>; 5] {
        self.read(2, 0)
    }

    fn read(&self, request: usize, back: usize) -> [Option<f64>; 5] {
        assert!(self.0.error.is_none(), "{:?}", self.0.error);
        std::array::from_fn(|field| {
            let values = &self.0.output.plots[field + 5 * request].values.to_vec();
            values[values.len() - 1 - back].map(rounded)
        })
    }
}

fn rounded(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

/// The week of the newest of `bars`, folded from all of them.
fn week_of(grid: Grid, bars: &[Kline]) -> [Option<f64>; 5] {
    newest_of(grid, bars, Timeframe::WEEK_1)
}

fn newest_of(grid: Grid, bars: &[Kline], period: Timeframe) -> [Option<f64>; 5] {
    let candle = grid.fold(bars, period, false).pop().unwrap();
    let Kline {
        open,
        high,
        low,
        close,
        volume,
        ..
    } = candle;
    [open, high, low, close, volume].map(|value| Some(rounded(value)))
}

/// Where the tests' charts begin: the Thursday of the fourth week.
const FROM: usize = 3 * 168 + 3 * 24;

#[test]
fn a_live_week_that_began_before_the_chart_is_the_sources_extended_by_the_live_bars() {
    let all = market(Grid::Utc);
    for whole in [true, false] {
        let mut rig = Rig::new(Grid::Utc, whole);
        // Loaded inside a bar, then its ticks, its close and the bars after it.
        for (at, part) in [
            (40, 0.25),
            (40, 0.5),
            (40, 1.0),
            (41, 0.5),
            (42, 0.1),
            (42, 0.9),
        ] {
            let at = FROM + at;
            let mut known = all[..at].to_vec();
            known.push(part_of(&all[at], part));
            let now = all[at].open_time + (HOUR as f64 * part) as i64;
            let shown = rig.show(&known, FROM, known.len(), now);
            let truth = week_of(Grid::Utc, &known);
            assert_eq!(shown.week(true, 0), truth, "{whole} {at} {part}");
            if part < 1.0 {
                assert_eq!(shown.week(false, 0), truth, "{whole} {at} {part}");
            }
        }
    }
}

#[test]
fn a_week_the_live_bars_complete_is_the_whole_week() {
    let all = market(Grid::Utc);
    for whole in [true, false] {
        let mut rig = Rig::new(Grid::Utc, whole);
        let end = 4 * 168;
        for at in end - 5..end + 2 {
            for part in [0.3, 1.0] {
                let mut known = all[..at].to_vec();
                known.push(part_of(&all[at], part));
                let now = all[at].open_time + (HOUR as f64 * part) as i64;
                let shown = rig.show(&known, FROM, known.len(), now);
                let complete = week_of(Grid::Utc, &all[..end]);
                if at == end - 1 && part == 1.0 {
                    assert_eq!(shown.week(false, 0), complete, "{whole}");
                }
                if at >= end {
                    assert_eq!(shown.week_before(), complete, "{whole} {at} {part}");
                }
                assert_eq!(
                    shown.week(true, 0),
                    week_of(Grid::Utc, &known),
                    "{whole} {at}"
                );
            }
        }
    }
}

#[test]
fn history_looking_ahead_reads_the_open_week_as_it_stands() {
    let all = market(Grid::Utc);
    let mut rig = Rig::new(Grid::Utc, true);
    let mut known = all[..FROM + 40].to_vec();
    known.push(part_of(&all[FROM + 40], 0.5));
    let shown = rig.show(
        &known,
        FROM,
        known.len(),
        all[FROM + 40].open_time + HOUR / 2,
    );
    for back in [40, 7, 1, 0] {
        assert_eq!(shown.week(true, back), week_of(Grid::Utc, &known), "{back}");
    }
    // Without looking ahead a historical bar knows only weeks that are over.
    let last_week = week_of(Grid::Utc, &all[..3 * 168]);
    assert_eq!(shown.week(false, 1), last_week);
}

#[test]
fn a_shut_market_shows_the_whole_open_period() {
    // A currency pair's month on Saturday the 19th: the last bar closed on Friday at 17:00 New York.
    let all = market(Grid::Forex);
    let friday = all
        .iter()
        .position(|bar| bar.open_time >= MONDAY + 12 * DAY)
        .unwrap();
    let from = friday - 30;
    let mut rig = Rig::of(Grid::Forex, true, "1M");
    let now = MONDAY + 12 * DAY + 5 * HOUR;
    let shown = rig.show(&all[..friday], from, friday, now);
    assert_eq!(
        shown.week(true, 0),
        newest_of(Grid::Forex, &all[..friday], Timeframe::MONTH_1),
        "no bar has come since"
    );
}

/// Bars built from the price (Renko) close at no set time, so the newest of them always counts as
/// filling, in a replay too: the clock then says that the week is over, and the chart does not.
#[test]
fn a_replay_of_price_based_bars_is_told_nothing_that_came_after_it() {
    let mut all = market(Grid::Utc);
    all[4 * 168 - 3].high = 900.0;
    let now = all.last().unwrap().close_time + 1;
    let to = 4 * 168 - 5;
    let mut rig = Rig::new(Grid::Utc, true);
    rig.controller = rig.controller.with_settle_delay(None);
    let shown = rig.show(&all, FROM, to, now);
    for back in [0, 1, 9] {
        assert_eq!(shown.week(true, back), replayed_week(&all, to), "{back}");
    }
}

/// What a replay may know of the week: its open, which came before the chart did, and the chart's
/// own bars.
fn replayed_week(all: &[Kline], to: usize) -> [Option<f64>; 5] {
    let week = to.saturating_sub(1) / 168 * 168;
    let mut known = week_of(Grid::Utc, &all[FROM.max(week)..to]);
    known[0] = Some(all[week].open);
    known
}

#[test]
fn a_replay_is_told_nothing_that_came_after_it() {
    let all = market(Grid::Utc);
    // The source holds what happens later, a spike in the replayed week included.
    let mut all = all;
    all[4 * 168 - 3].high = 900.0;
    all[4 * 168 - 3].low = 1.0;
    let now = all.last().unwrap().close_time + 1;
    for whole in [true, false] {
        let mut rig = Rig::new(Grid::Utc, whole);
        let end = 4 * 168;
        for to in end - 10..end {
            let shown = rig.show(&all, FROM, to, now);
            let known = week_of(Grid::Utc, &all[..to]);
            let read = shown.week(true, 0);
            assert_eq!(read[0], known[0], "{whole} {to}");
            assert_eq!(read[3], known[3], "{whole} {to}");
            // No more than the week had shown by then, and no less than the chart shows.
            let seen = replayed_week(&all, to);
            assert!(read[1] <= known[1] && read[1] >= seen[1], "{whole} {to}");
            assert!(read[2] >= known[2] && read[2] <= seen[2], "{whole} {to}");
            assert!(read[4] <= known[4] && read[4] >= seen[4], "{whole} {to}");
            assert_eq!(
                shown.week(false, 0),
                week_of(Grid::Utc, &all[..3 * 168]),
                "{whole} {to}"
            );
        }
        // The bar that ends the week completes the source's own candle of it.
        let complete = week_of(Grid::Utc, &all[..end]);
        for to in end..end + 3 {
            let shown = rig.show(&all, FROM, to, now);
            assert_eq!(shown.week(false, 0), complete, "{whole} {to}");
        }
    }
}

#[test]
fn a_replay_that_stops_just_before_now_is_still_a_replay() {
    let all = market(Grid::Utc);
    let to = FROM + 40;
    let mut known = all[..to].to_vec();
    known.push(part_of(&all[to], 0.5));
    known[to].high = 900.0;
    let now = all[to].open_time + HOUR / 2;
    let mut rig = Rig::new(Grid::Utc, true);
    rig.controller.set_replayed(true);
    let shown = rig.show(&known, FROM, to, now);
    assert_eq!(shown.week(true, 0), replayed_week(&all, to));
    // Leaving the replay is a new load, by which the whole period is known.
    rig.controller.set_replayed(false);
    let shown = rig.show(&known, FROM, to + 1, now);
    assert_eq!(shown.week(true, 0), week_of(Grid::Utc, &known));
}

/// The app draws the bars it kept until the newest come, while the source is asked now: what the
/// chart then catches up with is in the source's candle already.
#[test]
fn bars_a_chart_catches_up_with_are_not_counted_twice() {
    let all = market(Grid::Utc);
    let mut rig = Rig::new(Grid::Utc, true);
    rig.controller.set_replayed(false);
    let to = FROM + 40;
    let mut known = all[..to].to_vec();
    known.push(part_of(&all[to], 0.5));
    let now = all[to].open_time + HOUR / 2;
    let behind = rig.show(&known, FROM, to - 12, now).week(true, 0);
    let truth = week_of(Grid::Utc, &known);
    assert_eq!(behind[..3], truth[..3], "the source knows the week by now");
    let shown = rig.show(&known, FROM, to + 1, now);
    assert_eq!(shown.week(true, 0), truth);
}

/// A request under a condition asks for the source's candle when it is first reached, which holds
/// the bars that came between the load and then.
#[test]
fn a_request_first_reached_after_the_load_counts_each_bar_once() {
    let all = market(Grid::Utc);
    let load = FROM + 20;
    let fields = FIELDS.join(", ");
    let script = format!(
        "//@version=6\nindicator(\"T\")\nfloat o = na\nfloat h = na\nfloat l = na\nfloat c = na\n\
         float v = na\nif time >= {}\n    [a, b, d, e, f] = request.security(syminfo.tickerid, \"1W\", \
         [{fields}], lookahead = barmerge.lookahead_on)\n    o := a\n    h := b\n    l := d\n    c := e\n    \
         v := f\nplot(o)\nplot(h)\nplot(l)\nplot(c)\nplot(v)\n",
        all[load + 5].open_time
    );
    let mut rig = Rig::running(&script, Timeframe::HOUR_1, Grid::Utc, true);
    rig.controller.set_replayed(false);
    for at in load..load + 9 {
        for part in [0.5, 1.0] {
            let mut known = all[..at].to_vec();
            known.push(part_of(&all[at], part));
            let now = all[at].open_time + (HOUR as f64 * part) as i64;
            let shown = rig.show(&known, FROM, known.len(), now);
            if at >= load + 5 {
                assert_eq!(
                    shown.week(false, 0),
                    week_of(Grid::Utc, &known),
                    "{at} {part}"
                );
            }
        }
    }
}

/// The app draws the bars it kept until the newest come: the newest may be missing then, or be as it
/// was a while ago, while the source is asked now.
#[test]
fn a_chart_loaded_with_older_bars_counts_none_of_the_newest_twice() {
    for (grid, timeframe) in [
        (Grid::Utc, Timeframe::HOUR_1),
        (Grid::Utc, Timeframe::DAY_1),
        (Grid::UsEquities, Timeframe::DAY_1),
    ] {
        let all = grid.fold(&market(grid), timeframe, false);
        let month = |bar: &Kline| grid.bucket_start_ms(Timeframe::MONTH_1, bar.open_time);
        let first = (1..all.len())
            .find(|&at| month(&all[at]) != month(&all[at - 1]))
            .unwrap();
        let (from, at) = (first + 3, first + 9);
        let mut known = all[..at].to_vec();
        known.push(part_of(&all[at], 0.9));
        let (opens, lasts) = if grid == Grid::UsEquities {
            (grid.day_open_ms(all[at].open_time / DAY), 13 * HOUR / 2)
        } else {
            (
                all[at].open_time,
                all[at].close_time + 1 - all[at].open_time,
            )
        };
        let now = opens + lasts / 10 * 9;
        let mut old = known.clone();
        old[at] = part_of(&all[at], 0.1);
        for kept in [&known[from..at], &old[from..]] {
            for alert in [false, true] {
                let script = Rig::script("1M");
                let mut rig = Rig::running(&script, timeframe, grid, true);
                if alert {
                    rig.controller = rig.controller.with_alert_mode();
                } else {
                    rig.controller.set_replayed(false);
                }
                *rig.source.bars.lock().unwrap() = known.clone();
                rig.controller.update(kept, None, now);
                let shown = rig.show(&known, from, known.len(), now + 1);
                assert_eq!(
                    shown.week(true, 0),
                    newest_of(grid, &known, Timeframe::MONTH_1),
                    "{grid:?} {timeframe} {} {alert}",
                    kept.len()
                );
            }
        }
    }
}

/// A script that starts over is answered from the host's memory, by candles read a while before: what
/// was traded meanwhile is missing until the source is asked again, and no longer.
#[test]
fn trades_since_an_answer_from_memory_was_read_are_counted() {
    let all = market(Grid::Utc);
    let at = FROM + 40;
    let hour = |part: f64| {
        let mut known = all[..at].to_vec();
        known.push(part_of(&all[at], part));
        let now = all[at].open_time + (HOUR as f64 * part) as i64;
        (known, now)
    };
    let mut rig = Rig::new(Grid::Utc, true);
    rig.controller.set_replayed(false);
    // Read at 0.500, given at 0.507 (25 s later).
    let ((read, _), (known, now)) = (hour(0.5), hour(0.507));
    *rig.source.bars.lock().unwrap() = read;
    rig.source.age.store(25_000, Relaxed);
    rig.controller.update(&known[FROM..], None, now);
    for (part, settled) in [(0.508, false), (0.52, true), (0.9, true)] {
        let (known, now) = hour(part);
        rig.source.age.store(0, Relaxed);
        let shown = rig.show(&known, FROM, known.len(), now).week(true, 0);
        let truth = week_of(Grid::Utc, &known);
        assert_eq!(shown[..4], truth[..4], "{part}");
        if settled {
            assert_eq!(shown[4], truth[4], "{part}");
        } else {
            let missing = truth[4].unwrap() - shown[4].unwrap();
            let traded = all[at].volume;
            assert!((0.0..traded * 0.01).contains(&missing), "{missing}");
        }
    }
}

/// One snapshot serves the chart and the source, so both stand as they stood at the load.
#[test]
fn a_source_that_is_the_charts_own_snapshot_is_extended_from_the_load_on() {
    let all = market(Grid::Utc);
    let at = FROM + 40;
    let mut rig = Rig::new(Grid::Utc, true);
    rig.controller.set_replayed(false);
    rig.source.age.store(-1, Relaxed);
    let snapshot = all[..at].to_vec();
    rig.show(&snapshot, FROM, at, all[at].open_time);
    for part in [0.2, 0.9] {
        let mut known = snapshot.clone();
        known.push(part_of(&all[at], part));
        let now = all[at].open_time + (HOUR as f64 * part) as i64;
        let shown = Shown(rig.controller.update(&known[FROM..], None, now));
        assert_eq!(shown.week(true, 0), week_of(Grid::Utc, &known), "{part}");
    }
}

/// An alert's chart in a market that trades now and then: open, but hours since the newest bar.
#[test]
fn an_alert_loaded_in_a_trading_gap_reads_the_open_week_and_keeps_its_alerts() {
    let mut all = market(Grid::Utc);
    let gap = FROM + 20;
    all.drain(gap + 1..gap + 3);
    let script = Rig::script("1W") + "alert(\"bar\", alert.freq_once_per_bar)\n";
    let mut rig = Rig::running(&script, Timeframe::HOUR_1, Grid::Utc, true);
    rig.controller = rig.controller.with_alert_mode();
    let now = all[gap].close_time + 1 + 7 * HOUR / 4;
    let shown = rig.show(&all[..=gap], FROM, gap + 1, now);
    assert_eq!(shown.week(true, 0), week_of(Grid::Utc, &all[..=gap]));
    for at in gap + 1..gap + 4 {
        let mut known = all[..at].to_vec();
        known.push(part_of(&all[at], 0.5));
        let shown = rig.show(&known, FROM, known.len(), all[at].open_time + HOUR / 2);
        assert_eq!(shown.week(true, 0), week_of(Grid::Utc, &known), "{at}");
        assert_eq!(shown.0.alerts.len(), 1, "{at}");
    }
}

#[test]
fn a_source_that_answers_late_is_read_from_then_on() {
    let all = market(Grid::Utc);
    for replayed in [false, true] {
        let mut rig = Rig::new(Grid::Utc, true);
        rig.controller.retry_requests_at_once();
        rig.controller.set_replayed(replayed);
        rig.source.answers.store(false, Relaxed);
        let load = FROM + 20;
        for at in load..load + 4 {
            let mut known = all[..at].to_vec();
            known.push(part_of(&all[at], 0.5));
            rig.source.answers.store(at >= load + 2, Relaxed);
            let now = all[at].open_time + HOUR / 2;
            let shown = rig.show(&known, FROM, known.len(), now);
            if at >= load + 2 {
                let mut truth = week_of(Grid::Utc, &known);
                if replayed {
                    truth = week_of(Grid::Utc, &known[FROM..]);
                    truth[0] = Some(all[3 * 168].open);
                }
                assert_eq!(shown.week(true, 0), truth, "{replayed} {at}");
                // The weeks before the chart began were in the answer too.
                assert_eq!(
                    shown.week_before(),
                    week_of(Grid::Utc, &all[..3 * 168]),
                    "{replayed} {at}"
                );
            }
        }
    }
}

/// A source that does not know of a split counts in prices the chart does not show.
#[test]
fn a_source_on_another_price_basis_is_left_out() {
    let all = market(Grid::Utc);
    let to = FROM + 30;
    let raw: Vec<Kline> = all[..to]
        .iter()
        .map(|bar| Kline {
            open: bar.open * 10.0,
            high: bar.high * 10.0,
            low: bar.low * 10.0,
            close: bar.close * 10.0,
            ..bar.clone()
        })
        .collect();
    let mut rig = Rig::new(Grid::Utc, true);
    rig.controller.set_replayed(false);
    *rig.source.bars.lock().unwrap() = raw;
    let shown = Shown(rig.controller.update(
        &all[FROM..to],
        None,
        all[to - 1].open_time + HOUR / 2,
    ));
    assert_eq!(shown.week(true, 0), week_of(Grid::Utc, &all[FROM..to]));
}

/// A stock's chart of its extended hours reads the days and weeks of the regular session from the
/// source, as a request inside another does its own symbol's: neither says what came after the
/// moment a replay is at.
#[test]
fn a_replay_looking_ahead_into_the_sources_own_candles_sees_nothing_later() {
    #[derive(Clone)]
    struct Stock(Arc<Mutex<Vec<Kline>>>, Grid);
    impl SecurityDataProvider for Stock {
        fn candles(&self, _key: &SecurityKey) -> Option<Vec<Kline>> {
            None
        }

        fn candles_over(&self, key: &SecurityKey, chart: ChartSpan) -> Option<Vec<Kline>> {
            let timeframe = crate::time::bucket::timeframe_of(key.interval)?;
            let grid = self.grid(&key.symbol);
            let mut bars = self.0.lock().unwrap().clone();
            bars.retain(|bar| grid.is_market_open(bar.open_time));
            let mut candles = grid.fold(&bars, timeframe, false);
            candles.retain(|candle| candle.open_time < chart.end_ms);
            Some(candles)
        }

        fn grid(&self, symbol: &str) -> Grid {
            if symbol.contains('@') || !self.1.is_us_session() {
                self.1
            } else {
                Grid::UsEquities
            }
        }
    }
    let mut script = String::from("//@version=6\nindicator(\"T\")\n");
    let on = "lookahead = barmerge.lookahead_on";
    for period in ["1D", "1W", "1M"] {
        for field in FIELDS {
            script +=
                &format!("plot(request.security(syminfo.tickerid, \"{period}\", {field}, {on}))\n");
        }
    }
    for (outer, inner) in [("1W", "1M"), ("1W", "1D"), ("1W", "240"), ("1D", "1W")] {
        script += &format!(
            "plot(request.security(syminfo.tickerid, \"{outer}\", request.security(syminfo.tickerid, \
             \"{inner}\", high + volume, {on}), {on}))\n"
        );
    }
    for (grid, ticker) in [
        (Grid::UsExtended, "IBKR:AAPL@extended"),
        (Grid::Us24h, "IBKR:AAPL@24h"),
        (Grid::UsEquities, "IBKR:AAPL"),
        (Grid::Utc, "BINANCE:BTCUSDT"),
    ] {
        let all = market(grid);
        let start = || {
            let bars = Arc::new(Mutex::new(Vec::new()));
            let mut controller = ExecutionController::new(
                &script,
                HashMap::new(),
                SymbolInfo {
                    grid,
                    ticker_id: ticker.to_owned(),
                    ..symbol()
                },
                None,
                Limits::default(),
                &NoLibraries,
                Some(Box::new(Stock(Arc::clone(&bars), grid))),
                None,
            )
            .expect("valid script")
            .with_timeframe(Timeframe::HOUR_1);
            controller.set_replayed(true);
            (controller, bars)
        };
        // The replay at `to`, of a market that goes on in one way or another.
        let run = |(controller, bars): &mut (ExecutionController, Arc<Mutex<Vec<Kline>>>),
                   later: f64,
                   from: usize,
                   to: usize| {
            let mut known = all.clone();
            for bar in &mut known[to..] {
                bar.high += later;
                bar.close += later / 50.0;
                bar.volume *= 1.0 + later;
            }
            *bars.lock().unwrap() = known;
            let now = all.last().unwrap().close_time + 1;
            let update = controller.update(&all[from..to], None, now);
            assert!(update.error.is_none(), "{:?}", update.error);
            let plots = update.output.plots.into_iter();
            plots.map(|plot| plot.values.to_vec()).collect::<Vec<_>>()
        };
        let from = all.len() / 2 + 13;
        let mut read_open_week = false;
        let (mut stepped, mut beside) = (start(), start());
        for to in from + 5..from + 40 {
            // Loaded there, and stepped to it.
            let one = run(&mut start(), 0.0, from, to);
            for (other, how) in [
                (run(&mut start(), 500.0, from, to), "loaded"),
                (run(&mut stepped, 500.0, from, to), "stepped"),
            ] {
                let expected = if how == "loaded" {
                    one.clone()
                } else {
                    run(&mut beside, 0.0, from, to)
                };
                for (plot, (one, other)) in expected.iter().zip(&other).enumerate() {
                    assert_eq!(one, other, "{ticker} plot {plot} {how} to {to}");
                }
            }
            // What the replay has shown of the week is there.
            let regular: Vec<Kline> = all[from..to]
                .iter()
                .filter(|bar| {
                    !grid.is_us_session() || Grid::UsEquities.is_market_open(bar.open_time)
                })
                .cloned()
                .collect();
            let week = |bar: &Kline| {
                if grid.is_us_session() {
                    Grid::UsEquities
                } else {
                    grid
                }
                .bucket_start_ms(Timeframe::WEEK_1, bar.open_time)
            };
            let newest = all[to - 1].clone();
            if let Some(last) = regular.last().filter(|last| week(last) == week(&newest)) {
                read_open_week = true;
                assert_eq!(
                    one[8].last().copied().flatten().map(rounded),
                    Some(rounded(last.close)),
                    "{ticker} {to}"
                );
            }
        }
        assert!(read_open_week, "{ticker}");
    }
}
