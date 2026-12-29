//! What a live chart's bar close costs its studies: the clock closes the bar, the feed's final
//! values come seconds later, and the changed bar is run again. A simulated US stock around the
//! clock: four prices a second, the feed's own bars every five, on a virtual clock.
//!
//! ```text
//! cargo test --release -p local-charts-pine --features alloc-count --lib \
//!     bar_close_bench -- --ignored --nocapture --test-threads=1
//! ```
//!
//! `a_bar_close_on_a_live_chart` prints one line per study, bar count and mode (`kept`: as the
//! chart's worker runs it; `whole`: a corrected bar always with the whole history), each number the
//! mean of one event: `close` the clock closing a bar or the next one opening, `tick` any other
//! price, `replay` a history run again, which is what a corrected bar costs. `sum` is of the last output, the same in both modes. `keeps_KB` is the memory a
//! run holds once loaded, `ends_KB` at the end. `BAR_CLOSE_BARS`, `BAR_CLOSE_MODES`,
//! `BAR_CLOSE_SECONDS` and `BAR_CLOSE_ONLY` narrow it.
//!
//! `hours_of_closes` runs a day of bars with a few prices each, so that what a run holds on to over
//! a long session shows within a minute: beside it, what a run just loaded with the same bars holds.
//! `BAR_CLOSE_HOURS` sets the hours, `BAR_CLOSE_QUIET=1` leaves the corrections out.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use crate::alloc_count;
use crate::compiler::NoLibraries;
use crate::compiler::program::SymbolInfo;
use crate::fixtures::limits;
use crate::runtime::execution::ExecutionController;
use crate::runtime::support::{ChartSpan, SecurityDataProvider, SecurityKey};
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::market::history::refreshed;
use local_charts_market_core::market::live::extend_live;
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, Kline, Timeframe};

const DAY: i64 = 86_400_000;
const MINUTE: Timeframe = Timeframe::MINUTE_1;

/// Wednesday 2026-12-16 11:00 New York.
const NOON: i64 = 1_797_436_800_000;

/// The processor time of this thread in cycles, which a busy machine does not stretch; elsewhere
/// than on Windows the clock's nanoseconds.
#[cfg(windows)]
fn cycles() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> isize;
        fn QueryThreadCycleTime(thread: isize, cycles: *mut u64) -> i32;
    }
    let mut count = 0;
    // SAFETY: the pseudo handle of the current thread is always valid, and `count` outlives the call.
    unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut count) };
    count
}

#[cfg(not(windows))]
fn cycles() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

/// The pages this process has had the system hand it. The heap gives a large block at its end back
/// when it is freed, so an update that copies the bars or the plots may have to fault it in again
/// every time or not at all, by what else lies in the heap: the same work then takes twice as long.
#[cfg(windows)]
fn page_faults() -> u64 {
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        size: u32,
        page_faults: u32,
        others: [usize; 8],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, size: u32) -> i32;
    }
    let mut counters = Counters::default();
    let size = size_of::<Counters>() as u32;
    // SAFETY: the pseudo handle of the current process is always valid, and `counters` is as long
    // as `size` says.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    u64::from(counters.page_faults)
}

#[cfg(not(windows))]
fn page_faults() -> u64 {
    0
}

fn cycles_per_microsecond() -> f64 {
    (0..20)
        .map(|_| {
            let (before, clock) = (cycles(), Instant::now());
            while clock.elapsed().as_micros() < 5_000 {}
            (cycles() - before) as f64 / clock.elapsed().as_nanos() as f64 * 1_000.0
        })
        .fold(0.0, f64::max)
}

fn price(at: i64) -> f64 {
    let mut hash = at as u64 ^ 0x9E37_79B9_7F4A_7C15;
    hash = (hash ^ (hash >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    hash = (hash ^ (hash >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    let noise = ((hash ^ (hash >> 31)) >> 11) as f64 / (1u64 << 53) as f64;
    let day = at as f64 / DAY as f64;
    let raw = 200.0 + 30.0 * (day / 40.0).sin() + 3.0 * (day * 5.0).sin() + noise;
    (raw * 100.0).round() / 100.0
}

fn candle(timeframe: Timeframe, open_time: i64) -> Kline {
    let (open, close) = (
        price(open_time),
        price(open_time + timeframe.nominal_ms() / 2),
    );
    Kline {
        open_time,
        close_time: open_time + timeframe.nominal_ms() - 1,
        open,
        high: open.max(close) + 0.05,
        low: open.min(close) - 0.05,
        close,
        volume: 1_000.0,
    }
}

struct Daily(Grid, Arc<AtomicUsize>);

impl SecurityDataProvider for Daily {
    fn candles(&self, _: &SecurityKey) -> Option<Vec<Kline>> {
        None
    }

    fn candles_over(&self, key: &SecurityKey, chart: ChartSpan) -> Option<Vec<Kline>> {
        self.1.fetch_add(1, Ordering::Relaxed);
        let (timeframe, lead) = if key.interval < 100_000.0 {
            (Timeframe::DAY_1, 323)
        } else if key.interval < 700_000.0 {
            (Timeframe::WEEK_1, 1_421)
        } else {
            (Timeframe::MONTH_1, 6_293)
        };
        let mut candles: Vec<Kline> = Vec::new();
        let mut at = chart.start_ms - lead * DAY;
        while at < chart.end_ms {
            let open = self.0.bucket_start_ms(timeframe, at);
            if candles.last().is_none_or(|last| last.open_time < open) && open < chart.end_ms {
                candles.push(candle(timeframe, open));
            }
            at += DAY;
        }
        Some(candles)
    }

    fn grid(&self, _: &str) -> Grid {
        self.0
    }
}

/// The desk studies, and one script whose objects and arrays the anchor has to keep.
fn studies() -> Vec<(&'static str, String)> {
    let averages = include_str!("../../../../src/model/chart/ib_desk/averages.pine");
    let script = |text: &str| text.to_owned();
    vec![
        (
            "adr",
            script(include_str!("../../../../src/model/chart/ib_desk/adr.pine")),
        ),
        (
            "ema",
            script(include_str!("../../../../src/model/chart/ib_desk/ema.pine")),
        ),
        (
            "vwap",
            script(include_str!(
                "../../../../src/model/chart/ib_desk/vwap.pine"
            )),
        ),
        (
            "volume",
            script(include_str!(
                "../../../../src/model/chart/ib_desk/volume.pine"
            )),
        ),
        ("sma D", averages.replace("PERIOD", "D")),
        ("sma W", averages.replace("PERIOD", "W")),
        ("sma M", averages.replace("PERIOD", "M")),
        (
            "objects",
            script(
                "//@version=6
indicator(\"Objects\", overlay = true, max_lines_count = 500)
type Level
    float price
    array<float> samples
var levels = array.new<Level>()
var closes = array.new<float>()
array.push(closes, close)
array.push(levels, Level.new(close, array.from(open, high, low)))
if array.size(levels) > 300
    array.shift(levels)
newest = array.get(levels, array.size(levels) - 1)
newest.price += 1
line.new(bar_index - 1, low, bar_index, high)
plot(newest.price + array.size(closes))
",
            ),
        ),
    ]
}

struct Feed {
    grid: Grid,
    /// What the source ends up holding, and what it has sent so far.
    record: Vec<Kline>,
    sent: Vec<Kline>,
    held: Vec<Kline>,
    range: Option<(i64, f64, f64)>,
    now: i64,
    /// The room its lists had at the start.
    started: usize,
}

impl Feed {
    fn new(grid: Grid, now: i64, count: usize) -> Self {
        let mut opens = Vec::new();
        let mut at = grid.bucket_start_ms(MINUTE, now);
        while opens.len() < count {
            if grid.is_trading(at) {
                opens.push(at);
            }
            at -= MINUTE.nominal_ms();
        }
        opens.reverse();
        let record: Vec<Kline> = opens.into_iter().map(|open| candle(MINUTE, open)).collect();
        Self {
            grid,
            started: record.capacity() + 2 * record.len(),
            sent: record.clone(),
            held: record.clone(),
            record,
            range: None,
            now,
        }
    }

    /// What the feed itself holds more than at the start.
    fn bytes_grown(&self) -> u64 {
        let held = self.record.capacity() + self.sent.capacity() + self.held.capacity();
        ((held - self.started) * size_of::<Kline>()) as u64
    }

    /// A quarter of a second of trading; whether the chart has anything to run.
    fn step(&mut self) -> bool {
        let before = self.held.last().unwrap().clone();
        let was_closed = before.close_time <= self.now;
        self.now += 250;
        let now = price(self.now);
        let open = self.grid.bucket_start_ms(MINUTE, self.now);
        match self.record.last_mut() {
            Some(last) if last.open_time == open => {
                last.high = last.high.max(now);
                last.low = last.low.min(now);
                last.close = now;
                last.volume += 100.0;
            }
            _ => self.record.push(Kline {
                open_time: open,
                close_time: open + MINUTE.nominal_ms() - 1,
                open: now,
                high: now,
                low: now,
                close: now,
                volume: 100.0,
            }),
        }
        if self.now % 5_000 == 2_000 {
            self.sent.clone_from(&self.record);
        }
        let mut changed = false;
        if self.now % 5_000 == 3_000 {
            let newest = self.sent[self.sent.len().saturating_sub(500)..].to_vec();
            self.held = refreshed(DataSource::Ibkr, &self.held, newest, false).candles;
            changed = true;
        }
        let last = self.held.last().unwrap().open_time;
        let (high, low) = match self.range {
            Some((of, high, low)) if of == last => (high.max(now), low.min(now)),
            _ => (now, now),
        };
        if open == last {
            self.range = Some((last, high, low));
        }
        let quote = Kline {
            open_time: self.now,
            close_time: self.now,
            open: now,
            high,
            low,
            close: now,
            volume: 0.0,
        };
        changed |= extend_live(self.grid, MINUTE, &mut self.held, &quote).is_some();
        let newest = self.held.last().unwrap();
        (newest.close_time <= self.now) != was_closed || changed && *newest != before
    }
}

#[derive(Default, Clone, Copy)]
struct Tally {
    events: usize,
    cycles: u64,
    bytes: u64,
    allocations: u64,
    faults: u64,
}

impl Tally {
    fn time<T>(&mut self, run: impl FnOnce() -> T) -> T {
        let (stats, faults, before) = (alloc_count::snapshot(), page_faults(), cycles());
        let out = run();
        self.cycles += cycles() - before;
        self.faults += page_faults() - faults;
        let after = alloc_count::snapshot();
        self.bytes += after.bytes - stats.bytes;
        self.allocations += after.allocations - stats.allocations;
        self.events += 1;
        out
    }

    fn add(&mut self, other: Self) {
        self.events = self.events.max(other.events);
        self.cycles += other.cycles;
        self.bytes += other.bytes;
        self.allocations += other.allocations;
        self.faults += other.faults;
    }

    fn say(&self, rate: f64) -> String {
        let events = self.events.max(1) as f64;
        format!(
            "n={} us={:.1} KB={:.1} allocs={:.0} faults={:.0}",
            self.events,
            self.cycles as f64 / events / rate,
            self.bytes as f64 / events / 1_024.0,
            self.allocations as f64 / events,
            self.faults as f64 / events
        )
    }
}

fn study(
    source: &str,
    info: &SymbolInfo,
    asked: &Arc<AtomicUsize>,
    kept: bool,
) -> ExecutionController {
    let run = ExecutionController::new(
        source,
        HashMap::new(),
        info.clone(),
        None,
        limits(),
        &NoLibraries,
        Some(Box::new(Daily(info.grid, Arc::clone(asked)))),
        None,
    )
    .unwrap()
    .with_logs()
    .with_timeframe(MINUTE);
    if kept {
        super::live_feeds::as_on_a_chart(run)
    } else {
        run
    }
}

fn is_chosen(name: &str) -> bool {
    let only = chosen("BAR_CLOSE_ONLY", "");
    only[0].is_empty() || only.iter().any(|wanted| wanted == name)
}

/// The bytes in use now.
fn live_bytes() -> u64 {
    alloc_count::reset_peak();
    alloc_count::snapshot().peak
}

fn chosen(name: &str, default: &str) -> Vec<String> {
    std::env::var(name)
        .unwrap_or_else(|_| default.to_owned())
        .split(',')
        .map(str::to_owned)
        .collect()
}

#[test]
#[ignore = "benchmark"]
fn a_bar_close_on_a_live_chart() {
    let rate = cycles_per_microsecond();
    let info = SymbolInfo::of_market(DataSource::Ibkr, "TEST", SessionMode::Hours24);
    let seconds: i64 = chosen("BAR_CLOSE_SECONDS", "150")[0].parse().unwrap();
    for bars in chosen("BAR_CLOSE_BARS", "10,500,5000") {
        let bars: usize = bars.parse().unwrap();
        for mode in chosen("BAR_CLOSE_MODES", "whole,kept") {
            let mut chart = [Tally::default(); 4];
            let (mut live, mut live_at_end) = (0, 0);
            for (name, source) in studies() {
                if !is_chosen(name) {
                    continue;
                }
                let mut feed = Feed::new(info.grid, NOON - 30_000, bars);
                let asked = Arc::new(AtomicUsize::new(0));
                let mut run = study(&source, &info, &asked, mode == "kept");
                let [mut load, mut tick, mut close, mut replay] = [Tally::default(); 4];
                let before = live_bytes();
                let mut last = load.time(|| run.update(&feed.held, None, feed.now));
                last.output = Default::default();
                let kept = live_bytes().saturating_sub(before);
                let loaded = asked.load(Ordering::Relaxed);
                let end = feed.now + seconds * 1_000;
                let place = |feed: &Feed| {
                    let newest = feed.held.last().unwrap();
                    (newest.open_time, newest.close_time <= feed.now)
                };
                let mut at = place(&feed);
                while feed.now < end {
                    if !feed.step() {
                        continue;
                    }
                    let mut one = Tally::default();
                    last = one.time(|| run.update(&feed.held, None, feed.now));
                    assert!(last.error.is_none(), "{name}: {:?}", last.error);
                    let before = std::mem::replace(&mut at, place(&feed));
                    let into = if last.rebuilt {
                        &mut replay
                    } else if at != before {
                        &mut close
                    } else {
                        &mut tick
                    };
                    let events = into.events;
                    into.add(one);
                    into.events = events + 1;
                }
                let sum = super::bench::checksum(&last.output);
                last.output = Default::default();
                let ends = live_bytes().saturating_sub(before + feed.bytes_grown());
                println!(
                    "STUDY {bars:>6} {mode:<5} {name:<8} load[{}] tick[{}] close[{}] replay[{}] keeps_KB={} ends_KB={} asks={loaded}+{} sum={sum:016x}",
                    load.say(rate),
                    tick.say(rate),
                    close.say(rate),
                    replay.say(rate),
                    kept / 1_024,
                    ends / 1_024,
                    asked.load(Ordering::Relaxed) - loaded
                );
                live += kept;
                live_at_end += ends;
                for (all, one) in chart.iter_mut().zip([load, tick, close, replay]) {
                    all.add(one);
                }
            }
            println!(
                "CHART {bars:>6} {mode:<5} load[{}] tick[{}] close[{}] replay[{}] keeps_KB={} ends_KB={}",
                chart[0].say(rate),
                chart[1].say(rate),
                chart[2].say(rate),
                chart[3].say(rate),
                live / 1_024,
                live_at_end / 1_024
            );
        }
    }
}

/// The bars of a long session: each opens, ticks, closes by the clock, gets its last volume and is
/// followed by the next. All of them exist from the start, so that only the run allocates.
#[test]
#[ignore = "benchmark"]
fn hours_of_closes() {
    let rate = cycles_per_microsecond();
    let info = SymbolInfo::of_market(DataSource::Ibkr, "TEST", SessionMode::Hours24);
    let hours: usize = chosen("BAR_CLOSE_HOURS", "24")[0].parse().unwrap();
    let corrects = chosen("BAR_CLOSE_QUIET", "0")[0] != "1";
    for loaded in chosen("BAR_CLOSE_BARS", "500") {
        let loaded: usize = loaded.parse().unwrap();
        let all = Feed::new(info.grid, NOON + 86_400_000, loaded + hours * 60 + 1).record;
        for mode in chosen("BAR_CLOSE_MODES", "kept") {
            for (name, source) in studies() {
                if !is_chosen(name) {
                    continue;
                }
                let asked = Arc::new(AtomicUsize::new(0));
                let mut seen = Vec::with_capacity(all.len());
                seen.extend_from_slice(&all[..loaded]);
                let before = live_bytes();
                let mut run = study(&source, &info, &asked, mode == "kept");
                run.update(&seen, None, seen[loaded - 1].open_time + 30_000);
                let [mut tick, mut replay] = [Tally::default(); 2];
                let mut held = vec![(live_bytes() - before) / 1_024];
                for (index, next) in all[loaded..].iter().enumerate() {
                    let last = seen.last().unwrap().clone();
                    let mut say = |seen: &[Kline], now| {
                        let mut one = Tally::default();
                        let update = one.time(|| run.update(seen, None, now));
                        assert!(update.error.is_none(), "{name}: {:?}", update.error);
                        let into = if update.rebuilt {
                            &mut replay
                        } else {
                            &mut tick
                        };
                        into.events += 1;
                        into.cycles += one.cycles;
                        into.faults += one.faults;
                    };
                    for part in 1..=3 {
                        seen.last_mut().unwrap().close = last.close + 0.01 * f64::from(part % 3);
                        say(&seen, last.open_time + 30_000 + i64::from(part) * 5_000);
                    }
                    say(&seen, last.close_time + 50);
                    if corrects {
                        seen.last_mut().unwrap().volume += 1.0;
                        say(&seen, last.close_time + 900);
                    }
                    seen.push(next.clone());
                    say(&seen, next.open_time + 1_000);
                    let minutes = index + 1;
                    if minutes.is_multiple_of(60) && (minutes / 60).is_power_of_two()
                        || minutes == hours * 60
                    {
                        held.push((live_bytes() - before) / 1_024);
                    }
                }
                let before = live_bytes();
                let mut fresh = study(&source, &info, &asked, false);
                let last = fresh.update(&seen, None, seen.last().unwrap().open_time + 1_000);
                let same = super::bench::checksum(&last.output)
                    == super::bench::checksum(
                        &run.update(&seen, None, NOON + 86_400_000 + 1_500).output,
                    );
                drop(last);
                let anew = (live_bytes() - before) / 1_024;
                println!(
                    "HOURS {loaded:>5} {mode:<5} {name:<8} held_KB={held:?} anew_KB={anew} tick[{}] replay[{}] same={same}",
                    tick.say(rate),
                    replay.say(rate),
                );
            }
        }
    }
}
